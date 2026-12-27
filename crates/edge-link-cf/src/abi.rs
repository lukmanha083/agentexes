//! The exports of the module and its two buffers.
//!
//! `unsafe` is written here to export a function under its own name and for
//! nothing else, as in `ravm-cf` (docs/engineering_setup.md §5.1). The host
//! writes to and reads from buffers this module owns.
#![allow(unsafe_code)]

use crate::{Answer, Refusal};
use std::cell::RefCell;

struct Buffers {
    input: Vec<u8>,
    output: Vec<u8>,
}

thread_local! {
    static BUFFERS: RefCell<Buffers> = const {
        RefCell::new(Buffers { input: Vec::new(), output: Vec::new() })
    };
}

fn with<T>(busy: T, call: impl FnOnce(&mut Buffers) -> T) -> T {
    BUFFERS.with(|buffers| match buffers.try_borrow_mut() {
        Ok(mut buffers) => call(&mut buffers),
        Err(_) => busy,
    })
}

/// Gives the input to a call, keeps what it gave, and says how long it is.
fn call(call: impl FnOnce(&[u8]) -> Answer) -> i32 {
    with(Refusal::Call as i32, |buffers| {
        match call(&std::mem::take(&mut buffers.input)) {
            Ok(output) => {
                buffers.output = output;
                i32::try_from(buffers.output.len()).unwrap_or(Refusal::Call as i32)
            }
            Err(refusal) => refusal as i32,
        }
    })
}

/// The address of the input, which holds `length` bytes from now on; 0 if
/// the module cannot give it.
#[unsafe(no_mangle)]
pub extern "C" fn link_input(length: u32) -> *const u8 {
    with(std::ptr::null(), |buffers| {
        buffers.input = Vec::new();
        let length = length as usize;
        if buffers.input.try_reserve_exact(length).is_err() {
            return std::ptr::null();
        }
        buffers.input.resize(length, 0);
        buffers.input.as_ptr()
    })
}

/// The address of what the last call gave.
#[unsafe(no_mangle)]
pub extern "C" fn link_output() -> *const u8 {
    with(std::ptr::null(), |buffers| buffers.output.as_ptr())
}

/// [`crate::envelope`].
#[unsafe(no_mangle)]
pub extern "C" fn link_envelope() -> i32 {
    call(crate::envelope)
}

/// [`crate::messages`].
#[unsafe(no_mangle)]
pub extern "C" fn link_messages() -> i32 {
    call(crate::messages)
}

/// [`crate::response`].
#[unsafe(no_mangle)]
pub extern "C" fn link_response() -> i32 {
    call(crate::response)
}
