//! The development agent (contract C5 §8): a small HTTP API on port 9000
//! through which the `edge` command line runs, installs and removes
//! containers and reads their logs, and a broadcast that lets it find the
//! device. Every request is signed with the pairing token; a device without
//! a token does not start the agent.

use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use edge_proto::{
    Announce, Token, ABI, ABI_HEADER, ANNOUNCE_PORT, AUTH_HEADER, DEV_PORT, MAX_MODULE,
};
use esp_idf_svc::http::server::{Configuration, EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::http::Method;
use esp_idf_svc::io::{EspIOError, Write};
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use esp_idf_svc::sys::{self, EspError};

use crate::system::{Refusal, System};
use crate::{lock, logbuf};

/// Path that every request about one container begins with.
const CONTAINERS: &str = "/v1/containers/";
/// NVS namespace and key of the highest nonce a changing request has used.
const NVS_NAMESPACE: &str = "edge-dev";
const NVS_NONCE: &str = "nonce";

/// Who the device says it is, in `/v1/info` and in its announcement.
#[derive(Clone)]
pub struct Identity {
    pub id: String,
    pub name: String,
}

/// Decides whether a request is let in.
struct Gate {
    token: Token,
    /// The highest nonce seen, and where it is kept across a restart.
    seen: Mutex<(u64, EspNvs<NvsDefault>)>,
}

impl Gate {
    /// Lets a request in when it is signed with the token and its nonce is
    /// new; otherwise gives the answer that refuses it. The nonce of a
    /// request that changes something is written to flash first, so that
    /// the request cannot be replayed after a restart, and the request is
    /// refused when that fails; one that only reads is not written, to
    /// spare the flash.
    fn admits(
        &self,
        method: &str,
        target: &str,
        body: &[u8],
        header: Option<&str>,
    ) -> Result<(), (u16, &'static str)> {
        const UNSIGNED: (u16, &str) = (
            401,
            "not signed with this device's token, or the nonce is not new",
        );
        let nonce = header
            .and_then(|h| edge_proto::verify(&self.token, method, target, body, h))
            .ok_or(UNSIGNED)?;
        let mut seen = lock(&self.seen);
        if nonce <= seen.0 {
            return Err(UNSIGNED);
        }
        if method != "GET" {
            if let Err(e) = seen.1.set_u64(NVS_NONCE, nonce) {
                log::warn!("[dev] nonce not saved: {e}");
                return Err((503, "the nonce could not be saved; nothing was changed"));
            }
        }
        seen.0 = nonce;
        Ok(())
    }
}

/// The running agent. Dropping it stops the HTTP server.
pub struct Agent {
    _server: EspHttpServer<'static>,
}

pub fn start(
    system: Arc<Mutex<System>>,
    token: Token,
    nvs: EspDefaultNvsPartition,
    identity: Identity,
    link_key: Option<[u8; 32]>,
) -> Result<Agent, EspError> {
    let nvs = EspNvs::new(nvs, NVS_NAMESPACE, true)?;
    let floor = nvs.get_u64(NVS_NONCE)?.unwrap_or(0);
    let gate = Arc::new(Gate {
        token,
        seen: Mutex::new((floor, nvs)),
    });

    let mut server = EspHttpServer::new(&Configuration {
        http_port: DEV_PORT,
        // A handler hashes the body and starts a thread.
        stack_size: 8 * 1024,
        // For the paths that end in a container's name.
        uri_match_wildcard: true,
        ..Default::default()
    })
    .map_err(|e| e.0)?;

    let who = identity.clone();
    let sys_ = system.clone();
    route(&mut server, &gate, "/v1/info", Method::Get, move |_, _| {
        // SAFETY: FFI queries without arguments.
        let (free, low, uptime) = unsafe {
            (
                sys::esp_get_free_heap_size(),
                sys::esp_get_minimum_free_heap_size(),
                sys::esp_timer_get_time() / 1000,
            )
        };
        let link = link_key.map_or(String::new(), |key| {
            format!("link_key={}\n", edge_proto::hex(&key))
        });
        let text = format!(
            "id={}\nname={}\nabi={ABI}\nchip=esp32\nfirmware={}\nuptime_ms={uptime}\nfree_heap={free}\nlowest_free_heap={low}\n{link}{}",
            who.id,
            who.name,
            env!("CARGO_PKG_VERSION"),
            lock(&sys_).store_info(),
        );
        (200, text)
    })?;

    let sys_ = system.clone();
    let list = move |_: &str, _| (200, lock(&sys_).containers());
    route(&mut server, &gate, "/v1/containers", Method::Get, list)?;

    // The sequence number is read before a container starts: its first
    // lines come after it, and so does the end of the one it replaces.
    // Run 0 is no run: a container that is installed and that nothing
    // starts now.
    let started = |seq: u32, outcome: Result<u32, Refusal>| match outcome {
        Ok(run) => (200, format!("run={run}\nseq={seq}\n")),
        Err((status, why)) => (status, format!("{why}\n")),
    };

    let sys_ = system.clone();
    let run = move |_: &str, module| started(logbuf::last(), lock(&sys_).run(module));
    route(&mut server, &gate, "/v1/run", Method::Put, run)?;

    let any = format!("{CONTAINERS}*");
    let sys_ = system.clone();
    let install = move |target: &str, module| {
        started(logbuf::last(), lock(&sys_).install(name_in(target), module))
    };
    route(&mut server, &gate, &any, Method::Put, install)?;

    let sys_ = system.clone();
    let uninstall = move |target: &str, _| match lock(&sys_).uninstall(name_in(target)) {
        Ok(()) => (200, String::new()),
        Err((status, why)) => (status, format!("{why}\n")),
    };
    route(&mut server, &gate, &any, Method::Delete, uninstall)?;

    let act = move |target: &str, _| {
        let seq = logbuf::last();
        match name_in(target).split_once('/') {
            Some((name, "start")) => started(seq, lock(&system).start(name)),
            Some((name, "stop")) => {
                lock(&system).stop(name);
                (200, String::new())
            }
            _ => (
                404,
                "a container is told to `start` or to `stop`\n".to_string(),
            ),
        }
    };
    route(&mut server, &gate, &any, Method::Post, act)?;

    route(&mut server, &gate, "/v1/logs", Method::Get, |target, _| {
        let after = target
            .split_once("?after=")
            .and_then(|(_, n)| n.parse().ok())
            .unwrap_or(0);
        (200, logbuf::after(after))
    })?;

    announce(identity);
    log::info!("[dev] agent on port {DEV_PORT}");
    Ok(Agent { _server: server })
}

/// What follows `/v1/containers/` in a request target, without a query.
fn name_in(target: &str) -> &str {
    let path = target.split('?').next().unwrap_or(target);
    path.strip_prefix(CONTAINERS).unwrap_or("")
}

/// Registers `answer` for one path: it gets the request target and body of
/// a request that passed the gate, and gives a status and a text body.
fn route<F>(
    server: &mut EspHttpServer<'static>,
    gate: &Arc<Gate>,
    path: &str,
    method: Method,
    answer: F,
) -> Result<(), EspError>
where
    F: Fn(&str, Vec<u8>) -> (u16, String) + Send + 'static,
{
    let gate = gate.clone();
    let name = match method {
        Method::Get => "GET",
        Method::Put => "PUT",
        Method::Post => "POST",
        Method::Delete => "DELETE",
        _ => unreachable!("the agent has no route of another method"),
    };
    server.fn_handler(
        path,
        method,
        move |mut request: Request<&mut EspHttpConnection>| -> Result<(), EspIOError> {
            let (status, text) = match admit(&mut request, &gate, name) {
                Ok((target, body)) => answer(&target, body),
                Err(refusal) => refusal,
            };
            let headers = [("Content-Type", "text/plain; charset=utf-8")];
            request
                .into_response(status, None, &headers)?
                .write_all(text.as_bytes())
        },
    )?;
    Ok(())
}

/// Reads a request and puts it to the gate. Gives its target and body, or
/// the answer that refuses it.
fn admit(
    request: &mut Request<&mut EspHttpConnection>,
    gate: &Gate,
    method: &str,
) -> Result<(String, Vec<u8>), (u16, String)> {
    let refuse = |status, text: &str| Err((status, format!("{text}\n")));
    if !request.header(ABI_HEADER).is_some_and(edge_proto::abi_runs) {
        return refuse(406, &format!("this device runs runtime ABI {ABI}"));
    }
    let Ok(len) = request
        .header("Content-Length")
        .map_or(Ok(0), str::parse::<usize>)
    else {
        return refuse(400, "the Content-Length is not a number");
    };
    // A module, and before it its manifest (C1 §1).
    if len > MAX_MODULE + edge_core::manifest::MAX_BYTES {
        return refuse(413, &format!("a module is at most {MAX_MODULE} bytes"));
    }
    let mut body = Vec::new();
    if body.try_reserve_exact(len).is_err() {
        return refuse(507, "no memory for the request");
    }
    body.resize(len, 0);
    let mut filled = 0;
    while filled < body.len() {
        match request.read(&mut body[filled..]) {
            Ok(n) if n > 0 => filled += n,
            _ => return refuse(400, "the request body ended early"),
        }
    }
    let target = request.uri().to_string();
    gate.admits(method, &target, &body, request.header(AUTH_HEADER))
        .map_err(|(status, text)| (status, format!("{text}\n")))?;
    Ok((target, body))
}

/// Broadcasts who the device is every 2 s (C5 §8.2), for networks without
/// mDNS. The datagram carries no secret.
fn announce(identity: Identity) {
    let datagram = Announce {
        id: identity.id,
        name: identity.name,
        abi: ABI.into(),
        chip: "esp32".into(),
    }
    .encode();
    let spawned = thread::Builder::new()
        .name("dev-announce".into())
        .stack_size(4 * 1024)
        .spawn(move || {
            let mut said = false;
            loop {
                // Bound again after a failure: the socket does not survive
                // every change of the Wi-Fi link.
                if let Ok(socket) = UdpSocket::bind(("0.0.0.0", 0)) {
                    let _ = socket.set_broadcast(true);
                    while socket
                        .send_to(&datagram, ("255.255.255.255", ANNOUNCE_PORT))
                        .is_ok()
                    {
                        if !said {
                            log::info!("[dev] announcing on UDP port {ANNOUNCE_PORT}");
                            said = true;
                        }
                        thread::sleep(Duration::from_secs(2));
                    }
                }
                thread::sleep(Duration::from_secs(2));
            }
        });
    if let Err(e) = spawned {
        log::warn!("[dev] no announcements: {e}");
    }
}
