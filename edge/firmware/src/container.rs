//! The containers that run: each a module in a WAMR instance of its own, on
//! a thread of its own, under a name. A module run under a name replaces
//! the one that ran under it. What a container may call is in host.rs; what
//! the host keeps of it while it runs is `edge_core::instance::Instance`.

use core::ffi::{c_char, c_void, CStr};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use edge_core::cbor::Value;
use edge_core::exit;
use edge_core::grants::Grants;
use edge_core::instance::{Closed, Instance as Record, Limits, StopReason, DENIED_A_MINUTE};
use edge_core::ipc::Member;
use edge_core::manifest::Manifest;
use esp_idf_svc::sys::{self, wamr as w};

use crate::{host, ipc, link, lock, logbuf, pins};

/// Native stack of the container's thread: the interpreter runs on it.
const THREAD_STACK: usize = 16 * 1024;
/// Priority of a container's thread: the lowest above the idle task, so
/// that a container which computes without a pause holds up no task of
/// the firmware (C4 §5.4), and only shares its core with other containers.
const PRIORITY: usize = 1;
/// The core containers run on: the last one, which on a chip with two is
/// the one the radio does not use.
pub const CORE: i32 = sys::SOC_CPU_CORES_NUM as i32 - 1;
/// What an instance takes besides its stacks and its linear memory
/// (measured, edge/README.md).
const INSTANCE: usize = 4 * 1024;
/// Free heap that no container is started into, and no message is kept in
/// (C4 §6.3): the radio stack and the development agent live on it, and a
/// sync of the link takes some of it for a second or two.
const NATIVE_FLOOR: usize = link::SYNC_HEAP as usize + 8 * 1024;
/// How long a container that is asked to stop has to end (C4 §5.2).
pub const GRACE: Duration = Duration::from_millis(2000);
/// How often the containers' compute time is looked at.
const WATCH: Duration = Duration::from_millis(100);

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

/// Shared between the container's thread, the runner and the watcher.
pub struct Slot {
    /// The running instance, from just before `_start` until it returns.
    inst: Option<Instance>,
    /// What the host keeps of the running instance, for as long.
    pub record: Option<Record>,
    /// Set to kill the container, or to keep it from starting: by a stop
    /// it did not follow in time, or could not hear.
    pub killed: bool,
    /// Set by the watcher: killed for computing past its `run_slice`.
    over_slice: bool,
    /// The code the container gave to `exit`.
    pub exit: Option<u8>,
    status: Status,
    /// What the thread of the newest run has said: that `_start` is about
    /// to be called, or why it will not be. `None` until it has.
    started: Option<Result<(), String>>,
    /// Whether a container thread exists. Cleared by the thread as the last
    /// thing it does, after it has freed its instance and module.
    alive: bool,
    /// Bytes the newest run was admitted with, which its end gives back.
    holds: usize,
}

impl Slot {
    /// Whether the instance is being ended from outside: a host call that
    /// waits returns at once.
    pub fn ending(&self) -> bool {
        self.killed || self.over_slice
    }

    /// Ends the running instance, also one in a loop.
    fn terminate(&self) {
        if let Some(inst) = &self.inst {
            // SAFETY: an instance in the slot is live: its thread takes it
            // out, under the slot's lock, before freeing it.
            unsafe { w::wasm_runtime_terminate(inst.0) };
        }
    }
}

/// The slot, and what is signalled at every change that someone waits for:
/// to `started` or `alive`, and when the instance gets an event or is ended.
pub type Shared = Arc<(Mutex<Slot>, Condvar)>;

/// What a container runs with, of its manifest.
pub struct Start {
    /// The container's identity.
    pub id: [u8; 16],
    /// What it may use (C1 §8), and what it may call (C1 §7).
    pub limits: Limits,
    pub grants: Grants,
    /// What it is to the other containers (C3).
    pub member: Member,
    /// Its arguments and its configuration, as `edge:core@1` gives them:
    /// a CBOR array and a CBOR map.
    pub args: Vec<u8>,
    pub config: Vec<u8>,
}

impl Start {
    pub fn of(manifest: &Manifest) -> Start {
        let args = manifest.args.iter().map(|arg| Value::Text(arg.clone()));
        Start {
            id: manifest.id,
            limits: manifest.limits.instance(),
            grants: Grants::of(manifest),
            member: Member::of(manifest),
            args: Value::Array(args.collect()).encode(),
            config: manifest.config.encode(),
        }
    }
}

/// What a container's host calls find through the instance's custom data,
/// which points to it while `_start` runs.
pub struct Context {
    pub run: u32,
    pub name: String,
    pub start: Start,
    pub shared: Shared,
    /// Its key-value store, once it has opened it.
    pub kv: core::cell::Cell<Option<crate::kv::Store>>,
    /// The second in which the container last logged, and how many lines
    /// it has logged in it. Only the container's thread logs.
    pub logged: core::cell::Cell<(i64, u32)>,
}

pub struct Runner {
    /// Every container that has run since boot, by name.
    containers: Vec<(String, Shared)>,
    /// The same slots, for the watcher.
    watched: Arc<Mutex<Vec<Shared>>>,
    /// Runs since boot, of all containers: a run's number is its own.
    runs: u32,
}

impl Runner {
    /// Starts the WAMR runtime and the watcher. Once per boot: the runtime
    /// is never torn down.
    pub fn start() -> Option<Runner> {
        // The system allocator, so that what WAMR uses shows in the ESP-IDF heap.
        let mut args = w::RuntimeInitArgs {
            mem_alloc_type: w::mem_alloc_type_t_Alloc_With_System_Allocator,
            ..Default::default()
        };
        // SAFETY: args is valid for the call.
        unsafe {
            if !w::wasm_runtime_full_init(&mut args) {
                log::error!("[wasm] runtime init failed");
                return None;
            }
            w::wasm_runtime_set_log_level(w::log_level_t_WASM_LOG_LEVEL_WARNING);
        }
        if !host::register() {
            log::error!("[wasm] registering the host API failed");
            return None;
        }
        if !pins::start() {
            log::error!("[wasm] no pin interrupts");
            return None;
        }
        let watched: Arc<Mutex<Vec<Shared>>> = Arc::default();
        let theirs = watched.clone();
        // Above the containers' priority, or one in a loop would keep it
        // from running. Started once, so what std leaves behind of a thread
        // does not add up.
        let watcher = std::thread::Builder::new()
            .name("watcher".into())
            .stack_size(3 * 1024)
            .spawn(move || {
                let mut looked = host::now();
                loop {
                    // Until it is time to look again, the edges of the
                    // watched pins.
                    let since = Duration::from_micros(host::now() - looked);
                    if let Some((pin, level)) = pins::next(WATCH.saturating_sub(since)) {
                        pins::deliver(pin, level);
                    }
                    // Also when the edges never pause.
                    if host::now() - looked >= WATCH.as_micros() as u64 {
                        looked = host::now();
                        watch(&lock(&theirs));
                    }
                }
            });
        if let Err(e) = watcher {
            log::error!("[wasm] no watcher: {e}");
            return None;
        }
        Some(Runner {
            containers: Vec::new(),
            watched,
            // A run's number is its pid, and 1 is the system manager's
            // (C3 §3.1).
            runs: 1,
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

    fn drop_name(&mut self, name: &str) {
        if let Some(at) = self.containers.iter().position(|(known, _)| known == name) {
            let (_, shared) = self.containers.remove(at);
            lock(&self.watched).retain(|other| !Arc::ptr_eq(other, &shared));
        }
    }

    /// Stops the container that runs as `name`, if one does, then runs
    /// `module` in its place. Returns the number of the run once `_start`
    /// is about to be called, or why the module cannot run.
    pub fn run(
        &mut self,
        name: &str,
        module: Vec<u8>,
        start: Start,
        why: StopReason,
    ) -> Result<u32, String> {
        let limits = start.limits;
        // Before the running container is stopped for it: a module that
        // imports what the host does not have, or that would run code
        // while it is instantiated, where `stop` cannot reach it, is not
        // taken.
        if let Some(why) = edge_proto::module_refusal(&module) {
            return Err(format!("the module is not taken: {why}"));
        }
        // The module is in memory already; what it takes to run is not.
        // Its thread, its stack and its instance. Its linear memory is not
        // known before it is instantiated, and is counted then.
        let need = THREAD_STACK + limits.stack as usize + INSTANCE;
        let short = |free: u32| (free as usize) < need + NATIVE_FLOOR;
        // Also before the running container is stopped: one that would be
        // refused for memory must not cost the one it replaces. That one
        // gives back what it holds when it stops.
        let held = match self.shared(name) {
            Some(shared) if self.runs(name) => lock(&shared.0).holds as u32,
            _ => 0,
        };
        let free = free_heap();
        if short(free + held) {
            return Err(format!(
                "no memory for another container: {free} bytes are free, it needs {need} and {NATIVE_FLOOR} stay free"
            ));
        }
        self.stop(name, why);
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
                        record: None,
                        killed: false,
                        over_slice: false,
                        exit: None,
                        status: Status::Idle,
                        started: None,
                        alive: false,
                        holds: 0,
                    }),
                    Condvar::new(),
                ));
                self.containers.push((name.to_string(), shared.clone()));
                lock(&self.watched).push(shared.clone());
                shared
            }
        };
        self.runs += 1;
        let run = self.runs;
        let context = Context {
            run,
            name: name.to_string(),
            start,
            shared: shared.clone(),
            kv: core::cell::Cell::new(None),
            logged: core::cell::Cell::new((0, 0)),
        };
        {
            let mut slot = lock(&shared.0);
            slot.killed = false;
            slot.over_slice = false;
            slot.exit = None;
            slot.started = None;
            slot.alive = true;
            slot.holds = need;
        }
        if let Err(code) = spawn_detached(THREAD_STACK, CORE, move || container(context, module)) {
            let never_ran = {
                let mut slot = lock(&shared.0);
                slot.alive = false;
                matches!(slot.status, Status::Idle)
            };
            // A name under which nothing ever ran is not kept.
            if never_ran {
                self.drop_name(name);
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
            // The thread has nothing left to do but free what it made.
            self.stop(name, why);
        }
        outcome.map(|()| run)
    }

    /// Ends the container that runs as `name` and returns once it has
    /// freed its instance and module. One that has an event loop or
    /// exports `edge_on_stop` is told and has [`GRACE`] to end by itself;
    /// one that has neither, or does not end in time, is killed, also in a
    /// loop. Nothing to do when none runs.
    pub fn stop(&mut self, name: &str, why: StopReason) {
        let Some((slot, changed)) = self.shared(name).map(|shared| &**shared) else {
            return;
        };
        let mut slot = lock(slot);
        let grace = GRACE.as_millis() as u32;
        if slot
            .record
            .as_mut()
            .is_some_and(|record| record.ask_stop(host::now(), grace, why))
        {
            changed.notify_all();
            slot = changed
                .wait_timeout_while(slot, GRACE, |slot| slot.alive)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if slot.alive {
            slot.killed = true;
            slot.terminate();
            changed.notify_all();
        }
        drop(
            changed
                .wait_while(slot, |slot| slot.alive)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    /// Stops the container `name` and forgets that it ever ran.
    pub fn forget(&mut self, name: &str, why: StopReason) {
        self.stop(name, why);
        self.drop_name(name);
    }
}

/// Bytes a container could still be started into (C4 §6.3).
pub fn budget() -> u32 {
    free_heap().saturating_sub(NATIVE_FLOOR as u32)
}

/// Ends every container that has computed for longer than its `run_slice`
/// without a call that waits (C4 §5.4).
fn watch(containers: &[Shared]) {
    let now = host::now();
    for (slot, changed) in containers.iter().map(|shared| &**shared) {
        let mut slot = lock(slot);
        let over = slot.record.as_ref().is_some_and(|r| r.over_slice(now));
        if over && !slot.ending() {
            slot.over_slice = true;
            slot.terminate();
            changed.notify_all();
        }
    }
}

/// Runs `f` on a thread of its own with `stack` bytes of stack, which is
/// freed when `f` returns, on `core`, at the priority of containers.
/// Not `std::thread`: with the esp toolchain 1.100 every thread std starts
/// leaves 176 bytes behind for good (measured, also for an empty thread
/// that is joined), and a device starts a thread for every run of every
/// container. A thread made by `pthread_create` leaves nothing.
pub fn spawn_detached<F: FnOnce() + Send + 'static>(
    stack: usize,
    core: i32,
    f: F,
) -> Result<(), i32> {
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
            pin_to_core: core,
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

/// Why a module does not start: the exit code that says so (C4 §4) and a
/// line for the one who pushed it.
type Refused = (u8, String);

/// One container's life, on its own thread: load, instantiate, `_start`,
/// free. Says in the slot whether `_start` is about to be called, and at
/// its end that the thread is gone.
fn container(context: Context, mut module: Vec<u8>) {
    let size = module.len();
    let (slot, changed) = &*context.shared;
    let (run, name, limits) = (context.run, context.name.as_str(), context.start.limits);
    let mut err = [0 as c_char; 128];
    let (mut loaded, mut inst, mut env, mut start, mut on_stop) = (
        core::ptr::null_mut(),
        core::ptr::null_mut(),
        core::ptr::null_mut(),
        core::ptr::null_mut(),
        core::ptr::null_mut(),
    );
    // SAFETY: WAMR is told about this thread first, as it must be of every
    // thread that calls it and is not the one that started the runtime.
    let known = unsafe { w::wasm_runtime_init_thread_env() };
    if known {
        // SAFETY: `module` is read by WAMR until `wasm_runtime_unload`, or
        // until WAMR says it reads it no longer, and lives until then;
        // `err` is a valid buffer. Every pointer is checked before it is
        // used.
        unsafe {
            // WAMR copies what it needs of the module beyond its code,
            // which it rewrites into a form of its own: the bytes can be
            // given back once the instance is made.
            let mut args: w::LoadArgs = core::mem::zeroed();
            args.name = c"".as_ptr().cast_mut();
            args.wasm_binary_freeable = true;
            loaded = w::wasm_runtime_load_ex(
                module.as_mut_ptr(),
                module.len() as u32,
                &args,
                err.as_mut_ptr(),
                err.len() as u32,
            );
            if !loaded.is_null() {
                // Heap 0: the host allocates nothing inside the guest.
                inst = w::wasm_runtime_instantiate(
                    loaded,
                    limits.stack,
                    0,
                    err.as_mut_ptr(),
                    err.len() as u32,
                );
            }
            if !inst.is_null() {
                if w::wasm_runtime_is_underlying_binary_freeable(loaded) {
                    module = Vec::new();
                }
                env = w::wasm_runtime_create_exec_env(inst, limits.stack);
                start = w::wasm_runtime_lookup_function(inst, c"_start".as_ptr());
                on_stop = w::wasm_runtime_lookup_function(inst, host::ON_STOP.as_ptr());
            }
        }
    }

    let refused: Option<Refused> = if !known {
        Some((
            exit::MEMORY_QUOTA,
            "no WAMR environment for the thread".into(),
        ))
    } else if loaded.is_null() {
        let why = format!("the module does not load: {}", cstr(err.as_ptr()));
        Some((exit::VIOLATION, why))
    } else if inst.is_null() {
        Some((
            exit::MEMORY_QUOTA,
            format!("no instance: {}", cstr(err.as_ptr())),
        ))
    } else if env.is_null() {
        let why = "no memory for the execution environment";
        Some((exit::MEMORY_QUOTA, why.into()))
    } else if start.is_null() {
        let why = "the module does not export `_start`";
        Some((exit::VIOLATION, why.into()))
    // SAFETY: start is a function of the live instance.
    } else if unsafe {
        w::wasm_func_get_param_count(start, inst) != 0
            || w::wasm_func_get_result_count(start, inst) != 0
    } {
        // Also for the host's sake: WAMR writes a function's results into
        // the argument buffer of the call, which has no room for any.
        let why = "`_start` takes or returns a value; it must do neither";
        Some((exit::VIOLATION, why.into()))
    } else if !on_stop.is_null()
        // SAFETY: on_stop is a function of the live instance.
        && unsafe {
            w::wasm_func_get_param_count(on_stop, inst) != 0
                || w::wasm_func_get_result_count(on_stop, inst) != 0
        }
    {
        let why = "`edge_on_stop` takes or returns a value; it must do neither";
        Some((exit::VIOLATION, why.into()))
    } else {
        // SAFETY: inst is live.
        let (now, memory) = unsafe { memory_of(inst) };
        // What it may grow to, not what it starts with: nothing holds a
        // `memory.grow` back later.
        if memory > u64::from(limits.memory) {
            let why = format!(
                "its memory is or may grow to {memory} bytes and its limit is {} (C2 §7 says how a module is built small)",
                limits.memory
            );
            Some((exit::MEMORY_QUOTA, why))
        } else if u64::from(free_heap()) < NATIVE_FLOOR as u64 + memory.saturating_sub(now) {
            // With its memory allocated and what it may still grow by
            // set aside (C4 §6.3).
            let why = format!(
                "no memory for it: {} bytes are free with {now} of its {memory} bytes of memory allocated, and {NATIVE_FLOOR} stay free",
                free_heap()
            );
            Some((exit::MEMORY_QUOTA, why))
        } else {
            None
        }
    };

    if let Some((code, why)) = refused {
        lock(slot).status = Status::Exited { run, code };
        logbuf::push(
            "event",
            &format!("exited run={run} name={name} code={code} ms=0 {why}"),
        );
        log::warn!("[{name} {run}] not started, exit {code}: {why}");
        lock(slot).started = Some(Err(why));
        changed.notify_all();
    } else {
        // SAFETY: inst is live. `context` outlives it: the instance is
        // freed before this function returns.
        unsafe {
            w::wasm_runtime_set_custom_data(inst, core::ptr::from_ref(&context).cast_mut().cast());
        }
        let go = {
            let mut slot = lock(slot);
            slot.inst = Some(Instance(inst));
            let record = Record::new(limits, host::now());
            slot.record = Some(if on_stop.is_null() {
                record
            } else {
                record.with_on_stop()
            });
            slot.status = Status::Running { run };
            slot.started = Some(Ok(()));
            !slot.killed
        };
        ipc::join(run, context.start.member.clone(), &context.shared);
        changed.notify_all();
        logbuf::push(
            "event",
            &format!("started run={run} name={name} size={size}"),
        );
        log::info!(
            "[{name} {run}] started, {} B, free heap {} B",
            size,
            free_heap()
        );

        let t0 = host::now();
        let mut argv = [0u32; 1];
        // SAFETY: env and start belong to the live instance; `_start` was
        // checked to take and return nothing, so argv is neither read nor
        // written.
        let ok = go && unsafe { w::wasm_runtime_call_wasm(env, start, 0, argv.as_mut_ptr()) };
        let ms = (host::now() - t0) / 1000;

        // Out of the slot before it is freed: from here neither `stop` nor
        // the watcher can reach it. Its handles are closed with it (C2 §3).
        let (killed, over_slice, gave, closed) = {
            let mut slot = lock(slot);
            slot.inst = None;
            let closed = slot
                .record
                .take()
                .map_or(Vec::new(), |mut record| record.end());
            (slot.killed, slot.over_slice, slot.exit, closed)
        };
        // What the firmware held for its handles goes back (C2 §3).
        for resource in &closed {
            if let Closed::Pin(pin) = resource {
                pins::release(*pin);
            }
        }
        let closed = closed.len();
        let (code, why) = if killed {
            (exit::STOPPED, " stopped".to_string())
        } else if over_slice {
            let why = format!(
                " computed for more than {} ms without waiting",
                limits.run_slice_ms
            );
            (exit::CPU_QUOTA, why)
        } else if gave == Some(exit::VIOLATION) {
            let why =
                format!(" made more than {DENIED_A_MINUTE} calls outside its grants in a minute");
            (exit::VIOLATION, why)
        } else if let Some(code) = gave {
            (code, String::new())
        } else if ok {
            (exit::CLEAN, String::new())
        } else {
            // SAFETY: inst and env are live, and nothing runs in them; the
            // strings are copied before they are freed.
            let (exception, stack) =
                unsafe { (w::wasm_runtime_get_exception(inst), stack_of(env)) };
            (exit::TRAP, format!(" {}{stack}", cstr(exception)))
        };
        let closed = match closed {
            0 => String::new(),
            n => format!(" closed={n}"),
        };
        // Before the exit is reported: its services, its mailbox, and
        // the word to those that watched it or wait for its answer
        // (C3 §8).
        ipc::leave(run, code);
        lock(slot).status = Status::Exited { run, code };
        logbuf::push(
            "event",
            &format!("exited run={run} name={name} code={code} ms={ms}{closed}{why}"),
        );
        log::info!("[{name} {run}] exited {code} after {ms} ms{closed}{why}");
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
        if known {
            w::wasm_runtime_destroy_thread_env();
        }
    }
    drop(module);
    // SAFETY: a query about the calling task.
    let spare = unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) };
    log::info!(
        "[{name} {run}] freed, free heap {} B, {spare} B of its stack never used",
        free_heap()
    );
    lock(slot).alive = false;
    changed.notify_all();
}

/// Bytes of the linear memory of `inst`: as it is now, and as it may grow.
///
/// # Safety
/// `inst` is a live instance.
// SAFETY: the caller's obligation is the one above.
pub unsafe fn memory_of(inst: w::wasm_module_inst_t) -> (u64, u64) {
    // SAFETY: by the caller; a module without a memory gives null.
    unsafe {
        let memory = w::wasm_runtime_get_default_memory(inst);
        if memory.is_null() {
            return (0, 0);
        }
        let page = w::wasm_memory_get_bytes_per_page(memory);
        (
            w::wasm_memory_get_cur_page_count(memory) * page,
            w::wasm_memory_get_max_page_count(memory) * page,
        )
    }
}

/// The call stack of the trap that ended the call in `env`, for the exit
/// event: ` at f3 < f1`, the innermost function first, or nothing.
///
/// # Safety
/// `env` is a live execution environment in which nothing runs.
// SAFETY: the caller's obligation is the one above.
unsafe fn stack_of(env: w::wasm_exec_env_t) -> String {
    // SAFETY: by the caller; WAMR writes at most the length it is given,
    // and ends what it writes with a NUL.
    let dump = unsafe {
        let len = w::wasm_runtime_get_call_stack_buf_size(env);
        let mut dump = vec![0u8; len as usize + 1];
        w::wasm_runtime_dump_call_stack_to_buf(env, dump.as_mut_ptr().cast(), len);
        dump
    };
    let text = String::from_utf8_lossy(&dump);
    match exit::call_stack(text.trim_end_matches('\0')) {
        stack if stack.is_empty() => stack,
        stack => format!(" at {stack}"),
    }
}

pub fn free_heap() -> u32 {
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
