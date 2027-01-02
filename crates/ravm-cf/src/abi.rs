//! The exports and imports of the module (contract 07 §3, §4), the two
//! buffers through which bytes cross (§2), and the one instance.
//!
//! This is the one place where `unsafe` is written, and it is written
//! for two things only: to export a function under its own name, and to
//! declare the functions of the host. Neither reads or writes memory.
//! Bytes cross without it: the host is given the address of a buffer
//! this module owns and writes there, and the module reads its own
//! buffer; a host is given addresses in the module's memory and reads
//! from them. No address a host gave is ever read through.
#![allow(unsafe_code)]

use std::cell::RefCell;

use crate::host::Host;
use crate::runtime::{Refusal, Runtime};

/// The functions of the host, as the module imports them.
mod raw {
    #[link(wasm_import_module = "ravm_host")]
    unsafe extern "C" {
        pub(super) safe fn get(
            table: *const u8,
            table_len: usize,
            key: *const u8,
            key_len: usize,
        ) -> i64;
        pub(super) safe fn next(
            table: *const u8,
            table_len: usize,
            from: *const u8,
            from_len: usize,
        ) -> i64;
        pub(super) safe fn prev(
            table: *const u8,
            table_len: usize,
            before: *const u8,
            before_len: usize,
            bounded: i32,
        ) -> i64;
        pub(super) safe fn take(at: *mut u8, len: usize) -> i32;
        pub(super) safe fn commit(at: *const u8, len: usize) -> i32;
        pub(super) safe fn random(at: *mut u8, len: usize) -> i32;
        pub(super) safe fn log(level: i32, at: *const u8, len: usize) -> i32;
    }
}

/// The imports of the module.
#[derive(Debug, Clone, Copy)]
struct Imports;

impl Host for Imports {
    fn get(&self, table: &str, key: &[u8]) -> i64 {
        raw::get(table.as_ptr(), table.len(), key.as_ptr(), key.len())
    }

    fn next(&self, table: &str, from: &[u8]) -> i64 {
        raw::next(table.as_ptr(), table.len(), from.as_ptr(), from.len())
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> i64 {
        let bound = before.unwrap_or_default();
        raw::prev(
            table.as_ptr(),
            table.len(),
            bound.as_ptr(),
            bound.len(),
            i32::from(before.is_some()),
        )
    }

    fn take(&self, into: &mut [u8]) -> i32 {
        raw::take(into.as_mut_ptr(), into.len())
    }

    fn commit(&self, writes: &[u8]) -> i32 {
        raw::commit(writes.as_ptr(), writes.len())
    }

    fn random(&self, into: &mut [u8]) {
        raw::random(into.as_mut_ptr(), into.len());
    }

    fn log(&self, level: u8, line: &[u8]) {
        raw::log(i32::from(level), line.as_ptr(), line.len());
    }
}

/// The instance, with its two buffers.
struct Instance {
    runtime: Runtime<Imports>,
    input: Vec<u8>,
    output: Vec<u8>,
}

thread_local! {
    static INSTANCE: RefCell<Instance> = RefCell::new(Instance {
        runtime: Runtime::new(Imports),
        input: Vec::new(),
        output: Vec::new(),
    });
}

/// Does `call` with the instance. An export that is called while another
/// is under way, which a host must not do (contract 07 §6.1), is given
/// `busy`.
fn with<T>(busy: T, call: impl FnOnce(&mut Instance) -> T) -> T {
    let done = INSTANCE.try_with(|instance| {
        let mut instance = instance.try_borrow_mut().ok()?;
        Some(call(&mut instance))
    });
    done.ok().flatten().unwrap_or(busy)
}

/// An address of the module's memory as a host is given it.
fn address(at: *const u8) -> i32 {
    // Addresses are 32 bits wide here, and an `i32` of the boundary that
    // is an address is unsigned (contract 07 §1.1).
    (at.addr() as u32).cast_signed()
}

/// The result of an export that gives no bytes.
fn plain(result: Result<i32, Refusal>) -> i32 {
    result.unwrap_or_else(Refusal::code)
}

/// An export that gives bytes: leaves them in the output buffer and
/// returns their length, or the number of the refusal.
fn gives(call: impl FnOnce(&mut Runtime<Imports>) -> Result<Vec<u8>, Refusal>) -> i32 {
    with(Refusal::BadState.code(), |instance| {
        instance.output = Vec::new();
        match call(&mut instance.runtime) {
            Ok(output) => match i32::try_from(output.len()) {
                Ok(length) => {
                    instance.output = output;
                    length
                }
                Err(_) => Refusal::SystemLimit.code(),
            },
            Err(refusal) => refusal.code(),
        }
    })
}

/// An export that takes the `len` bytes of the input buffer, and gives
/// bytes.
fn takes(
    len: i32,
    call: impl FnOnce(&mut Runtime<Imports>, &[u8]) -> Result<Vec<u8>, Refusal>,
) -> i32 {
    let Some(input) = with(None, |instance| Some(core::mem::take(&mut instance.input))) else {
        return Refusal::BadState.code();
    };
    gives(|runtime| {
        if usize::try_from(len) != Ok(input.len()) {
            return Err(Refusal::BadInput);
        }
        call(runtime, &input)
    })
}

/// The number of the boundary (contract 07 §1.2).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_abi() -> i32 {
    crate::ABI
}

/// The address of the input buffer, which is `len` bytes long from now
/// on; 0 if the module cannot give it (contract 07 §2.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_input(len: i32) -> i32 {
    with(0, |instance| {
        instance.input = Vec::new();
        let Ok(len) = usize::try_from(len) else {
            return 0;
        };
        if instance.input.try_reserve_exact(len).is_err() {
            return 0;
        }
        instance.input.resize(len, 0);
        address(instance.input.as_ptr())
    })
}

/// The address of the output buffer (contract 07 §2.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_output() -> i32 {
    with(0, |instance| address(instance.output.as_ptr()))
}

/// Adds a module to the release (contract 07 §3.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_load(len: i32) -> i32 {
    takes(len, Runtime::load)
}

/// Holds a module for a release (contract 07 §3.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_hold(len: i32) -> i32 {
    takes(len, Runtime::hold)
}

/// Declares a release (contract 07 §3.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_release(len: i32) -> i32 {
    takes(len, Runtime::release)
}

/// The resources of the deployment (contract 09 §9.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_resources(len: i32) -> i32 {
    takes(len, Runtime::resources)
}

/// Activates the shard (contract 07 §3.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_open(len: i32) -> i32 {
    takes(len, Runtime::open)
}

/// Tells the shard the time (contract 07 §3.3).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_advance(now: i64) -> i32 {
    with(Refusal::BadState.code(), |instance| {
        plain(instance.runtime.advance(now))
    })
}

/// One shard slice (contract 07 §3.3).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_run() -> i32 {
    with(Refusal::BadState.code(), |instance| {
        plain(instance.runtime.run())
    })
}

/// Ends the open transaction if the shard is settled (contract 07 §3.3).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_persist() -> i32 {
    with(Refusal::BadState.code(), |instance| {
        plain(instance.runtime.persist())
    })
}

/// When the first timeout expires (contract 07 §3.3).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_next_timer() -> i64 {
    with(-1, |instance| instance.runtime.next_timer())
}

/// An actor made from outside (contract 07 §3.4).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_spawn(len: i32) -> i32 {
    takes(len, Runtime::spawn)
}

/// An actor made from outside that is granted resources (contract 09
/// §9.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_start(len: i32) -> i32 {
    takes(len, Runtime::start)
}

/// Whether the host gives the modules the shard asks for (contract 07
/// §3.10).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_fetching(len: i32) -> i32 {
    takes(len, Runtime::fetching)
}

/// The host has no module of an identity (contract 07 §3.10).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_absent(len: i32) -> i32 {
    takes(len, Runtime::absent)
}

/// Takes away the releases and modules no actor needs (contract 07
/// §3.10).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_retire(len: i32) -> i32 {
    takes(len, Runtime::retire)
}

/// The host is about to make a request (contract 09 §9.3).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_begun(len: i32) -> i32 {
    takes(len, Runtime::begun)
}

/// The result of a request (contract 09 §9.3).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_result(len: i32) -> i32 {
    takes(len, Runtime::result)
}

/// A message to an actor (contract 07 §3.4).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_send(len: i32) -> i32 {
    takes(len, Runtime::send)
}

/// The actor that has a name (contract 07 §3.4).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_whereis(len: i32) -> i32 {
    takes(len, Runtime::whereis)
}

/// What the shard is (contract 07 §3.5).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_status() -> i32 {
    gives(Runtime::status)
}

/// The levels the build runs at (contract 10 §6.2).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_levels() -> i32 {
    gives(Runtime::levels)
}

/// What the shard says of its load (contract 10 §3.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_busy() -> i32 {
    gives(Runtime::busy)
}

/// What an actor of the shard, or the shard, is (contract 10 §4.5).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_inspect(len: i32) -> i32 {
    takes(len, Runtime::inspect)
}

/// Turns the trace on and off (contract 10 §5.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_tracing(len: i32) -> i32 {
    takes(len, Runtime::tracing)
}

/// The records of the trace since the last call (contract 10 §5.2).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_trace() -> i32 {
    gives(Runtime::trace)
}

/// What the shard has for others (contract 08 §10.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_channels() -> i32 {
    gives(Runtime::channels)
}

/// The batch of the channel to a shard (contract 08 §10.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_batch(peer: i32) -> i32 {
    // The index of a shard is unsigned.
    gives(|runtime| runtime.batch(peer.cast_unsigned()))
}

/// An answer of another shard (contract 08 §10.1).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_acked(len: i32) -> i32 {
    takes(len, Runtime::acked)
}

/// A batch of another shard (contract 08 §10.2).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_deliver(len: i32) -> i32 {
    takes(len, Runtime::deliver)
}

/// What has happened in committed transactions (contract 07 §3.6).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_take() -> i32 {
    gives(Runtime::take)
}

/// Runs the checks of a store against the imports (contract 07 §5).
#[unsafe(no_mangle)]
pub extern "C" fn ravm_check_store() -> i32 {
    gives(Runtime::check_store)
}
