//! An edge container that uses what its manifest grants it (contract C1
//! §7): pin 2, where most ESP32 boards have a LED, which it turns on and
//! off twice a second; and a key-value store, in which it counts how
//! often it was started. The count outlives the container, a restart and
//! a new version, and goes when the container is uninstalled. Without the
//! grants in `manifest.json` the device does not take the module.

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

mod gpio {
    #[link(wasm_import_module = "edge:gpio@1")]
    extern "C" {
        /// Host: a handle to `pin`; `mode` 1 drives it, `pull` 0 is none.
        pub fn open(pin: u32, mode: u32, pull: u32) -> i32;
        /// Host: drives the pin high (1) or low (0).
        pub fn set(handle: i32, level: u32) -> i32;
    }
}

mod kv {
    #[link(wasm_import_module = "edge:kv@1")]
    extern "C" {
        /// Host: a handle to the container's store; `scope` 1 is flash.
        pub fn open(scope: u32) -> i32;
        /// Host: the value of a key into `buf`: its length, or an error.
        pub fn get(
            h: i32,
            key: *const u8,
            key_len: u32,
            buf: *mut u8,
            cap: u32,
            need: *mut u32,
        ) -> i32;
        /// Host: sets a key; the old or the new value survives a power cut.
        pub fn set(h: i32, key: *const u8, key_len: u32, val: *const u8, val_len: u32) -> i32;
    }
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
/// The pin of the LED.
const LED: u32 = 2;
/// Milliseconds the LED is on, and off.
const HALF: i32 = 500;
/// The status of a host call for a key that is not there.
const NO_SUCH_RESOURCE: i32 = -3;
/// The key of the count.
const STARTS: &[u8] = b"starts";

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

/// Counts this start in the store, and gives the count.
fn count_start() -> Option<u32> {
    // SAFETY: a host call without pointers.
    let store = unsafe { kv::open(1) };
    if store < 0 {
        return None;
    }
    let mut value = [0u8; 4];
    let mut need = 0;
    let key = (STARTS.as_ptr(), STARTS.len() as u32);
    // SAFETY: the host reads the key, and writes at most 4 bytes to
    // `value` and 4 to `need`.
    let had = unsafe { kv::get(store, key.0, key.1, value.as_mut_ptr(), 4, &mut need) };
    let starts = match had {
        4 => u32::from_le_bytes(value) + 1,
        // Not there on the first start.
        NO_SUCH_RESOURCE => 1,
        // Not read: the count that is there stays.
        _ => return None,
    };
    let value = starts.to_le_bytes();
    // SAFETY: the host reads the key and 4 bytes of `value`.
    let set = unsafe { kv::set(store, key.0, key.1, value.as_ptr(), 4) };
    (set == 0).then_some(starts)
}

#[no_mangle]
pub extern "C" fn _start() {
    let mut buf = [0u8; 32];
    match count_start() {
        Some(starts) => say(2, with_number(&mut buf, b"start ", starts)),
        None => say(4, b"no store"),
    }
    // SAFETY: host calls without pointers.
    let (led, ticker) = unsafe { (gpio::open(LED, 1, 0), timer(HALF, HALF)) };
    if led < 0 || ticker < 0 {
        say(4, b"no pin or no timer");
        return;
    }
    let mut on = false;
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
                // An odd number of firings since it was last read turns
                // the LED over.
                TIMER if event.handle == ticker as u32 && event.a % 2 == 1 => {
                    on = !on;
                    // SAFETY: a host call without pointers.
                    unsafe { gpio::set(led, u32::from(on)) };
                }
                // The host gives the pin back when the container ends.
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
