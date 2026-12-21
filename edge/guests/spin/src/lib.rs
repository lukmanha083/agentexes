//! An edge container that never returns: it says so once, then loops without
//! calling the host again. The host has to be able to stop it all the same,
//! which is what pushing another module over it with `edge run` shows.

#![no_std]

#[link(wasm_import_module = "edge")]
extern "C" {
    /// Host: log `len` bytes at `ptr` (UTF-8) under this instance's name.
    fn log(ptr: *const u8, len: usize);
}

#[no_mangle]
pub extern "C" fn _start() {
    let msg = b"spinning until stopped";
    // SAFETY: the host only reads `len` bytes from our own linear memory.
    unsafe { log(msg.as_ptr(), msg.len()) }

    let mut n: u32 = 0;
    loop {
        // Kept by the optimiser: without it the loop is undefined behaviour
        // to LLVM and may be compiled to nothing.
        n = core::hint::black_box(n.wrapping_add(1));
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
