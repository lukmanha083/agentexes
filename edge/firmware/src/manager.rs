//! The system manager as the containers see it: pid 1, which provides the
//! services of the system (contract C3 §7) and starts a stopped provider
//! when someone looks for its service (C3 §6.4). It has a thread of its
//! own, since what it does takes the lock of the system, which a
//! container's thread must not wait for.

use std::sync::{Arc, Condvar, Mutex};

use edge_core::cbor::{self, Value};
use edge_core::ipc::{Member, Message, RPC_REPLY, RPC_REQUEST, SYSTEM};
use edge_core::manifest::{Provide, Trust};
use edge_core::Errno;
use esp_idf_svc::sys;

use crate::container::{spawn_detached, Status, CORE};
use crate::system::System;
use crate::{host, ipc, lock, logbuf};

/// Bytes of stack of the system manager's thread: reading the manifests
/// of the installed containers takes most of it.
const STACK: usize = 10 * 1024;
/// Bytes of one message to the system manager.
const MESSAGE_BYTES: usize = 1024;
/// Clients the services of the system have open at once, all together.
const MAX_CLIENTS: usize = 32;

/// A service of the system: the last bytes of its UUID after `edge-sys`,
/// its name and the methods it has beside `describe`.
struct Service {
    uuid: [u8; 16],
    name: &'static str,
    methods: &'static [i64],
}

/// The time of the device: `now` (10) gives `[wall_ms or null,
/// monotonic_us]`, `synced` (11) whether the time of day is known.
const TIME: usize = 0;
/// The containers: `list` (10) gives `[name, state, run or null, exit code
/// or null, installed]` for each.
const CONTAINERS: usize = 1;
/// The network: `status` (10) gives `[connected, address or null]`.
const NETWORK: usize = 2;

const SERVICES: [Service; 3] = [
    Service {
        uuid: *b"edge-sys-time\0\0\0",
        name: "time",
        methods: &[10, 11],
    },
    Service {
        uuid: *b"edge-sys-contain",
        name: "containers",
        methods: &[10],
    },
    Service {
        uuid: *b"edge-sys-network",
        name: "network",
        methods: &[10],
    },
];

/// What the system manager's thread is asked to do.
#[derive(PartialEq)]
enum Work {
    /// To read its mailbox.
    Mail,
    /// To start a stopped provider of the service, if one is installed.
    Wanted([u8; 16]),
    /// To forget the clients of an instance that ended.
    Gone(u32),
}

static WORK: (Mutex<Vec<Work>>, Condvar) = (Mutex::new(Vec::new()), Condvar::new());

fn ask(work: Work) {
    let mut queue = lock(&WORK.0);
    if !queue.contains(&work) {
        queue.push(work);
    }
    WORK.1.notify_one();
}

/// A message was put into the mailbox of pid 1.
pub fn mail() {
    ask(Work::Mail);
}

/// Someone looked for the service `uuid` and no provider of it runs.
pub fn wanted(uuid: [u8; 16]) {
    ask(Work::Wanted(uuid));
}

/// The instance `pid` ended.
pub fn gone(pid: u32) {
    ask(Work::Gone(pid));
}

/// Makes the system manager pid 1 of the exchange, with its services, and
/// starts its thread. Not inlined: the main task, which calls it, keeps
/// its frame for good otherwise.
#[inline(never)]
pub fn start(system: Arc<Mutex<System>>) {
    let provides = SERVICES.iter().map(|service| Provide {
        uuid: service.uuid,
        major: 1,
        minor: 0,
        name: service.name.to_string(),
        priority: 255,
        tags: Vec::new(),
        concurrency: 1,
        queue: 15,
    });
    let member = Member {
        id: [0; 16],
        trust: Trust::System,
        mailbox_bytes: 4 * MESSAGE_BYTES,
        mailbox_count: 16,
        message_bytes: MESSAGE_BYTES,
        watches: 0,
        pending_calls: 0,
        provides: provides.collect(),
        consumes: Vec::new(),
    };
    let run = move || {
        // The client ids given out, each with the pid and the service.
        let mut clients: Vec<(i64, u32, usize)> = Vec::new();
        let mut ids = 0i64;
        loop {
            let work = {
                let mut queue = lock(&WORK.0);
                while queue.is_empty() {
                    queue = WORK.1.wait(queue).unwrap_or_else(|e| e.into_inner());
                }
                core::mem::take(&mut *queue)
            };
            for work in work {
                match work {
                    Work::Gone(pid) => clients.retain(|(_, owner, _)| *owner != pid),
                    Work::Wanted(uuid) => lock(&system).demand(&uuid),
                    Work::Mail => {
                        while let Ok(message) =
                            ipc::with(|exchange| exchange.recv(SYSTEM, MESSAGE_BYTES))
                        {
                            answer(&system, &mut clients, &mut ids, &message);
                        }
                    }
                }
            }
            // SAFETY: an FFI query; a null handle is the calling task.
            let unused = unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) };
            log::debug!("[manager] {unused} B of its stack never used");
        }
    };
    if let Err(code) = spawn_detached(STACK, CORE, run) {
        log::error!("[manager] no thread for the system manager: error {code}");
        return;
    }
    // Only now, with a thread to answer: its work waits for it till then.
    ipc::with(|exchange| {
        exchange.join(SYSTEM, SYSTEM, member);
        for service in &SERVICES {
            if let Err(errno) = exchange.listen(SYSTEM, service.uuid, 1, 0, 255, None) {
                log::error!(
                    "[manager] the service {} is not offered: {errno:?}",
                    service.name
                );
            }
        }
    });
}

/// Answers a request to a service of the system; anything else is dropped
/// (C3 §4.2).
fn answer(
    system: &Mutex<System>,
    clients: &mut Vec<(i64, u32, usize)>,
    ids: &mut i64,
    message: &Message,
) {
    if message.kind != RPC_REQUEST {
        return;
    }
    let Ok((Value::Array(frame), _)) = cbor::decode(&message.payload, false) else {
        return;
    };
    let (3 | 4, Some(Value::Int(id)), Some(Value::Int(procedure)), Some(args)) =
        (frame.len(), frame.first(), frame.get(1), frame.get(2))
    else {
        return;
    };
    let from = message.from;
    let owned = |clients: &[(i64, u32, usize)], client: &Value| {
        let found = clients
            .iter()
            .find(|(id, owner, _)| Value::Int(*id) == *client && *owner == from);
        found.map(|(_, _, service)| *service)
    };
    let not_owned = (Errno::PermissionDenied, "client not owned");
    let result = match (*procedure, args) {
        (300, Value::Array(args)) => match args.first() {
            // The exchange let it through: the service is one of these.
            Some(Value::Bytes(uuid)) => {
                match SERVICES
                    .iter()
                    .position(|service| service.uuid[..] == uuid[..])
                {
                    Some(service) => {
                        // One id for a caller and a service, also if it
                        // opens again: a reply that was lost holds none.
                        let again = clients
                            .iter()
                            .find(|(_, pid, open)| *pid == from && *open == service);
                        match again {
                            Some((id, ..)) => Ok(opened(*id, service)),
                            None if clients.len() >= MAX_CLIENTS => {
                                Err((Errno::Busy, "too many clients"))
                            }
                            None => {
                                *ids += 1;
                                clients.push((*ids, from, service));
                                Ok(opened(*ids, service))
                            }
                        }
                    }
                    None => Err((Errno::InvalidArgument, "unknown service")),
                }
            }
            _ => Err((Errno::InvalidArgument, "unknown method")),
        },
        (301, client) => match owned(clients, client) {
            Some(_) => {
                clients.retain(|(id, ..)| Value::Int(*id) != *client);
                Ok(Value::Null)
            }
            None => Err(not_owned),
        },
        (302, Value::Array(args)) => match (args.len(), args.first(), args.get(1)) {
            (3, Some(client), Some(Value::Int(method))) => match owned(clients, client) {
                Some(service) => invoke(system, service, *method),
                None => Err(not_owned),
            },
            _ => Err((Errno::InvalidArgument, "unknown method")),
        },
        (303, _) => Err((Errno::NoSuchResource, "no such resource")),
        _ => Err((Errno::InvalidArgument, "unknown method")),
    };
    let reply = match result {
        Ok(result) => vec![Value::Int(*id), Value::Bool(false), result],
        Err((errno, why)) => vec![
            Value::Int(*id),
            Value::Bool(true),
            Value::Int(errno as i64),
            Value::text(why),
        ],
    };
    let reply = Value::Array(reply).encode();
    let sent = ipc::with(|exchange| exchange.send(host::now(), SYSTEM, from, RPC_REPLY, &reply));
    match sent {
        Ok(()) => ipc::wake(from),
        // It ended, or does not read its mailbox: it asked in vain.
        Err(errno) => logbuf::push("event", &format!("sys reply to={from} lost={errno:?}")),
    }
}

/// The result of an `OPEN` of the service `service` as the client `id`.
fn opened(id: i64, service: usize) -> Value {
    Value::Array(vec![
        Value::Int(id),
        Value::text(SERVICES[service].name),
        Value::Int(1),
        Value::Int(0),
        Value::Int(0),
        Value::Array(Vec::new()),
    ])
}

/// The result of the method `method` of the service `service`.
fn invoke(
    system: &Mutex<System>,
    service: usize,
    method: i64,
) -> Result<Value, (Errno, &'static str)> {
    let int = |n: u64| Value::Int(i64::try_from(n).unwrap_or(i64::MAX));
    match (service, method) {
        (_, 0) => Ok(Value::Array(vec![
            Value::text(SERVICES[service].name),
            Value::Int(1),
            Value::Int(0),
            Value::Int(0),
            Value::Array(
                core::iter::once(0)
                    .chain(SERVICES[service].methods.iter().copied())
                    .map(Value::Int)
                    .collect(),
            ),
        ])),
        // The time of day is not learned by this firmware yet.
        (TIME, 10) => Ok(Value::Array(vec![Value::Null, int(host::now())])),
        (TIME, 11) => Ok(Value::Bool(false)),
        (CONTAINERS, 10) => {
            let states = lock(system).states();
            let entry = |(name, status, installed): (String, Status, bool)| {
                let (state, run, code) = match status {
                    Status::Idle => ("idle", Value::Null, Value::Null),
                    Status::Running { run } => ("running", int(u64::from(run)), Value::Null),
                    Status::Exited { run, code } => {
                        ("exited", int(u64::from(run)), int(u64::from(code)))
                    }
                };
                Value::Array(vec![
                    Value::text(&name),
                    Value::text(state),
                    run,
                    code,
                    Value::Bool(installed),
                ])
            };
            Ok(Value::Array(states.into_iter().map(entry).collect()))
        }
        (NETWORK, 10) => {
            let address = address();
            let text = address.map_or(Value::Null, |[a, b, c, d]| {
                Value::text(&format!("{a}.{b}.{c}.{d}"))
            });
            Ok(Value::Array(vec![Value::Bool(address.is_some()), text]))
        }
        _ => Err((Errno::InvalidArgument, "unknown method")),
    }
}

/// The address of the device on the Wi-Fi network, if it has one.
fn address() -> Option<[u8; 4]> {
    // SAFETY: the key is a C string; the handle is null or a live netif,
    // which is never destroyed, and `info` is a valid place to write to.
    let info = unsafe {
        let netif = sys::esp_netif_get_handle_from_ifkey(c"WIFI_STA_DEF".as_ptr());
        let mut info: sys::esp_netif_ip_info_t = core::mem::zeroed();
        // An interface that is down keeps its last address for a while.
        if netif.is_null()
            || !sys::esp_netif_is_netif_up(netif)
            || sys::esp_netif_get_ip_info(netif, &mut info) != 0
        {
            return None;
        }
        info
    };
    // In the order of the network, as the bytes lie in memory.
    (info.ip.addr != 0).then(|| info.ip.addr.to_ne_bytes())
}
