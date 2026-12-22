//! An edge container that never returns: it says so once, then loops without
//! calling the host again. The host ends it all the same: when its
//! `run_slice` has passed (contract C1 §8, exit 241), or sooner when it is
//! stopped (exit 240).

#![no_std]

#[link(wasm_import_module = "edge:log@1")]
extern "C" {
    /// Host: log `len` bytes at `ptr` (UTF-8) under this container's name,
    /// at `level` (2 is info).
    fn write(level: u32, ptr: *const u8, len: usize) -> i32;
}

#[no_mangle]
pub extern "C" fn _start() {
    let msg = b"spinning until the host ends it";
    // SAFETY: the host only reads `len` bytes from our own linear memory.
    unsafe { write(2, msg.as_ptr(), msg.len()) };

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
