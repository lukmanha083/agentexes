//! Smallest edge container. Imports one host function, `write` of
//! `edge:log@1`, and exports `_start`, the entry of contract C2 §2: it hashes a buffer, so that
//! there is some work to time, and logs the result.

#![no_std]

#[link(wasm_import_module = "edge:log@1")]
extern "C" {
    /// Host: log `len` bytes at `ptr` (UTF-8) under this container's name,
    /// at `level` (2 is info).
    fn write(level: u32, ptr: *const u8, len: usize) -> i32;
}

fn say(msg: &[u8]) {
    // SAFETY: the host only reads `len` bytes from our own linear memory.
    unsafe { write(2, msg.as_ptr(), msg.len()) };
}

/// Formats `prefix` + decimal `n` into `buf`, returns the used part.
fn with_number<'a>(buf: &'a mut [u8; 64], prefix: &[u8], mut n: u32) -> &'a [u8] {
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

/// Work to time: FNV-1a over 1 KiB, this many times.
const ROUNDS: u32 = 200;

#[no_mangle]
pub extern "C" fn _start() {
    say(b"hello from a container");

    let mut data = [0u8; 1024];
    for (i, b) in data.iter_mut().enumerate() {
        *b = i as u8;
    }
    let mut hash: u32 = 0x811c_9dc5;
    for _ in 0..ROUNDS {
        for &b in &data {
            hash = (hash ^ b as u32).wrapping_mul(0x0100_0193);
        }
    }
    let mut buf = [0u8; 64];
    say(with_number(&mut buf, b"done, hash ", hash));
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
