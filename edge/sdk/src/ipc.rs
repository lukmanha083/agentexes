//! Messages between containers (contract C3 §3, §6).

use crate::cbor::Reader;
use crate::{checked, sys, Errno};

/// The pid of the system manager.
pub const SYSTEM: u32 = 1;
/// The message type of the host's word that a watched instance ended:
/// `[pid, gid, exit_code]`.
pub const TERMINATED: u32 = 0;
/// The first message type that is an application's own.
pub const APPLICATION: u32 = 64;

/// What the host says of a message that was read.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stamp {
    /// The pid of its sender.
    pub from: u32,
    /// The gid of its sender.
    pub gid: u32,
    /// Its type.
    pub kind: u32,
}

/// Sends `payload` as a message of type `kind` to `pid`.
pub fn send(pid: u32, kind: u32, payload: &[u8]) -> Result<(), Errno> {
    // SAFETY: the bytes of `payload` are copied before the call returns.
    checked(unsafe { sys::send(pid, kind, payload.as_ptr(), payload.len() as u32) }).map(|_| ())
}

/// Takes the message at the head of the mailbox into `buf`: its stamp and
/// its bytes. `WOULD_BLOCK` if there is none.
/// `BUFFER_TOO_SMALL` leaves it there, and nothing after it is read: give
/// a buffer of the manifest's `limits.message_bytes`, which no message
/// exceeds, and of 32 bytes at least, for what the host itself says
/// (`TERMINATED`, and the reply for a provider that ended).
pub fn recv(buf: &mut [u8]) -> Result<(Stamp, &[u8]), Errno> {
    let mut info = [0u32; 3];
    // SAFETY: the host writes at most `len` bytes into `buf`, and 12 into
    // `info`.
    let len = checked(unsafe { sys::recv(buf.as_mut_ptr(), buf.len() as u32, info.as_mut_ptr()) })?;
    let stamp = Stamp {
        from: info[0],
        gid: info[1],
        kind: info[2],
    };
    Ok((stamp, &buf[..len as usize]))
}

/// Asks for a `TERMINATED` message when `pid` ends.
pub fn watch(pid: u32) -> Result<(), Errno> {
    // SAFETY: a call without pointers.
    checked(unsafe { sys::watch(pid) }).map(|_| ())
}

/// Provides the service from now on, with the tags of the manifest. Gives
/// the service id.
pub fn listen(uuid: &[u8; 16], major: u32, minor: u32, priority: u32) -> Result<u32, Errno> {
    // SAFETY: the host reads the 16 bytes of the UUID, and no tags.
    checked(unsafe { sys::listen(uuid.as_ptr(), major, minor, priority, core::ptr::null(), 0) })
}

/// The pid of the provider of the service to use: the one of the highest
/// priority that runs and that this container may use. `None` if none
/// runs; the host then starts one that is installed for it, and a later
/// call finds it. `BUFFER_TOO_SMALL` if more run than fit 256 bytes.
pub fn discover(uuid: &[u8; 16], major: u32, min_minor: u32) -> Result<Option<u32>, Errno> {
    let mut buf = [0u8; 256];
    let mut need = 0u32;
    // SAFETY: the host reads the 16 bytes of the UUID and writes at most
    // `len` bytes into `buf`, and 4 into `need`.
    let status = unsafe {
        sys::discover(
            uuid.as_ptr(),
            major,
            min_minor,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut need,
        )
    };
    let len = checked(status)? as usize;
    let mut reader = Reader::new(&buf[..len]);
    let first = match reader.array() {
        Some(0) | None => return Ok(None),
        Some(_) => reader.array().and_then(|_| reader.uint()),
    };
    Ok(first.and_then(|pid| u32::try_from(pid).ok()))
}
