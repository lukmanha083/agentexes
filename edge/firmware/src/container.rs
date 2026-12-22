//! The containers that run: each a module in a WAMR instance of its own, on
//! a thread of its own, under a name. A module run under a name replaces
//! the one that ran under it. The host API is one function, `edge.log`, a
//! stand-in for `edge:log@1.write` of contract C2.

use core::ffi::{c_char, c_void, CStr};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use esp_idf_svc::sys::{self, wamr as w};

use crate::{lock, logbuf};

/// Wasm operand/frame stack per instance (interpreter), and per exec env.
const WASM_STACK: u32 = 8 * 1024;
/// Native stack of the container's thread: the interpreter runs on it.
const THREAD_STACK: usize = 16 * 1024;
/// Priority of a container's thread: the lowest above the idle task, so
/// that a container which computes without a pause holds up no task of
/// the firmware (C4 §5.4), and only shares its core with other containers.
const PRIORITY: usize = 1;
/// The core containers run on: the last one, which on a chip with two is
/// the one the radio does not use.
const CORE: i32 = sys::SOC_CPU_CORES_NUM as i32 - 1;
/// What an instance of a small module takes besides its stacks (measured,
/// edge/README.md).
const INSTANCE: usize = 12 * 1024;
/// Free heap that no container is started into (C4 §6.3): the radio stack
/// and the development agent live on it.
const NATIVE_FLOOR: usize = 48 * 1024;

/// Exit codes of contract C4 §4.
const EXIT_OK: u8 = 0;
const EXIT_KILLED: u8 = 240;
const EXIT_TRAP: u8 = 243;

/// What a container is doing.
#[derive(Clone, Copy)]
pub enum Status {
    /// It has not run since boot.
    Idle,
    Running {
        run: u32,
    },
    Exited {
        run: u32,
        code: u8,
    },
}

/// A WAMR instance as another thread may hold it.
struct Instance(w::wasm_module_inst_t);
// SAFETY: the pointer is only ever passed to `wasm_runtime_terminate`, which
// WAMR allows from any thread, and only while the slot's lock is held; the
// container thread takes the pointer out of the slot, under that lock,
// before it frees the instance.
unsafe impl Send for Instance {}

/// Shared between the container's thread and the runner.
struct Slot {
    /// The running instance, from just before `_start` until it returns.
    inst: Option<Instance>,
    /// Set by `stop`: the container is to end, or not to start.
    stopping: bool,
    status: Status,
    /// What the thread of the newest run has said: that `_start` is about
    /// to be called, or why it will not be. `None` until it has.
    started: Option<Result<(), String>>,
    /// Whether a container thread exists. Cleared by the thread as the last
    /// thing it does, after it has freed its instance and module.
    alive: bool,
}

/// The slot, and what is signalled at every change to `started` or `alive`.
type Shared = Arc<(Mutex<Slot>, Condvar)>;

/// What a container's log lines and events carry. The instance's custom
/// data points to it while `_start` runs.
struct Tag {
    run: u32,
    name: String,
}

pub struct Runner {
    /// Every container that has run since boot, by name.
    containers: Vec<(String, Shared)>,
    /// Runs since boot, of all containers: a run's number is its own.
    runs: u32,
}

impl Runner {
    /// Starts the WAMR runtime. Once per boot: the runtime is never torn down.
    pub fn start() -> Option<Runner> {
        // WAMR keeps a pointer to this table for the runtime's whole life.
        let natives: &'static mut [w::NativeSymbol; 1] = Box::leak(Box::new([w::NativeSymbol {
            symbol: c"log".as_ptr(),
            func_ptr: edge_log as *mut c_void,
            // `*~`: a pointer and a length; WAMR checks the range is inside linear memory.
            signature: c"(*~)".as_ptr(),
            attachment: core::ptr::null_mut(),
        }]));
        // The system allocator, so that what WAMR uses shows in the ESP-IDF heap.
        let mut args = w::RuntimeInitArgs {
            mem_alloc_type: w::mem_alloc_type_t_Alloc_With_System_Allocator,
            ..Default::default()
        };
        // SAFETY: args is valid for the call; natives is 'static.
        unsafe {
            if !w::wasm_runtime_full_init(&mut args) {
                log::error!("[wasm] runtime init failed");
                return None;
            }
            w::wasm_runtime_set_log_level(w::log_level_t_WASM_LOG_LEVEL_WARNING);
            if !w::wasm_runtime_register_natives(c"edge".as_ptr(), natives.as_mut_ptr(), 1) {
                log::error!("[wasm] registering edge.log failed");
                return None;
            }
        }
        Some(Runner {
            containers: Vec::new(),
            runs: 0,
        })
    }

    /// The containers that have run since boot, and what each is doing.
    pub fn list(&self) -> Vec<(&str, Status)> {
        self.containers
            .iter()
            .map(|(name, shared)| (name.as_str(), lock(&shared.0).status))
            .collect()
    }

    fn shared(&self, name: &str) -> Option<&Shared> {
        self.containers
            .iter()
            .find_map(|(known, shared)| (known == name).then_some(shared))
    }

    /// Whether the container `name` runs now.
    pub fn runs(&self, name: &str) -> bool {
        self.shared(name)
            .is_some_and(|shared| matches!(lock(&shared.0).status, Status::Running { .. }))
    }

    /// Stops the container that runs as `name`, if one does, then runs
    /// `module` in its place. Returns the number of the run once `_start`
    /// is about to be called, or why the module cannot run.
    pub fn run(&mut self, name: &str, module: Vec<u8>) -> Result<u32, String> {
        // Before the running container is stopped for it: a module that
        // would run code while it is instantiated, where `stop` cannot
        // reach it, is not taken.
        if let Some(why) = edge_proto::module_refusal(&module) {
            return Err(format!("the module is not taken: {why}"));
        }
        // The module is in memory already; what it takes to run is not.
        let need = THREAD_STACK + 2 * WASM_STACK as usize + INSTANCE;
        let short = |free: u32| (free as usize) < need + NATIVE_FLOOR;
        // Also before the running container is stopped: one that would be
        // refused for memory must not cost the one it replaces. That one
        // gives back what it holds when it stops.
        let held = if self.runs(name) { need as u32 } else { 0 };
        let free = free_heap();
        if short(free + held) {
            return Err(format!(
                "no memory for another container: {free} bytes are free, it needs {need} and {NATIVE_FLOOR} stay free"
            ));
        }
        self.stop(name);
        let free = free_heap();
        if short(free) {
            return Err(format!(
                "no memory for another container: {free} bytes are free, it needs {need} and {NATIVE_FLOOR} stay free"
            ));
        }
        let shared = match self.shared(name) {
            Some(shared) => shared.clone(),
            None => {
                let shared: Shared = Arc::new((
                    Mutex::new(Slot {
                        inst: None,
                        stopping: false,
                        status: Status::Idle,
                        started: None,
                        alive: false,
                    }),
                    Condvar::new(),
                ));
                self.containers.push((name.to_string(), shared.clone()));
                shared
            }
        };
        self.runs += 1;
        let tag = Tag {
            run: self.runs,
            name: name.to_string(),
        };
        let run = tag.run;
        {
            let mut slot = lock(&shared.0);
            slot.stopping = false;
            slot.started = None;
            slot.alive = true;
        }
        let theirs = shared.clone();
        if let Err(code) = spawn_detached(THREAD_STACK, move || container(tag, module, &theirs)) {
            let mut slot = lock(&shared.0);
            slot.alive = false;
            // A name under which nothing ever ran is not kept.
            if matches!(slot.status, Status::Idle) {
                self.containers.retain(|(known, _)| known != name);
            }
            return Err(format!("no thread for the container (error {code})"));
        }
        let (slot, changed) = &*shared;
        let outcome = changed
            .wait_while(lock(slot), |slot| slot.started.is_none())
            .unwrap_or_else(PoisonError::into_inner)
            .started
            .take()
            .unwrap_or(Ok(()));
        if outcome.is_err() {
            // The thread has nothing left to do but free what it made. A
            // name under which nothing ever ran is not kept.
            self.stop(name);
            if matches!(lock(&shared.0).status, Status::Idle) {
                self.containers.retain(|(known, _)| known != name);
            }
        }
        outcome.map(|()| run)
    }

    /// Ends the container that runs as `name`, also one in a loop, and
    /// returns once it has freed its instance and module. Nothing to do
    /// when none runs.
    pub fn stop(&mut self, name: &str) {
        let Some((slot, changed)) = self.shared(name).map(|shared| &**shared) else {
            return;
        };
        let mut slot = lock(slot);
        slot.stopping = true;
        if let Some(inst) = &slot.inst {
            // SAFETY: an instance in the slot is live: its thread takes it
            // out, under this lock, before freeing it.
            unsafe { w::wasm_runtime_terminate(inst.0) };
        }
        drop(
            changed
                .wait_while(slot, |slot| slot.alive)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    /// Stops the container `name` and forgets that it ever ran.
    pub fn forget(&mut self, name: &str) {
        self.stop(name);
        self.containers.retain(|(known, _)| known != name);
    }
}

/// Runs `f` on a thread of its own with `stack` bytes of stack, which is
/// freed when `f` returns, at the priority and on the core of containers.
/// Not `std::thread`: with the esp toolchain 1.100 every thread std starts
/// leaves 176 bytes behind for good (measured, also for an empty thread
/// that is joined), and a device starts a thread for every run of every
/// container. A thread made by `pthread_create` leaves nothing.
fn spawn_detached<F: FnOnce() + Send + 'static>(stack: usize, f: F) -> Result<(), i32> {
    extern "C" fn enter<F: FnOnce()>(f: *mut c_void) -> *mut c_void {
        // SAFETY: `f` is the box leaked below, given to this thread alone.
        let f = unsafe { Box::from_raw(f.cast::<F>()) };
        f();
        core::ptr::null_mut()
    }
    let f = Box::into_raw(Box::new(f));
    // SAFETY: the configurations, attr and thread are valid for the calls
    // that fill and read them; the thread name is 'static. The new thread
    // owns `f`; it is taken back, and freed here, only when no thread was
    // made.
    unsafe {
        // ESP-IDF takes the priority and the core of the next thread from
        // a configuration of the calling task, which is put back after.
        let ours = sys::esp_pthread_cfg_t {
            stack_size: stack,
            prio: PRIORITY,
            pin_to_core: CORE,
            thread_name: c"container".as_ptr(),
            ..sys::esp_pthread_get_default_config()
        };
        let mut before = sys::esp_pthread_get_default_config();
        sys::esp_pthread_get_cfg(&mut before);
        sys::esp_pthread_set_cfg(&ours);
        let mut attr: sys::pthread_attr_t = core::mem::zeroed();
        let mut thread: sys::pthread_t = core::mem::zeroed();
        sys::pthread_attr_init(&mut attr);
        sys::pthread_attr_setstacksize(&mut attr, stack);
        sys::pthread_attr_setdetachstate(&mut attr, sys::PTHREAD_CREATE_DETACHED as i32);
        let code = sys::pthread_create(&mut thread, &attr, Some(enter::<F>), f.cast());
        sys::pthread_attr_destroy(&mut attr);
        sys::esp_pthread_set_cfg(&before);
        if code != 0 {
            drop(Box::from_raw(f));
            return Err(code);
        }
    }
    Ok(())
}

/// One container's life, on its own thread: load, instantiate, `_start`,
/// free. Says in the slot whether `_start` is about to be called, and at
/// its end that the thread is gone.
fn container(tag: Tag, mut module: Vec<u8>, shared: &(Mutex<Slot>, Condvar)) {
    let (slot, changed) = shared;
    let (run, name) = (tag.run, tag.name.as_str());
    let say = |started: Result<(), String>| {
        lock(slot).started = Some(started);
        changed.notify_all();
    };
    let mut err = [0 as c_char; 128];
    let (mut inst, mut env, mut start) = (
        core::ptr::null_mut(),
        core::ptr::null_mut(),
        core::ptr::null_mut(),
    );
    // SAFETY: WAMR is told about this thread first, as it must be of every
    // thread that calls it and is not the one that started the runtime.
    if !unsafe { w::wasm_runtime_init_thread_env() } {
        say(Err("no WAMR environment for the thread".into()));
        lock(slot).alive = false;
        changed.notify_all();
        return;
    }
    // SAFETY: `module` is read by WAMR until `wasm_runtime_unload`, and
    // lives to the end of this function; `err` is a valid buffer. Every
    // pointer is checked before it is used.
    let loaded = unsafe {
        let loaded = w::wasm_runtime_load(
            module.as_mut_ptr(),
            module.len() as u32,
            err.as_mut_ptr(),
            err.len() as u32,
        );
        if !loaded.is_null() {
            // Heap 0: the host allocates nothing inside the guest.
            inst = w::wasm_runtime_instantiate(
                loaded,
                WASM_STACK,
                0,
                err.as_mut_ptr(),
                err.len() as u32,
            );
        }
        if !inst.is_null() {
            env = w::wasm_runtime_create_exec_env(inst, WASM_STACK);
            start = w::wasm_runtime_lookup_function(inst, c"_start".as_ptr());
        }
        loaded
    };

    let problem = if loaded.is_null() {
        Some(format!("the module does not load: {}", cstr(err.as_ptr())))
    } else if inst.is_null() {
        Some(format!("no instance: {}", cstr(err.as_ptr())))
    } else if env.is_null() {
        Some("no memory for the execution environment".to_string())
    } else if start.is_null() {
        Some("the module does not export `_start`".to_string())
    // SAFETY: start is a function of the live instance.
    } else if unsafe {
        w::wasm_func_get_param_count(start, inst) != 0
            || w::wasm_func_get_result_count(start, inst) != 0
    } {
        // Also for the host's sake: WAMR writes a function's results into
        // the argument buffer of the call, which has no room for any.
        Some("`_start` takes or returns a value; it must do neither".to_string())
    } else {
        None
    };

    if let Some(problem) = problem {
        say(Err(problem));
    } else {
        // SAFETY: inst is live. `tag` outlives it: the instance is freed
        // before this function returns.
        unsafe {
            w::wasm_runtime_set_custom_data(inst, core::ptr::from_ref(&tag).cast_mut().cast());
        }
        let go = {
            let mut slot = lock(slot);
            slot.inst = Some(Instance(inst));
            slot.status = Status::Running { run };
            slot.started = Some(Ok(()));
            !slot.stopping
        };
        changed.notify_all();
        logbuf::push(
            "event",
            &format!("started run={run} name={name} size={}", module.len()),
        );
        log::info!(
            "[{name} {run}] started, {} B, free heap {} B",
            module.len(),
            free_heap()
        );

        // SAFETY: FFI query without arguments.
        let t0 = unsafe { sys::esp_timer_get_time() };
        let mut argv = [0u32; 1];
        // SAFETY: env and start belong to the live instance; `_start` was
        // checked to take and return nothing, so argv is neither read nor
        // written.
        let ok = go && unsafe { w::wasm_runtime_call_wasm(env, start, 0, argv.as_mut_ptr()) };
        // SAFETY: FFI query without arguments.
        let ms = (unsafe { sys::esp_timer_get_time() } - t0) / 1000;

        // Out of the slot before it is freed: from here `stop` cannot reach it.
        let stopped = {
            let mut slot = lock(slot);
            slot.inst = None;
            slot.stopping
        };
        // SAFETY: inst is live; the string is copied before it is freed.
        let exception = unsafe { w::wasm_runtime_get_exception(inst) };
        let (code, why) = if stopped {
            (EXIT_KILLED, " stopped".to_string())
        } else if ok {
            (EXIT_OK, String::new())
        } else {
            (EXIT_TRAP, format!(" {}", cstr(exception)))
        };
        lock(slot).status = Status::Exited { run, code };
        logbuf::push(
            "event",
            &format!("exited run={run} name={name} code={code} ms={ms}{why}"),
        );
        log::info!("[{name} {run}] exited {code} after {ms} ms{why}");
    }

    // SAFETY: each was made above and is freed once, in the reverse order;
    // nothing else holds them: the slot was emptied under its lock.
    unsafe {
        if !env.is_null() {
            w::wasm_runtime_destroy_exec_env(env);
        }
        if !inst.is_null() {
            w::wasm_runtime_deinstantiate(inst);
        }
        if !loaded.is_null() {
            w::wasm_runtime_unload(loaded);
        }
        w::wasm_runtime_destroy_thread_env();
    }
    drop(module);
    log::info!("[{name} {run}] freed, free heap {} B", free_heap());
    lock(slot).alive = false;
    changed.notify_all();
}

/// Host function `edge.log(ptr, len)`. WAMR has already checked that
/// `[msg, msg+len)` lies inside the caller's linear memory (signature `*~`).
extern "C" fn edge_log(env: w::wasm_exec_env_t, msg: *const u8, len: u32) {
    // SAFETY: env is the caller's live exec env; msg/len were validated by
    // WAMR. The custom data is the `Tag` of the container whose thread this
    // is, set before `_start` was called and alive until it has returned.
    let (tag, text) = unsafe {
        let inst = w::wasm_runtime_get_module_inst(env);
        let tag = &*w::wasm_runtime_get_custom_data(inst).cast::<Tag>();
        (tag, core::slice::from_raw_parts(msg, len as usize))
    };
    let text = String::from_utf8_lossy(text);
    // The name first: a reader of the logs tells the containers apart.
    logbuf::push("log", &format!("{} {text}", tag.name));
    log::info!("[{} {}] {text}", tag.name, tag.run);
}

fn free_heap() -> u32 {
    // SAFETY: FFI query without arguments.
    unsafe { sys::esp_get_free_heap_size() }
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::from("(none)");
    }
    // SAFETY: WAMR returns NUL-terminated strings that live as long as the instance.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
