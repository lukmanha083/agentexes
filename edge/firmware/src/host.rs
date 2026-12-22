//! What a container may call: the first functions of the host API of
//! contract C2 (`edge:core@1`, `edge:time@1`, `edge:log@1`). Each returns a
//! status: zero or more for success, the negated error code otherwise.
//! `edge_proto::HOST_API` is the same list, as the development channel
//! checks a module's imports against it.

use core::ffi::{c_void, CStr};
use std::sync::PoisonError;
use std::time::Duration;

use edge_core::instance::EVENT_BYTES;
use edge_core::{exit, Errno};
use esp_idf_svc::sys::{self, wamr as w};

use crate::container::Context;
use crate::{lock, logbuf};

/// `(major << 16) | minor` of the runtime ABI.
const ABI: i32 = 1 << 16;
/// Most events one `poll` gives, whatever the guest asks for.
const MAX_EVENTS: u32 = 16;
/// Longest wait of `delay_us` (C2 §6.2).
const MAX_DELAY_US: u32 = 100_000;
/// Lines a container may log in one second (C2 §6.3); the rest are dropped.
const LOG_RATE: u32 = 20;

/// The export a host calls for a stop that no `poll` took (C2 §4.4).
pub const ON_STOP: &CStr = c"edge_on_stop";

/// Microseconds since boot.
pub fn now() -> u64 {
    // SAFETY: FFI query without arguments. The timer never goes back.
    unsafe { sys::esp_timer_get_time() as u64 }
}

/// Registers the host API with WAMR. Once, after the runtime is started.
pub fn register() -> bool {
    let native =
        |symbol: &'static CStr, func: *mut c_void, signature: &'static CStr| w::NativeSymbol {
            symbol: symbol.as_ptr(),
            func_ptr: func,
            signature: signature.as_ptr(),
            attachment: core::ptr::null_mut(),
        };
    // In a signature `i` is an i32 and `I` an i64. A pointer is passed as
    // the number it is and checked here (`guest_bytes`): WAMR's own check,
    // `*~`, would trap the guest, where C2 §2.3 has the call fail.
    let modules: [(&CStr, Vec<w::NativeSymbol>); 3] = [
        (
            c"edge:core@1",
            vec![
                native(c"abi", abi as *mut c_void, c"()i"),
                native(c"poll", poll as *mut c_void, c"(iii)i"),
                native(c"exit", guest_exit as *mut c_void, c"(i)"),
                native(c"close", close as *mut c_void, c"(i)i"),
            ],
        ),
        (
            c"edge:time@1",
            vec![
                native(c"monotonic_us", monotonic_us as *mut c_void, c"()I"),
                native(c"timer", timer as *mut c_void, c"(ii)i"),
                native(c"delay_us", delay_us as *mut c_void, c"(i)i"),
            ],
        ),
        (
            c"edge:log@1",
            vec![native(c"write", log_write as *mut c_void, c"(iii)i")],
        ),
    ];
    let count: usize = modules.iter().map(|(_, natives)| natives.len()).sum();
    if count != edge_proto::HOST_API.len() {
        log::error!("[wasm] the host API and the list of it disagree");
        return false;
    }
    modules.into_iter().all(|(module, natives)| {
        // WAMR keeps a pointer to the table for the runtime's whole life.
        let natives = natives.leak();
        // SAFETY: the module name and the table are 'static.
        unsafe {
            w::wasm_runtime_register_natives(
                module.as_ptr(),
                natives.as_mut_ptr(),
                natives.len() as u32,
            )
        }
    })
}

/// The context of the container whose thread calls.
///
/// # Safety
/// `env` is the execution environment of a running container.
// SAFETY: the caller's obligation is the one above.
unsafe fn context<'a>(env: w::wasm_exec_env_t) -> &'a Context {
    // SAFETY: the custom data of a running instance is its `Context`, set
    // before `_start` was called and alive until it has returned.
    unsafe { &*w::wasm_runtime_get_custom_data(w::wasm_runtime_get_module_inst(env)).cast() }
}

/// The `len` bytes at `ptr` in the memory of `inst`, if they lie in it
/// (C2 §2.3).
///
/// # Safety
/// `inst` is a live instance. The bytes are the guest's: they are valid
/// until its memory changes, which only its own thread does.
// SAFETY: the caller's obligation is the one above.
unsafe fn guest_bytes(inst: w::wasm_module_inst_t, ptr: u32, len: u64) -> Option<*mut u8> {
    // Checked here and not by `wasm_runtime_validate_app_addr`, which marks
    // the instance as trapped where the call is only to fail; and to take
    // the mark off again would also take off a termination that is under
    // way.
    // SAFETY: by the caller.
    let (size, _) = unsafe { crate::container::memory_of(inst) };
    if u64::from(ptr) + len > size {
        return None;
    }
    if len == 0 {
        // Nothing is read or written through it; WAMR has no address for
        // the end of the memory.
        return Some(core::ptr::NonNull::dangling().as_ptr());
    }
    // SAFETY: by the caller; the address lies in the memory.
    Some(unsafe { w::wasm_runtime_addr_app_to_native(inst, u64::from(ptr)) }.cast())
}

/// Held by a host call for as long as it runs: [`before_return`] when it
/// is dropped, after everything else the call holds.
struct Returning(w::wasm_exec_env_t);

impl Drop for Returning {
    fn drop(&mut self) {
        before_return(self.0);
    }
}

/// Before a host call returns to a container that was asked to stop and
/// has not polled since: calls its `edge_on_stop`, if it exports one, on
/// the container's own thread. What the container does then is its own:
/// it may call the host, also `exit`, or note the stop and return.
fn before_return(env: w::wasm_exec_env_t) {
    // SAFETY: env is that of the host call that returns.
    let context = unsafe { context(env) };
    let due = {
        let mut slot = lock(&context.shared.0);
        !slot.ending() && slot.record.as_mut().is_some_and(|r| r.on_stop_due(now()))
    };
    if !due {
        return;
    }
    // The slot's lock is not held: the call comes back into the host.
    // SAFETY: the function was checked at the start to take and return
    // nothing, so argv is neither read nor written; a call into the guest
    // from a host call it made is one WAMR allows.
    unsafe {
        let inst = w::wasm_runtime_get_module_inst(env);
        let on_stop = w::wasm_runtime_lookup_function(inst, ON_STOP.as_ptr());
        let mut argv = [0u32; 1];
        // A trap or an `exit` in it is left on the instance, which ends
        // with it when this host call returns.
        w::wasm_runtime_call_wasm(env, on_stop, 0, argv.as_mut_ptr());
    }
}

fn status(result: Result<u32, Errno>) -> i32 {
    match result {
        Ok(value) => value as i32,
        Err(errno) => errno.status(),
    }
}

extern "C" fn abi(env: w::wasm_exec_env_t) -> i32 {
    let _returning = Returning(env);
    ABI
}

/// `poll(events_ptr, max_events, timeout_ms)`: waits for an event or the
/// timeout, writes the events, returns how many (C2 §4.1).
extern "C" fn poll(env: w::wasm_exec_env_t, events: u32, max: u32, timeout_ms: i32) -> i32 {
    // For a stop this call had no room to report.
    let _returning = Returning(env);
    let max = max.min(MAX_EVENTS);
    // SAFETY: env is the caller's.
    let (context, inst) = unsafe { (context(env), w::wasm_runtime_get_module_inst(env)) };
    let bytes = u64::from(max) * EVENT_BYTES as u64;
    // SAFETY: inst is the caller's live instance.
    let Some(out) = (unsafe { guest_bytes(inst, events, bytes) }) else {
        return Errno::InvalidArgument.status();
    };
    let deadline = u64::try_from(timeout_ms).ok().map(|ms| now() + ms * 1000);
    let (slot, changed) = &*context.shared;
    let mut slot = lock(slot);
    let found = loop {
        let at = now();
        let Some(record) = slot.record.as_mut() else {
            break Vec::new();
        };
        let found = record.poll(at, max as usize);
        let until = [deadline, record.next_due()].into_iter().flatten().min();
        // Also when an event is pending that this call has no room for.
        if !found.is_empty()
            || record.pending()
            || slot.ending()
            || until.is_some_and(|until| until <= at)
        {
            break found;
        }
        // Only now does it wait and not compute: a call that returns at
        // once is no pause in its `run_slice`.
        if let Some(record) = slot.record.as_mut() {
            record.wait_begins();
        }
        // Woken by a stop, by the end of the instance, or by the time.
        slot = match until {
            Some(until) => {
                // A whole tick more than asked: the wait is in ticks, and
                // must not end before the time.
                let wait = Duration::from_micros(until - at) + Duration::from_millis(10);
                changed
                    .wait_timeout(slot, wait)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => changed.wait(slot).unwrap_or_else(PoisonError::into_inner),
        };
        if let Some(record) = slot.record.as_mut() {
            record.wait_ends(now());
        }
    };
    drop(slot);
    // SAFETY: `out` has room for `max` records, and at most `max` were
    // found; the guest's memory is changed by its thread only, this one.
    unsafe {
        for (n, event) in found.iter().enumerate() {
            let record = event.encode();
            core::ptr::copy_nonoverlapping(record.as_ptr(), out.add(n * EVENT_BYTES), EVENT_BYTES);
        }
    }
    found.len() as i32
}

/// `exit(code)`: ends the calling instance with that code. The exception
/// makes the interpreter leave `_start`; the code is what the exit says.
extern "C" fn guest_exit(env: w::wasm_exec_env_t, code: i32) {
    // SAFETY: env is the caller's; the text is 'static.
    unsafe {
        lock(&context(env).shared.0).exit = Some(exit::of_guest(code));
        w::wasm_runtime_set_exception(w::wasm_runtime_get_module_inst(env), c"exit".as_ptr());
    }
}

extern "C" fn close(env: w::wasm_exec_env_t, handle: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let mut slot = lock(&context.shared.0);
    let closed = slot
        .record
        .as_mut()
        .map_or(Err(Errno::NoSuchResource), |record| record.close(handle));
    status(closed.map(|()| 0))
}

extern "C" fn monotonic_us(env: w::wasm_exec_env_t) -> i64 {
    let _returning = Returning(env);
    now() as i64
}

extern "C" fn timer(env: w::wasm_exec_env_t, delay_ms: i32, period_ms: i32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let mut slot = lock(&context.shared.0);
    let made = slot
        .record
        .as_mut()
        .map_or(Err(Errno::NoSuchResource), |record| {
            record.timer(now(), delay_ms, period_ms)
        });
    status(made)
}

/// `delay_us(us)`: waits, at most 100 ms. Waiting, not computing.
extern "C" fn delay_us(env: w::wasm_exec_env_t, us: u32) -> i32 {
    let _returning = Returning(env);
    if us > MAX_DELAY_US {
        return Errno::InvalidArgument.status();
    }
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    if let Some(record) = lock(&context.shared.0).record.as_mut() {
        record.wait_begins();
    }
    // In a blocking region (C2 §8). A sleep is in ticks of 10 ms, and may
    // end early by one; a wait shorter than two ticks is spent in a loop,
    // which is exact.
    // SAFETY: env is the caller's, and the region is left before returning.
    if unsafe { w::wasm_runtime_begin_blocking_op(env) } {
        if us >= 20_000 {
            std::thread::sleep(Duration::from_micros(u64::from(us)));
        } else {
            // SAFETY: a busy wait of at most 20 ms.
            unsafe { sys::esp_rom_delay_us(us) };
        }
        // SAFETY: as above.
        unsafe { w::wasm_runtime_end_blocking_op(env) };
    }
    if let Some(record) = lock(&context.shared.0).record.as_mut() {
        record.wait_ends(now());
    }
    0
}

/// `write(level, ptr, len)`: logs a line under the container's name.
extern "C" fn log_write(env: w::wasm_exec_env_t, level: u32, msg: u32, len: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let (context, inst) = unsafe { (context(env), w::wasm_runtime_get_module_inst(env)) };
    // SAFETY: inst is the caller's live instance.
    let text = unsafe { guest_bytes(inst, msg, u64::from(len)) };
    let (true, Some(text)) = (level <= 4, text) else {
        return Errno::InvalidArgument.status();
    };
    // SAFETY: the bytes lie in the caller's memory, and are copied before
    // the call returns.
    let text = unsafe { core::slice::from_raw_parts(text, len as usize) };
    // Twenty lines a second; the rest are counted, and said once the
    // second is over.
    let second = (now() / 1_000_000) as i64;
    let (last, before) = context.logged.get();
    let lines = if second == last { before + 1 } else { 1 };
    context.logged.set((second, lines));
    if second != last && before > LOG_RATE {
        let dropped = before - LOG_RATE;
        logbuf::push(
            "event",
            &format!("dropped name={} lines={dropped}", context.name),
        );
    }
    if lines > LOG_RATE {
        return 0;
    }
    let text = String::from_utf8_lossy(text);
    // The name first: a reader of the logs tells the containers apart.
    logbuf::push("log", &format!("{} {text}", context.name));
    match level {
        4 => log::error!("[{} {}] {text}", context.name, context.run),
        3 => log::warn!("[{} {}] {text}", context.name, context.run),
        2 => log::info!("[{} {}] {text}", context.name, context.run),
        1 => log::debug!("[{} {}] {text}", context.name, context.run),
        _ => log::trace!("[{} {}] {text}", context.name, context.run),
    }
    0
}
