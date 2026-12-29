//! What a container written in Rust needs of the edge host API (contract
//! C2): the calls with Rust types, the events of `poll`, and on top of the
//! messages of `edge:ipc@1` the frames of services (contract C3 §4, §5),
//! for a client and for a provider. No allocator is needed: everything is
//! read from and written into buffers of the caller.
//!
//! A container is a `cdylib` with `#![no_std]` that exports `_start`.
#![no_std]

pub mod batch;
pub mod cbor;
pub mod ipc;
pub mod rpc;
pub mod sys;

use core::fmt;

/// A status of the host that says a call failed (contract README): the
/// code, which is positive here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Errno(pub u32);

impl Errno {
    /// The caller's manifest does not grant it.
    pub const PERMISSION_DENIED: Errno = Errno(1);
    /// An argument is not one the call takes.
    pub const INVALID_ARGUMENT: Errno = Errno(2);
    /// Nothing is ready now.
    pub const WOULD_BLOCK: Errno = Errno(6);
    /// The pid does not exist or has ended.
    pub const NO_SUCH_PROCESS: Errno = Errno(8);
    /// Not here, or not yet.
    pub const NOT_SUPPORTED: Errno = Errno(9);
    /// The buffer is smaller than what would be written.
    pub const BUFFER_TOO_SMALL: Errno = Errno(11);
    /// The receiver cannot take more now.
    pub const BUSY: Errno = Errno(17);
}

/// What a call of the host returned: a value, or the status of a failure.
pub(crate) fn checked(status: i32) -> Result<u32, Errno> {
    match status {
        0.. => Ok(status as u32),
        _ => Err(Errno(status.unsigned_abs())),
    }
}

/// An event of [`poll`] (C2 §4.3).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Event {
    /// What happened: one of the constants of this type.
    pub kind: u16,
    /// Not used yet.
    pub flags: u16,
    /// The handle it is about, or 0.
    pub handle: u32,
    /// The first value: firings of a timer, the level of a pin, the length
    /// of a message, the grace time of a stop.
    pub a: u32,
    /// The second: the pid of a message's sender, the reason of a stop.
    pub b: u32,
}

impl Event {
    /// A message is at the head of the mailbox.
    pub const MESSAGE: u16 = 1;
    /// A timer fired.
    pub const TIMER: u16 = 5;
    /// A watched pin changed.
    pub const PIN: u16 = 6;
    /// The container is asked to stop, and has the grace time to do it.
    pub const STOP: u16 = 7;
}

/// Waits for events, at most `timeout_ms` milliseconds, or without an end
/// if that is negative. Gives how many of `events` were written.
pub fn poll(events: &mut [Event], timeout_ms: i32) -> usize {
    // SAFETY: the host writes at most `len` events into the slice.
    let n = unsafe { sys::poll(events.as_mut_ptr(), events.len() as u32, timeout_ms) };
    n.max(0) as usize
}

/// A timer that fires after `delay_ms`, and then every `period_ms` if that
/// is more than 0. Gives its handle.
pub fn timer(delay_ms: u32, period_ms: u32) -> Result<u32, Errno> {
    // SAFETY: a call without pointers.
    checked(unsafe { sys::timer(delay_ms as i32, period_ms as i32) })
}

/// Closes a handle.
pub fn close(handle: u32) {
    // SAFETY: a call without pointers.
    unsafe { sys::close(handle as i32) };
}

/// Microseconds since the device started.
pub fn monotonic_us() -> u64 {
    // SAFETY: a call without arguments.
    unsafe { sys::monotonic_us() as u64 }
}

/// The time of day in Unix milliseconds. `NOT_SUPPORTED` until the device
/// has it from the cloud (C6 §3.4).
pub fn wall_ms() -> Result<i64, Errno> {
    let mut ms = 0i64;
    // SAFETY: the host writes 8 bytes.
    checked(unsafe { sys::wall_ms(&mut ms) })?;
    Ok(ms)
}

/// Queues a message for the cloud, best effort (C2 §6.11). `BUSY` when too
/// much waits already: the caller keeps it and tries again later.
pub fn publish(topic: &str, payload: &[u8]) -> Result<(), Errno> {
    // SAFETY: the bytes of both are read before the call returns.
    let status = unsafe {
        sys::publish(
            topic.as_ptr(),
            topic.len() as u32,
            payload.as_ptr(),
            payload.len() as u32,
            0,
        )
    };
    checked(status).map(|_| ())
}

/// The pid of this instance.
pub fn pid() -> u32 {
    let mut me = [0u8; 24];
    // SAFETY: the host writes 24 bytes.
    unsafe { sys::self_(me.as_mut_ptr()) };
    u32::from_le_bytes([me[0], me[1], me[2], me[3]])
}

/// Ends the container with `code`, 0 to 239.
pub fn exit(code: u8) -> ! {
    // SAFETY: a call without pointers, which does not return.
    unsafe { sys::exit(i32::from(code)) };
    core::arch::wasm32::unreachable()
}

/// A level of the log.
#[derive(Debug, Clone, Copy)]
pub enum Level {
    /// For following the code.
    Trace = 0,
    /// For finding a fault.
    Debug = 1,
    /// What an operator wants to see.
    Info = 2,
    /// Something is not as it should be.
    Warn = 3,
    /// Something failed.
    Error = 4,
}

/// Writes a line to the log.
pub fn log(level: Level, text: &str) {
    // SAFETY: the bytes of `text` are read before the call returns.
    unsafe { sys::write(level as u32, text.as_ptr(), text.len()) };
}

/// A line of the log of at most 120 bytes, put together from texts and
/// numbers; what does not fit is cut off.
///
/// It can also be written with `write!`, but `core::fmt` makes a module
/// several times larger, and a device keeps a module in memory.
pub struct Line {
    bytes: [u8; 120],
    len: usize,
}

impl Line {
    /// An empty line.
    pub const fn new() -> Line {
        Line {
            bytes: [0; 120],
            len: 0,
        }
    }

    fn push(&mut self, text: &[u8]) {
        let take = text.len().min(self.bytes.len() - self.len);
        self.bytes[self.len..self.len + take].copy_from_slice(&text[..take]);
        self.len += take;
    }

    /// With `text` at its end.
    pub fn text(mut self, text: &str) -> Line {
        let mut take = text.len().min(self.bytes.len() - self.len);
        // Not in the middle of a character.
        while !text.is_char_boundary(take) {
            take -= 1;
        }
        self.push(&text.as_bytes()[..take]);
        self
    }

    /// With `n` in decimal at its end.
    pub fn num(mut self, mut n: u64) -> Line {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.push(&digits[at..]);
        self
    }

    /// Writes it to the log.
    pub fn log(&self, level: Level) {
        // SAFETY: the first `len` bytes are read before the call returns.
        unsafe { sys::write(level as u32, self.bytes.as_ptr(), self.len) };
    }

    /// Writes it to the log at the level info.
    pub fn info(&self) {
        self.log(Level::Info);
    }

    /// Writes it to the log at the level error.
    pub fn error(&self) {
        self.log(Level::Error);
    }
}

impl Default for Line {
    fn default() -> Line {
        Line::new()
    }
}

impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        *self = core::mem::take(self).text(text);
        Ok(())
    }
}

/// A line of the log that starts with `text`.
pub fn line(text: &str) -> Line {
    Line::new().text(text)
}

#[cfg(all(feature = "panic", target_arch = "wasm32"))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
