//! The exports and imports of the module, its three buffers and its one
//! instance.
//!
//! `unsafe` is written here for two things only, as in `ravm-cf`
//! (docs/engineering_setup.md §5.1): to export a function under its own
//! name, and to declare the functions of the host. Neither reads or
//! writes memory: the host writes to and reads from buffers this module
//! owns, and no address a host gave is read through.
#![allow(unsafe_code)]

use crate::{Answer, Calls, Refusal};
use std::cell::RefCell;
use timeseries_core::{Store, Table};

mod raw {
    // A key crosses as its two halves, as a number of JavaScript does
    // not hold it. What gives an `i32` gives a negative one if it failed.
    #[link(wasm_import_module = "timeseries_host")]
    unsafe extern "C" {
        /// Puts a row.
        pub(super) safe fn put(table: i32, high: u32, low: u32, at: *const u8, len: usize) -> i32;
        /// Deletes the rows between two keys, and says how many.
        pub(super) safe fn delete(table: i32, fh: u32, fl: u32, th: u32, tl: u32) -> i32;
        /// Begins to read the rows between two keys, in the place of any
        /// that were being read.
        pub(super) safe fn scan(table: i32, fh: u32, fl: u32, th: u32, tl: u32) -> i32;
        /// Goes to the next row: 1 if there is one, 0 if not.
        pub(super) safe fn next() -> i32;
        /// The halves of the row's key, and the length of its value.
        pub(super) safe fn high() -> u32;
        pub(super) safe fn low() -> u32;
        pub(super) safe fn length() -> usize;
        /// Writes its value to `at`.
        pub(super) safe fn take(at: *mut u8);
    }
}

fn halves(key: i64) -> (u32, u32) {
    ((key >> 32) as u32, key as u32)
}

fn did(result: i32) -> Result<usize, ()> {
    usize::try_from(result).map_err(|_| ())
}

/// The rows of the host. A transaction is the host's: it undoes what a
/// call wrote if the call is refused.
struct Imports;

impl Store for Imports {
    type Error = ();

    fn put(&mut self, table: Table, key: i64, value: &[u8]) -> Result<(), ()> {
        let (high, low) = halves(key);
        did(raw::put(
            table as i32,
            high,
            low,
            value.as_ptr(),
            value.len(),
        ))
        .map(|_| ())
    }

    fn delete(&mut self, table: Table, from: i64, to: i64) -> Result<usize, ()> {
        let ((fh, fl), (th, tl)) = (halves(from), halves(to));
        did(raw::delete(table as i32, fh, fl, th, tl))
    }

    fn scan(
        &self,
        table: Table,
        from: i64,
        to: i64,
        each: &mut dyn FnMut(i64, &[u8]) -> bool,
    ) -> Result<(), ()> {
        let ((fh, fl), (th, tl)) = (halves(from), halves(to));
        did(raw::scan(table as i32, fh, fl, th, tl))?;
        let mut value = Vec::new();
        while did(raw::next())? == 1 {
            value.resize(raw::length(), 0);
            raw::take(value.as_mut_ptr());
            let key = i64::from(raw::high()) << 32 | i64::from(raw::low());
            if !each(key, &value) {
                break;
            }
        }
        Ok(())
    }

    fn commit(&mut self) -> Result<(), ()> {
        Ok(())
    }
}

struct Instance {
    calls: Calls<Imports>,
    input: Vec<f64>,
    bytes: Vec<u8>,
    output: Vec<f64>,
}

thread_local! {
    static INSTANCE: RefCell<Instance> = const {
        RefCell::new(Instance {
            calls: Calls::new(),
            input: Vec::new(),
            bytes: Vec::new(),
            output: Vec::new(),
        })
    };
}

fn with<T>(busy: T, call: impl FnOnce(&mut Instance) -> T) -> T {
    INSTANCE.with(|instance| match instance.try_borrow_mut() {
        Ok(mut instance) => call(&mut instance),
        Err(_) => busy,
    })
}

/// Gives the input to a call and keeps what it gave.
fn call(call: impl FnOnce(&mut Calls<Imports>, &[f64]) -> Answer) -> i32 {
    call_with_bytes(|calls, input, _| call(calls, input))
}

/// The same for a call that takes the bytes too.
fn call_with_bytes(call: impl FnOnce(&mut Calls<Imports>, &[f64], &[u8]) -> Answer) -> i32 {
    with(Refusal::State as i32, |instance| {
        let input = std::mem::take(&mut instance.input);
        let bytes = std::mem::take(&mut instance.bytes);
        match call(&mut instance.calls, &input, &bytes) {
            Ok(output) => {
                instance.output = output;
                i32::try_from(instance.output.len()).unwrap_or(Refusal::Input as i32)
            }
            Err(refusal) => refusal as i32,
        }
    })
}

/// Makes `buffer` hold `count` zeros, and gives its address; 0 if there is
/// no memory for it.
fn room<T: Clone + Default>(buffer: &mut Vec<T>, count: u32) -> *const T {
    *buffer = Vec::new();
    let count = count as usize;
    if buffer.try_reserve_exact(count).is_err() {
        return std::ptr::null();
    }
    buffer.resize(count, T::default());
    buffer.as_ptr()
}

/// The address of the input buffer, which holds `count` floats from now
/// on; 0 if the module cannot give it.
#[unsafe(no_mangle)]
pub extern "C" fn ts_input(count: u32) -> *const f64 {
    with(std::ptr::null(), |instance| {
        room(&mut instance.input, count)
    })
}

/// The same of the buffer for the bytes of a batch.
#[unsafe(no_mangle)]
pub extern "C" fn ts_bytes(count: u32) -> *const u8 {
    with(std::ptr::null(), |instance| {
        room(&mut instance.bytes, count)
    })
}

/// The address of what the last call gave.
#[unsafe(no_mangle)]
pub extern "C" fn ts_output() -> *const f64 {
    with(std::ptr::null(), |instance| instance.output.as_ptr())
}

/// [`Calls::open`].
#[unsafe(no_mangle)]
pub extern "C" fn ts_open() -> i32 {
    call(|calls, _| calls.open(Imports))
}

/// [`Calls::write`].
#[unsafe(no_mangle)]
pub extern "C" fn ts_write() -> i32 {
    call(Calls::write)
}

/// [`Calls::batch`].
#[unsafe(no_mangle)]
pub extern "C" fn ts_batch() -> i32 {
    call_with_bytes(Calls::batch)
}

/// [`Calls::read`].
#[unsafe(no_mangle)]
pub extern "C" fn ts_read() -> i32 {
    call(Calls::read)
}

/// [`Calls::summaries`].
#[unsafe(no_mangle)]
pub extern "C" fn ts_summaries() -> i32 {
    call(Calls::summaries)
}

/// [`Calls::series`].
#[unsafe(no_mangle)]
pub extern "C" fn ts_series() -> i32 {
    call(Calls::series)
}

/// [`Calls::close`].
#[unsafe(no_mangle)]
pub extern "C" fn ts_close() -> i32 {
    call(Calls::close)
}

/// [`Calls::delete`].
#[unsafe(no_mangle)]
pub extern "C" fn ts_delete() -> i32 {
    call(Calls::delete)
}
