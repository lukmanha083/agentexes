//! An edge container that keeps running, as one that reads a sensor would:
//! it sets a timer, waits in `poll` and logs each time the timer fires.
//! Waiting is not computing, so its `run_slice` never passes (contract C1
//! §8). When it is asked to stop it says so and returns, which is exit 0.

#![no_std]

#[link(wasm_import_module = "edge:core@1")]
extern "C" {
    /// Host: waits for events, at most `timeout_ms` (-1: without limit),
    /// writes up to `max` records of 16 bytes at `events` and returns how
    /// many (C2 §4).
    fn poll(events: *mut Event, max: u32, timeout_ms: i32) -> i32;
}

#[link(wasm_import_module = "edge:time@1")]
extern "C" {
    /// Host: a handle to a timer that fires after `delay_ms`, then every
    /// `period_ms`.
    fn timer(delay_ms: i32, period_ms: i32) -> i32;
}

#[link(wasm_import_module = "edge:log@1")]
extern "C" {
    /// Host: log `len` bytes at `ptr` (UTF-8) under this container's name,
    /// at `level` (2 is info, 4 is error).
    fn write(level: u32, ptr: *const u8, len: usize) -> i32;
}

/// An event record of `poll` (C2 §4.2).
#[repr(C)]
#[derive(Clone, Copy)]
struct Event {
    kind: u16,
    flags: u16,
    handle: u32,
    a: u32,
    b: u32,
}

const TIMER: u16 = 5;
const STOP: u16 = 7;
/// Milliseconds between two ticks.
const PERIOD: i32 = 1000;

fn say(level: u32, msg: &[u8]) {
    // SAFETY: the host only reads `len` bytes from our own linear memory.
    unsafe { write(level, msg.as_ptr(), msg.len()) };
}

/// Formats `prefix` + decimal `n` into `buf`, returns the used part.
fn with_number<'a>(buf: &'a mut [u8; 32], prefix: &[u8], mut n: u32) -> &'a [u8] {
    let mut digits = [0u8; 10];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let total = prefix.len() + digits.len() - i;
    buf[..prefix.len()].copy_from_slice(prefix);
    buf[prefix.len()..total].copy_from_slice(&digits[i..]);
    &buf[..total]
}

#[no_mangle]
pub extern "C" fn _start() {
    // SAFETY: a host call without pointers.
    let ticker = unsafe { timer(PERIOD, PERIOD) };
    if ticker < 0 {
        say(4, b"no timer");
        return;
    }
    let mut ticks = 0;
    let mut events = [Event {
        kind: 0,
        flags: 0,
        handle: 0,
        a: 0,
        b: 0,
    }; 4];
    loop {
        // SAFETY: the host writes at most 4 records into `events`.
        let n = unsafe { poll(events.as_mut_ptr(), events.len() as u32, -1) };
        for event in events.iter().take(n.max(0) as usize) {
            match event.kind {
                // `a` is how often it fired since it was last read.
                TIMER if event.handle == ticker as u32 => {
                    ticks += event.a;
                    let mut buf = [0u8; 32];
                    say(2, with_number(&mut buf, b"tick ", ticks));
                }
                STOP => {
                    say(2, b"asked to stop");
                    return;
                }
                // A later host may have kinds this container does not know.
                _ => {}
            }
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
