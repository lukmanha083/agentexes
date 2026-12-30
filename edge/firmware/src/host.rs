//! What a container may call: the host API of contract C2, as far as the
//! firmware has it (`edge:core@1`, `edge:time@1`, `edge:log@1`,
//! `edge:random@1`, `edge:kv@1`, `edge:gpio@1`, `edge:ipc@1`, `edge:cloud@1`). Each returns a status:
//! zero or more for success, the negated error code otherwise. A call
//! outside what the container's manifest grants is refused and counted
//! (C2 §5.2).
//! `edge_proto::HOST_API` is the same list, as the development channel
//! checks a module's imports against it.

use core::ffi::{c_void, CStr};
use std::sync::PoisonError;
use std::time::Duration;

use edge_core::cbor::Value;
use edge_core::grants::Mode;
use edge_core::instance::{Closed, Event, EVENT_BYTES, MESSAGE, STOP};
use edge_core::ipc::{SYSTEM, TRACE};
use edge_core::{exit, Errno};
use esp_idf_svc::sys::{self, wamr as w};

use crate::container::Context;
use crate::pins::{self, Drive};
use crate::{ipc, kv, link, lock, logbuf, manager};

/// `(major << 16) | minor` of the runtime ABI.
const ABI: i32 = 1 << 16;
/// Most events one `poll` gives, whatever the guest asks for.
const MAX_EVENTS: u32 = 16;
/// Longest wait of `delay_us` (C2 §6.2).
const MAX_DELAY_US: u32 = 100_000;
/// Lines a container may log in one second (C2 §6.3); the rest are dropped.
const LOG_RATE: u32 = 20;
/// Most bytes of one `edge:random@1.fill` (C2 §6.4).
const MAX_RANDOM: u32 = 256;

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
    let modules: [(&CStr, Vec<w::NativeSymbol>); 8] = [
        (
            c"edge:core@1",
            vec![
                native(c"abi", abi as *mut c_void, c"()i"),
                native(c"poll", poll as *mut c_void, c"(iii)i"),
                native(c"exit", guest_exit as *mut c_void, c"(i)"),
                native(c"close", close as *mut c_void, c"(i)i"),
                native(c"self", self_ as *mut c_void, c"(i)i"),
                native(c"args", args as *mut c_void, c"(iii)i"),
                native(c"config", config as *mut c_void, c"(iii)i"),
                native(c"info", info as *mut c_void, c"(iii)i"),
            ],
        ),
        (
            c"edge:time@1",
            vec![
                native(c"monotonic_us", monotonic_us as *mut c_void, c"()I"),
                native(c"wall_ms", wall_ms as *mut c_void, c"(i)i"),
                native(c"timer", timer as *mut c_void, c"(ii)i"),
                native(c"delay_us", delay_us as *mut c_void, c"(i)i"),
            ],
        ),
        (
            c"edge:log@1",
            vec![native(c"write", log_write as *mut c_void, c"(iii)i")],
        ),
        (
            c"edge:random@1",
            vec![native(c"fill", random_fill as *mut c_void, c"(ii)i")],
        ),
        (
            c"edge:ipc@1",
            vec![
                native(c"send", ipc_send as *mut c_void, c"(iiii)i"),
                native(c"recv", ipc_recv as *mut c_void, c"(iii)i"),
                native(c"listen", ipc_listen as *mut c_void, c"(iiiiii)i"),
                native(c"unlisten", ipc_unlisten as *mut c_void, c"(i)i"),
                native(c"discover", ipc_discover as *mut c_void, c"(iiiiii)i"),
                native(c"watch", ipc_watch as *mut c_void, c"(i)i"),
            ],
        ),
        (
            c"edge:kv@1",
            vec![
                native(c"open", kv_open as *mut c_void, c"(i)i"),
                native(c"get", kv_get as *mut c_void, c"(iiiiii)i"),
                native(c"set", kv_set as *mut c_void, c"(iiiii)i"),
                native(c"delete", kv_delete as *mut c_void, c"(iii)i"),
                native(c"keys", kv_keys as *mut c_void, c"(iiii)i"),
            ],
        ),
        (
            c"edge:gpio@1",
            vec![
                native(c"open", gpio_open as *mut c_void, c"(iii)i"),
                native(c"set", gpio_set as *mut c_void, c"(ii)i"),
                native(c"get", gpio_get as *mut c_void, c"(i)i"),
                native(c"watch", gpio_watch as *mut c_void, c"(ii)i"),
            ],
        ),
        (
            c"edge:cloud@1",
            vec![native(
                c"publish",
                cloud_publish as *mut c_void,
                c"(iiiii)i",
            )],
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
        // A message has a place among the events, after a stop, so that
        // timers and pins that are always due cannot keep it unsaid.
        let stop = usize::from(record.stop_unsaid());
        let head = match max as usize > stop {
            true => ipc::with(|exchange| exchange.announce(context.run)),
            false => None,
        };
        let room = max as usize - usize::from(head.is_some());
        let mut found = record.poll(at, room);
        if let Some((len, from)) = head {
            let after_stop = usize::from(found.first().is_some_and(|event| event.kind == STOP));
            let event = Event {
                kind: MESSAGE,
                handle: 0,
                a: len as u32,
                b: from,
            };
            found.insert(after_stop, event);
        }
        let until = [deadline, record.next_due()].into_iter().flatten().min();
        // Also when an event is pending that this call has no room for.
        if !found.is_empty()
            || record.pending()
            || ipc::with(|exchange| exchange.unannounced(context.run))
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
    let closed = on_record(context, |record| record.close(handle));
    // Not under the slot's lock: the pins have one of their own.
    if let Ok(Closed::Pin(pin)) = closed {
        pins::release(pin);
    }
    status(closed.map(|_| 0))
}

/// What `f` makes of the record of the calling instance.
fn on_record<T>(
    context: &Context,
    f: impl FnOnce(&mut edge_core::instance::Instance) -> Result<T, Errno>,
) -> Result<T, Errno> {
    let mut slot = lock(&context.shared.0);
    slot.record.as_mut().map_or(Err(Errno::NoSuchResource), f)
}

/// A call outside the container's grants: refused, and counted. One too
/// many in a minute ends the container as `exit` would, with the code of
/// a violation (C2 §5.2).
fn denied(env: w::wasm_exec_env_t) -> i32 {
    // SAFETY: env is the caller's; the text is 'static.
    unsafe {
        let context = context(env);
        let mut slot = lock(&context.shared.0);
        let over = slot
            .record
            .as_mut()
            .is_some_and(|record| record.denied(now()));
        if over {
            slot.exit = Some(exit::VIOLATION);
            w::wasm_runtime_set_exception(w::wasm_runtime_get_module_inst(env), c"exit".as_ptr());
        }
    }
    Errno::PermissionDenied.status()
}

/// A copy of the `len` bytes at `ptr` in the caller's memory, at most
/// `most` of them (C2 §2.3).
fn taken(env: w::wasm_exec_env_t, ptr: u32, len: u32, most: usize) -> Result<Vec<u8>, Errno> {
    if len as usize > most {
        return Err(Errno::InvalidArgument);
    }
    // SAFETY: env is the caller's, and the bytes lie in its memory, which
    // only its own thread changes: this one.
    unsafe {
        let inst = w::wasm_runtime_get_module_inst(env);
        let bytes = guest_bytes(inst, ptr, u64::from(len)).ok_or(Errno::InvalidArgument)?;
        Ok(core::slice::from_raw_parts(bytes, len as usize).to_vec())
    }
}

/// Writes `data` to the `len` bytes at `ptr` in the caller's memory.
fn put(env: w::wasm_exec_env_t, ptr: u32, data: &[u8]) -> Result<(), Errno> {
    // SAFETY: env is the caller's; the bytes lie in its memory and are as
    // many as `data` has.
    unsafe {
        let inst = w::wasm_runtime_get_module_inst(env);
        let out = guest_bytes(inst, ptr, data.len() as u64).ok_or(Errno::InvalidArgument)?;
        core::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len());
    }
    Ok(())
}

/// Gives `data` to a buffer of the caller (C2 §2.2): its length, or
/// `BUFFER_TOO_SMALL` with the length it needs at `need`.
fn give(env: w::wasm_exec_env_t, data: &[u8], buf: u32, cap: u32, need: u32) -> i32 {
    let result = if data.len() > cap as usize {
        put(env, need, &(data.len() as u32).to_le_bytes()).and(Err(Errno::BufferTooSmall))
    } else {
        put(env, buf, data).map(|()| data.len() as u32)
    };
    status(result)
}

/// `self(out)`: 24 bytes, the pid, the gid and the container's id. An
/// instance is its container's only one, and its run number is both.
extern "C" fn self_(env: w::wasm_exec_env_t, out: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let mut record = [0u8; 24];
    record[..4].copy_from_slice(&context.run.to_le_bytes());
    record[4..8].copy_from_slice(&context.run.to_le_bytes());
    record[8..].copy_from_slice(&context.start.id);
    status(put(env, out, &record).map(|()| 0))
}

extern "C" fn args(env: w::wasm_exec_env_t, buf: u32, cap: u32, need: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    give(env, &unsafe { context(env) }.start.args, buf, cap, need)
}

extern "C" fn config(env: w::wasm_exec_env_t, buf: u32, cap: u32, need: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    give(env, &unsafe { context(env) }.start.config, buf, cap, need)
}

/// `info(buf, cap, need)`: a CBOR map about the device.
extern "C" fn info(env: w::wasm_exec_env_t, buf: u32, cap: u32, need: u32) -> i32 {
    let _returning = Returning(env);
    let mut mac = [0u8; 6];
    // SAFETY: the buffer is the 6 bytes the function writes.
    unsafe { sys::esp_efuse_mac_get_default(mac.as_mut_ptr()) };
    let about = Value::map([
        (
            "abi",
            Value::Array(vec![Value::Int(i64::from(ABI >> 16)), Value::Int(0)]),
        ),
        ("chip", Value::text("esp32")),
        ("device", Value::Bytes(mac.to_vec())),
        ("firmware", Value::text(env!("CARGO_PKG_VERSION"))),
        ("free", Value::Int(i64::from(crate::container::budget()))),
    ]);
    give(env, &about.encode(), buf, cap, need)
}

/// `wall_ms(out)`: the time of day, once the link has brought it.
extern "C" fn wall_ms(env: w::wasm_exec_env_t, out: u32) -> i32 {
    let _returning = Returning(env);
    let ms = link::wall_ms().ok_or(Errno::NotSupported);
    status(ms.and_then(|ms| put(env, out, &ms.to_le_bytes()).map(|()| 0)))
}

/// `publish(topic, topic_len, buf, len, flags)`: queues a message for the
/// cloud (C2 §6.11). None is kept in flash yet, so one that must arrive is
/// not supported.
extern "C" fn cloud_publish(
    env: w::wasm_exec_env_t,
    topic: u32,
    topic_len: u32,
    buf: u32,
    len: u32,
    flags: u32,
) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let topic = match taken(env, topic, topic_len, edge_link::TOPIC).map(String::from_utf8) {
        Ok(Ok(topic)) => topic,
        Ok(Err(_)) => return Errno::InvalidArgument.status(),
        Err(errno) => return errno.status(),
    };
    if !context.start.grants.publishes(&topic) {
        return denied(env);
    }
    match flags {
        0 => {}
        1 => return Errno::NotSupported.status(),
        _ => return Errno::InvalidArgument.status(),
    }
    let most = context.start.member.message_bytes;
    let payload = taken(env, buf, len, most);
    status(payload.and_then(|payload| link::publish(&topic, &payload).map(|()| 0)))
}

/// `fill(ptr, len)`: bytes of the hardware's random number generator.
extern "C" fn random_fill(env: w::wasm_exec_env_t, ptr: u32, len: u32) -> i32 {
    let _returning = Returning(env);
    if len > MAX_RANDOM {
        return Errno::InvalidArgument.status();
    }
    let mut bytes = [0u8; MAX_RANDOM as usize];
    let bytes = &mut bytes[..len as usize];
    // SAFETY: the buffer is as long as the call is told.
    unsafe { sys::esp_fill_random(bytes.as_mut_ptr().cast(), bytes.len()) };
    status(put(env, ptr, bytes).map(|()| 0))
}

/// `open(scope)`: a handle to the container's store, 0 in RTC memory and
/// 1 in flash. Each must be granted.
extern "C" fn kv_open(env: w::wasm_exec_env_t, scope: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let grants = &context.start.grants;
    match scope {
        1 if grants.kv_flash() => {}
        // The store that outlives a deep sleep comes with the sleep.
        0 if grants.kv_rtc() => return Errno::NotSupported.status(),
        0 | 1 => return denied(env),
        _ => return Errno::InvalidArgument.status(),
    }
    let store = match context.kv.get() {
        Some(store) => Ok(store),
        None => kv::Store::open(&context.start.id),
    };
    status(store.and_then(|store| {
        context.kv.set(Some(store));
        on_record(context, |record| record.open_kv())
    }))
}

/// The store `handle` names, and the key at (`ptr`, `len`): 1 to 31 bytes
/// of UTF-8.
fn kv_key(
    env: w::wasm_exec_env_t,
    handle: u32,
    ptr: u32,
    len: u32,
) -> Result<(kv::Store, Vec<u8>), Errno> {
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    on_record(context, |record| record.kv(handle))?;
    let store = context.kv.get().ok_or(Errno::NoSuchResource)?;
    let key = taken(env, ptr, len, kv::MAX_KEY)?;
    if key.is_empty() || core::str::from_utf8(&key).is_err() {
        return Err(Errno::InvalidArgument);
    }
    Ok((store, key))
}

extern "C" fn kv_get(
    env: w::wasm_exec_env_t,
    handle: u32,
    key: u32,
    key_len: u32,
    buf: u32,
    cap: u32,
    need: u32,
) -> i32 {
    let _returning = Returning(env);
    match kv_key(env, handle, key, key_len).and_then(|(store, key)| store.get(&key)) {
        Ok(value) => give(env, &value, buf, cap, need),
        Err(errno) => errno.status(),
    }
}

extern "C" fn kv_set(
    env: w::wasm_exec_env_t,
    handle: u32,
    key: u32,
    key_len: u32,
    value: u32,
    value_len: u32,
) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let quota = unsafe { context(env) }.start.grants.kv_bytes();
    let set = kv_key(env, handle, key, key_len).and_then(|(store, key)| {
        let value = taken(env, value, value_len, kv::MAX_VALUE)?;
        store.set(&key, &value, quota)
    });
    status(set.map(|()| 0))
}

extern "C" fn kv_delete(env: w::wasm_exec_env_t, handle: u32, key: u32, key_len: u32) -> i32 {
    let _returning = Returning(env);
    let deleted = kv_key(env, handle, key, key_len).and_then(|(store, key)| store.remove(&key));
    status(deleted.map(|()| 0))
}

/// `keys(h, buf, cap, need)`: the keys of the store, as a CBOR array.
extern "C" fn kv_keys(env: w::wasm_exec_env_t, handle: u32, buf: u32, cap: u32, need: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let keys = on_record(context, |record| record.kv(handle))
        .and_then(|()| context.kv.get().ok_or(Errno::NoSuchResource))
        .and_then(|store| store.keys());
    match keys {
        Ok(mut keys) => {
            keys.sort();
            let keys = keys
                .iter()
                .map(|key| Value::Text(String::from_utf8_lossy(key).into()));
            give(env, &Value::Array(keys.collect()).encode(), buf, cap, need)
        }
        Err(errno) => errno.status(),
    }
}

/// `open(pin, mode, pull)`: a handle to a pin, which is the caller's
/// alone until it closes it. `mode` 0 input, 1 output, 2 open drain.
extern "C" fn gpio_open(env: w::wasm_exec_env_t, pin: u32, mode: u32, pull: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let (drive, mode) = match mode {
        0 => (Drive::Input, Mode::Input),
        1 => (Drive::Output, Mode::Output),
        2 => (Drive::OpenDrain, Mode::OpenDrain),
        _ => return Errno::InvalidArgument.status(),
    };
    if !context.start.grants.pin(pin, mode) {
        return denied(env);
    }
    let opened = pins::open(pin, drive, pull, &context.shared).and_then(|pin| {
        let handle = on_record(context, |record| record.open_pin(pin));
        if handle.is_err() {
            pins::release(pin);
        }
        handle
    });
    status(opened)
}

extern "C" fn gpio_set(env: w::wasm_exec_env_t, handle: u32, level: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let set =
        on_record(context, |record| record.pin(handle)).and_then(|pin| pins::set(pin, level != 0));
    status(set.map(|()| 0))
}

extern "C" fn gpio_get(env: w::wasm_exec_env_t, handle: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    status(on_record(context, |record| record.pin(handle)).map(|pin| u32::from(pins::get(pin))))
}

/// `watch(h, edges)`: `PIN` events for the edges of the pin, 1 rising,
/// 2 falling, 3 both; 0 ends the watch. Needs the mode `watch` granted.
extern "C" fn gpio_watch(env: w::wasm_exec_env_t, handle: u32, edges: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let pin = match on_record(context, |record| record.pin(handle)) {
        Ok(pin) => pin,
        Err(errno) => return errno.status(),
    };
    if !context.start.grants.pin(u32::from(pin), Mode::Watch) {
        return denied(env);
    }
    let level = pins::get(pin);
    let watched = on_record(context, |record| record.watch(handle, edges, level))
        .and_then(|pin| pins::watch(pin, edges != 0));
    status(watched.map(|()| 0))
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
    line(context, level, &String::from_utf8_lossy(text));
    0
}

/// A line of the log under the container's name, from `edge:log@1` or as
/// a `TRACE` message: twenty a second for both together.
fn line(context: &Context, level: u32, text: &str) {
    // The rest are counted, and said once the second is over.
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
        return;
    }
    // The name first: a reader of the logs tells the containers apart.
    logbuf::push("log", &format!("{} {text}", context.name));
    match level {
        4 => log::error!("[{} {}] {text}", context.name, context.run),
        3 => log::warn!("[{} {}] {text}", context.name, context.run),
        2 => log::info!("[{} {}] {text}", context.name, context.run),
        1 => log::debug!("[{} {}] {text}", context.name, context.run),
        _ => log::trace!("[{} {}] {text}", context.name, context.run),
    }
}

/// Whether the `len` bytes at `ptr` lie in the caller's memory.
fn inside(env: w::wasm_exec_env_t, ptr: u32, len: u32) -> bool {
    // SAFETY: env is the caller's, and its instance is live.
    unsafe { guest_bytes(w::wasm_runtime_get_module_inst(env), ptr, u64::from(len)).is_some() }
}

/// The status of a call that the exchange decided: one outside the
/// caller's grants is counted like any other (C2 §5.2).
fn exchanged(env: w::wasm_exec_env_t, result: Result<u32, Errno>) -> i32 {
    match result {
        Err(Errno::PermissionDenied) => denied(env),
        result => status(result),
    }
}

/// Bytes the heap must have for a message beside its own: its place in
/// a mailbox, and the record of a call.
const MESSAGE_RECORD: u32 = 256;

/// `send(pid, type, ptr, len)`: a copy of the bytes into the mailbox of
/// `pid`, which is woken for it (C3 §3.2).
extern "C" fn ipc_send(env: w::wasm_exec_env_t, to: u32, kind: u32, ptr: u32, len: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    // A message is kept in the heap of the firmware, which keeps its
    // floor: there must be room for this copy, the one in the mailbox
    // and what the mailbox needs to hold it.
    if len as usize <= context.start.member.message_bytes
        && crate::container::budget() < len.saturating_mul(2).saturating_add(MESSAGE_RECORD)
    {
        return Errno::Busy.status();
    }
    let payload = match taken(env, ptr, len, context.start.member.message_bytes) {
        Ok(payload) => payload,
        Err(errno) => return errno.status(),
    };
    if (to, kind) == (SYSTEM, TRACE) {
        return trace(context, &payload);
    }
    let sent = ipc::with(|exchange| exchange.send(now(), context.run, to, kind, &payload));
    match (&sent, to) {
        (Err(_), _) => {}
        (Ok(()), SYSTEM) => manager::mail(),
        (Ok(()), _) => ipc::wake(to),
    }
    exchanged(env, sent.map(|()| 0))
}

/// A `TRACE` message, `[level, text]`: a line of the log (C3 §3.5).
fn trace(context: &Context, payload: &[u8]) -> i32 {
    let traced = match edge_core::cbor::decode(payload, false) {
        Ok((Value::Array(fields), _)) => match fields.as_slice() {
            [Value::Int(level @ 0..=4), Value::Text(text)] => Some((*level, text.clone())),
            _ => None,
        },
        _ => None,
    };
    let Some((level, text)) = traced else {
        return Errno::InvalidArgument.status();
    };
    line(context, level as u32, &text);
    0
}

/// `recv(buf, cap, info)`: takes the message at the head of the mailbox.
/// Its bytes go to `buf`, and to `info` 12 bytes: the pid and the gid of
/// its sender, and its type. Gives its length (C2 §6.5).
extern "C" fn ipc_recv(env: w::wasm_exec_env_t, buf: u32, cap: u32, info: u32) -> i32 {
    let _returning = Returning(env);
    // Before a message is taken: one that cannot be written is not lost.
    if !inside(env, buf, cap) || !inside(env, info, 12) {
        return Errno::InvalidArgument.status();
    }
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let message = match ipc::with(|exchange| exchange.recv(context.run, cap as usize)) {
        Ok(message) => message,
        Err(errno) => return errno.status(),
    };
    let mut stamp = [0u8; 12];
    stamp[..4].copy_from_slice(&message.from.to_le_bytes());
    stamp[4..8].copy_from_slice(&message.gid.to_le_bytes());
    stamp[8..].copy_from_slice(&message.kind.to_le_bytes());
    let written = put(env, buf, &message.payload).and_then(|()| put(env, info, &stamp));
    status(written.map(|()| message.payload.len() as u32))
}

/// The 16 bytes of a UUID at `ptr`.
fn uuid_at(env: w::wasm_exec_env_t, ptr: u32) -> Result<[u8; 16], Errno> {
    let bytes = taken(env, ptr, 16, 16)?;
    bytes.try_into().map_err(|_| Errno::InvalidArgument)
}

/// `listen(uuid, major, minor, priority, tags, tags_len)`: the caller
/// provides the service from now on. The tags are a CBOR array of texts,
/// or with a length of 0 those of the manifest. Gives the service id.
extern "C" fn ipc_listen(
    env: w::wasm_exec_env_t,
    uuid: u32,
    major: u32,
    minor: u32,
    priority: u32,
    tags: u32,
    tags_len: u32,
) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let listened = uuid_at(env, uuid).and_then(|uuid| {
        let tags = match tags_len {
            0 => None,
            _ => Some(texts(&taken(env, tags, tags_len, 256)?)?),
        };
        let (major, minor, priority) = (u64::from(major), u64::from(minor), u64::from(priority));
        ipc::with(|exchange| exchange.listen(context.run, uuid, major, minor, priority, tags))
    });
    exchanged(env, listened)
}

/// A CBOR array of texts.
fn texts(bytes: &[u8]) -> Result<Vec<String>, Errno> {
    let Ok((Value::Array(values), _)) = edge_core::cbor::decode(bytes, false) else {
        return Err(Errno::InvalidArgument);
    };
    let text = |value: Value| match value {
        Value::Text(text) => Ok(text),
        _ => Err(Errno::InvalidArgument),
    };
    values.into_iter().map(text).collect()
}

extern "C" fn ipc_unlisten(env: w::wasm_exec_env_t, service: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    status(ipc::with(|exchange| exchange.unlisten(context.run, service)).map(|()| 0))
}

/// `discover(uuid, major, min_minor, buf, cap, need)`: the providers of
/// the service the caller may use, as CBOR (C3 §6.2).
extern "C" fn ipc_discover(
    env: w::wasm_exec_env_t,
    uuid: u32,
    major: u32,
    min_minor: u32,
    buf: u32,
    cap: u32,
    need: u32,
) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    let listed = uuid_at(env, uuid).and_then(|uuid| {
        let (major, min_minor) = (u64::from(major), u64::from(min_minor));
        let listed = ipc::with(|exchange| exchange.discover(context.run, uuid, major, min_minor));
        listed.map(|listed| (uuid, listed))
    });
    match listed {
        Ok((uuid, listed)) => {
            // An empty array: a stopped provider may be started for it
            // (C3 §6.4), and a later call finds it.
            if listed == [0x80] {
                manager::wanted(uuid);
            }
            give(env, &listed, buf, cap, need)
        }
        Err(errno) => exchanged(env, Err(errno)),
    }
}

/// `watch(pid)`: the caller is sent `TERMINATED` when `pid` ends.
extern "C" fn ipc_watch(env: w::wasm_exec_env_t, pid: u32) -> i32 {
    let _returning = Returning(env);
    // SAFETY: env is the caller's.
    let context = unsafe { context(env) };
    status(ipc::with(|exchange| exchange.watch(context.run, pid)).map(|()| 0))
}
