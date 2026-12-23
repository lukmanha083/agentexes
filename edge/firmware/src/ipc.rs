//! The exchange of messages between the containers of the device
//! (contract C3; `edge_core::ipc` has its rules), and who is woken when
//! it has something for them. An instance's pid is the number of its run,
//! and its gid the same, until a container has more than one instance.

use std::sync::Mutex;

use edge_core::ipc::{Exchange, Member};

use crate::container::Shared;
use crate::{host, lock};

/// The exchange, and the slot of every instance in it.
struct Ipc {
    exchange: Exchange,
    instances: Vec<(u32, Shared)>,
}

static IPC: Mutex<Ipc> = Mutex::new(Ipc {
    exchange: Exchange::new(),
    instances: Vec::new(),
});

/// What `f` makes of the exchange. No slot is locked by `f`: an instance
/// that polls holds its own while it asks the exchange.
pub fn with<T>(f: impl FnOnce(&mut Exchange) -> T) -> T {
    f(&mut lock(&IPC).exchange)
}

/// Wakes the instance `pid`, if it waits in `poll`: it has a message.
pub fn wake(pid: u32) {
    let shared = {
        let ipc = lock(&IPC);
        let found = ipc.instances.iter().find(|(known, _)| *known == pid);
        found.map(|(_, shared)| shared.clone())
    };
    if let Some(shared) = shared {
        // Under its slot's lock: between its look at the exchange and
        // its wait, the instance holds it.
        let _slot = lock(&shared.0);
        shared.1.notify_all();
    }
}

/// The instance `pid` runs from now on.
pub fn join(pid: u32, member: Member, shared: &Shared) {
    let mut ipc = lock(&IPC);
    ipc.instances.push((pid, shared.clone()));
    ipc.exchange.join(pid, pid, member);
}

/// The instance `pid` has ended with `code`: those it leaves something
/// for are woken (C3 §8).
pub fn leave(pid: u32, code: u8) {
    let told = {
        let mut ipc = lock(&IPC);
        ipc.instances.retain(|(known, _)| *known != pid);
        ipc.exchange.leave(host::now(), pid, code)
    };
    for pid in told {
        wake(pid);
    }
    crate::manager::gone(pid);
}
