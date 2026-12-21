//! Smallest edge container (step 3b). Imports one host function, `edge.log`,
//! and exports `run(id, rounds)`, which hashes a buffer `rounds` times and logs
//! the result, so two instances side by side can be told apart.

#![no_std]

#[link(wasm_import_module = "edge")]
extern "C" {
    /// Host: log `len` bytes at `ptr` (UTF-8) under this instance's name.
    fn log(ptr: *const u8, len: usize);
}

fn say(msg: &[u8]) {
    // SAFETY: the host only reads `len` bytes from our own linear memory.
    unsafe { log(msg.as_ptr(), msg.len()) }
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

#[no_mangle]
pub extern "C" fn run(id: u32, rounds: u32) -> u32 {
    let mut buf = [0u8; 64];
    say(with_number(&mut buf, b"hello from container ", id));

    // FNV-1a over a 1 KiB buffer, `rounds` times: enough work to time.
    let mut data = [0u8; 1024];
    for (i, b) in data.iter_mut().enumerate() {
        *b = (i as u32 ^ id) as u8;
    }
    let mut hash: u32 = 0x811c_9dc5;
    for _ in 0..rounds {
        for &b in &data {
            hash = (hash ^ b as u32).wrapping_mul(0x0100_0193);
        }
    }
    say(with_number(&mut buf, b"done, hash ", hash));
    hash
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
