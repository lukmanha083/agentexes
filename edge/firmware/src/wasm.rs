//! Step 3b: WAMR inside the firmware. Loads one embedded module, instantiates it
//! twice, runs both instances side by side on their own threads, and logs what
//! every stage costs in heap. The host API is one function, `edge.log`.

use core::ffi::{c_char, c_void, CStr};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;

use esp_idf_svc::sys::{self, wamr as w};

/// Built by `cargo build --release` in guests/hello (see build.rs).
static HELLO_WASM: &[u8] = include_bytes!(env!("EDGE_HELLO_WASM"));

/// Wasm operand/frame stack per instance (interpreter), and per exec env.
const WASM_STACK: u32 = 8 * 1024;
/// Native stack for each container thread: the interpreter runs on it.
const THREAD_STACK: usize = 16 * 1024;
/// Instances of the one module that run side by side.
const CONTAINERS: u32 = 2;
/// Work per instance: FNV-1a over 1 KiB, this many times.
const ROUNDS: u32 = 200;

/// A WAMR instance as its container thread holds it.
struct Instance(w::wasm_module_inst_t);
// SAFETY: an instance is used by one thread at a time: the main thread, which
// created it, does not touch it again until the container thread that was
// given this copy of the pointer has been joined.
unsafe impl Send for Instance {}

/// Closed until every container thread has been tried, then opened for all.
type Gate = Arc<(Mutex<bool>, Condvar)>;

pub fn demo() {
    let base = free_heap();
    log::info!("[wasm] module {} B, free heap {base} B", HELLO_WASM.len());

    // Runtime with the system allocator, so its use shows in the ESP-IDF heap.
    // WAMR keeps a pointer to this table for the runtime's whole life.
    let natives: &'static mut [w::NativeSymbol; 1] = Box::leak(Box::new([w::NativeSymbol {
        symbol: c"log".as_ptr(),
        func_ptr: edge_log as *mut c_void,
        // `*~`: a pointer and a length; WAMR checks the range is inside linear memory.
        signature: c"(*~)".as_ptr(),
        attachment: core::ptr::null_mut(),
    }]));
    let mut args = w::RuntimeInitArgs {
        mem_alloc_type: w::mem_alloc_type_t_Alloc_With_System_Allocator,
        ..Default::default()
    };
    // SAFETY: args is valid for the call; natives is 'static.
    unsafe {
        if !w::wasm_runtime_full_init(&mut args) {
            log::error!("[wasm] runtime init failed");
            return;
        }
        w::wasm_runtime_set_log_level(w::log_level_t_WASM_LOG_LEVEL_WARNING);
        if !w::wasm_runtime_register_natives(c"edge".as_ptr(), natives.as_mut_ptr(), 1) {
            log::error!("[wasm] registering edge.log failed");
            return;
        }
    }
    let after_init = stage("runtime init", base);

    // WAMR reads the module from this buffer until the module is unloaded, so
    // it is a heap copy that lives to the end of this function.
    let mut bytes = HELLO_WASM.to_vec();
    let mut err = [0 as c_char; 128];
    // SAFETY: bytes is dropped only after wasm_runtime_unload; err is a valid buffer.
    let module = unsafe {
        w::wasm_runtime_load(
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            err.as_mut_ptr(),
            err.len() as u32,
        )
    };
    if module.is_null() {
        log::error!("[wasm] load failed: {}", cstr(err.as_ptr()));
        return;
    }
    let mut last = stage("module loaded", after_init);

    // Owned here, for the cleanup; a container thread gets a copy of the pointer.
    let mut instances: Vec<w::wasm_module_inst_t> = Vec::new();
    for id in 1..=CONTAINERS {
        // SAFETY: module is live; err is a valid buffer. Heap 0: the guest has no malloc.
        let inst = unsafe {
            w::wasm_runtime_instantiate(module, WASM_STACK, 0, err.as_mut_ptr(), err.len() as u32)
        };
        if inst.is_null() {
            log::error!("[wasm] instance {id} failed: {}", cstr(err.as_ptr()));
            break;
        }
        // SAFETY: inst is live. The id rides in the pointer, nothing is dereferenced.
        unsafe { w::wasm_runtime_set_custom_data(inst, id as usize as *mut c_void) };
        last = stage(&format!("instance {id}"), last);
        instances.push(inst);
    }

    if instances.len() == CONTAINERS as usize {
        run_side_by_side(&instances);
    }

    // Whatever was created is released, also after a failure above.
    for inst in instances {
        // SAFETY: every thread that used an instance has been joined.
        unsafe { w::wasm_runtime_deinstantiate(inst) };
    }
    // SAFETY: no instance of the module is left.
    unsafe { w::wasm_runtime_unload(module) };
    drop(bytes);
    // The runtime stays up: later steps keep loading containers into it.
    stage("all freed", base);
    // SAFETY: FFI query without arguments.
    let low = unsafe { sys::esp_get_minimum_free_heap_size() };
    log::info!("[wasm] lowest free heap so far {low} B");
}

/// Runs every instance at once, each on its own FreeRTOS thread, and returns
/// when all of them have ended.
fn run_side_by_side(instances: &[w::wasm_module_inst_t]) {
    // Opened once every thread has been tried: a thread that cannot be started
    // then never leaves the others waiting for it.
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    let workers: Vec<_> = instances
        .iter()
        .zip(1u32..)
        .filter_map(|(&inst, id)| {
            let (gate, inst) = (gate.clone(), Instance(inst));
            thread::Builder::new()
                .name(format!("wasm-{id}"))
                .stack_size(THREAD_STACK)
                .spawn(move || run(id, inst, &gate))
                .map_err(|e| log::error!("[wasm-{id}] thread not started: {e}"))
                .ok()
        })
        .collect();
    *gate.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    gate.1.notify_all();
    for worker in workers {
        if worker.join().is_err() {
            log::error!("[wasm] a container thread panicked");
        }
    }
}

/// One container's life on its own thread: call `run(id, ROUNDS)` and time it.
fn run(id: u32, inst: Instance, gate: &Gate) {
    // SAFETY: WAMR calls from a thread other than the one that called
    // full_init need a thread env; destroyed before the thread ends.
    unsafe {
        if !w::wasm_runtime_init_thread_env() {
            log::error!("[wasm-{id}] thread env init failed");
            return;
        }
        let env = w::wasm_runtime_create_exec_env(inst.0, WASM_STACK);
        let func = w::wasm_runtime_lookup_function(inst.0, c"run".as_ptr());
        if env.is_null() || func.is_null() {
            log::error!("[wasm-{id}] exec env or `run` export missing");
        } else {
            drop(
                gate.1
                    .wait_while(
                        gate.0.lock().unwrap_or_else(PoisonError::into_inner),
                        |open| !*open,
                    )
                    .unwrap_or_else(PoisonError::into_inner),
            );
            let t0 = sys::esp_timer_get_time();
            let mut argv = [id, ROUNDS];
            let ok = w::wasm_runtime_call_wasm(env, func, 2, argv.as_mut_ptr());
            let us = sys::esp_timer_get_time() - t0;
            if ok {
                log::info!(
                    "[wasm-{id}] run returned {:#010x} in {} ms ({} KB/s hashed)",
                    argv[0],
                    us / 1000,
                    ROUNDS as i64 * 1_000_000 / us.max(1),
                );
            } else {
                log::error!(
                    "[wasm-{id}] trap: {}",
                    cstr(w::wasm_runtime_get_exception(inst.0))
                );
            }
        }
        if !env.is_null() {
            w::wasm_runtime_destroy_exec_env(env);
        }
        w::wasm_runtime_destroy_thread_env();
    }
}

/// Host function `edge.log(ptr, len)`. WAMR has already checked that
/// `[msg, msg+len)` lies inside the caller's linear memory (signature `*~`).
extern "C" fn edge_log(env: w::wasm_exec_env_t, msg: *const u8, len: u32) {
    // SAFETY: env is the caller's live exec env; msg/len were validated by WAMR.
    let (id, text) = unsafe {
        let inst = w::wasm_runtime_get_module_inst(env);
        let id = w::wasm_runtime_get_custom_data(inst) as usize;
        (id, core::slice::from_raw_parts(msg, len as usize))
    };
    log::info!("[container {id}] {}", String::from_utf8_lossy(text));
}

fn free_heap() -> u32 {
    // SAFETY: FFI query without arguments.
    unsafe { sys::esp_get_free_heap_size() }
}

/// Logs the heap used since `prev` and returns the current free heap.
fn stage(name: &str, prev: u32) -> u32 {
    let now = free_heap();
    // SAFETY: FFI query.
    let largest = unsafe { sys::heap_caps_get_largest_free_block(sys::MALLOC_CAP_INTERNAL) };
    log::info!(
        "[wasm] {name:<14} cost {:>6} B | free heap {now} B | largest block {largest} B",
        prev as i64 - now as i64,
    );
    now
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::from("(none)");
    }
    // SAFETY: WAMR returns NUL-terminated strings that live as long as the instance.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
