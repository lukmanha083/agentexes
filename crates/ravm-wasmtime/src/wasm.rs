//! The module of `ravm-cf` in Wasmtime: its exports called, and its
//! imports answered from a store.

use ravm_cf::host::FAILED;
use ravm_core::store::Store;
use wasmtime::{Caller, Engine, Linker, Memory, TypedFunc};

use crate::backing::{Asked, Backing};
use crate::{Boundary, Error, Result};

/// The name the module imports from (contract 07 §4).
const HOST: &str = "ravm_host";

/// The module, compiled: instances are made of it.
#[derive(Debug, Clone)]
pub struct Module {
    engine: Engine,
    module: wasmtime::Module,
}

/// An export that takes the length of the input and gives bytes.
type Takes = TypedFunc<i32, i32>;
/// An export that takes nothing.
type Gives = TypedFunc<(), i32>;

/// The exports of an instance (contract 07 §2.1, §3, §5).
struct Exports {
    input: Takes,
    output: Gives,
    load: Takes,
    hold: Takes,
    release: Takes,
    open: Takes,
    resources: Takes,
    start: Takes,
    begun: Takes,
    fetching: Takes,
    absent: Takes,
    retire: Takes,
    result: Takes,
    advance: TypedFunc<i64, i32>,
    run: Gives,
    persist: Gives,
    next_timer: TypedFunc<(), i64>,
    spawn: Takes,
    send: Takes,
    whereis: Takes,
    status: Gives,
    take: Gives,
    channels: Gives,
    busy: Gives,
    levels: Gives,
    inspect: Takes,
    tracing: Takes,
    trace: Gives,
    batch: Takes,
    acked: Takes,
    deliver: Takes,
    check_store: Gives,
}

/// One instance of the module, over its store: one life of a shard.
pub struct Instance {
    store: wasmtime::Store<Backing>,
    memory: Memory,
    exports: Exports,
    /// Why the instance is to be dropped, if it is.
    failed: Option<String>,
}

impl core::fmt::Debug for Instance {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Instance")
            .field("store", self.store.data())
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

fn invalid(error: impl core::fmt::Display) -> Error {
    Error::Module(error.to_string())
}

/// The bytes at `at` of the module's memory, `len` long, if they are in
/// it. An address and a length of the boundary are unsigned (contract
/// 07 §1.1).
fn span(memory: &[u8], at: i32, len: i32) -> Option<&[u8]> {
    let (at, len) = (at.cast_unsigned() as usize, len.cast_unsigned() as usize);
    memory.get(at..)?.get(..len)
}

/// The memory of the module that calls an import, and the imports.
fn reach<'a>(caller: &'a mut Caller<'_, Backing>) -> Option<(&'a mut [u8], &'a mut Backing)> {
    let memory = caller.get_export("memory")?.into_memory()?;
    Some(memory.data_and_store_mut(caller))
}

impl Module {
    /// Compiles the bytes of a Wasm module.
    ///
    /// # Errors
    ///
    /// [`Error::Module`] if they are none that Wasmtime takes.
    pub fn new(bytes: &[u8]) -> Result<Self> {
        let engine = Engine::default();
        let module = wasmtime::Module::new(&engine, bytes).map_err(invalid)?;
        Ok(Self { engine, module })
    }

    /// The imports of contract 07 §4. None of them traps: what cannot
    /// be read of the module's memory is a failed read.
    fn imports(&self) -> wasmtime::Result<Linker<Backing>> {
        let mut linker = Linker::new(&self.engine);
        linker.func_wrap(
            HOST,
            "get",
            |mut caller: Caller<'_, Backing>,
             table: i32,
             table_len: i32,
             key: i32,
             key_len: i32| {
                let Some((memory, backing)) = reach(&mut caller) else {
                    return FAILED;
                };
                match (span(memory, table, table_len), span(memory, key, key_len)) {
                    (Some(table), Some(key)) => backing.get(table, key),
                    _ => FAILED,
                }
            },
        )?;
        linker.func_wrap(
            HOST,
            "next",
            |mut caller: Caller<'_, Backing>,
             table: i32,
             table_len: i32,
             from: i32,
             from_len: i32| {
                let Some((memory, backing)) = reach(&mut caller) else {
                    return FAILED;
                };
                match (span(memory, table, table_len), span(memory, from, from_len)) {
                    (Some(table), Some(from)) => backing.next(table, from),
                    _ => FAILED,
                }
            },
        )?;
        linker.func_wrap(
            HOST,
            "prev",
            |mut caller: Caller<'_, Backing>,
             table: i32,
             table_len: i32,
             before: i32,
             before_len: i32,
             bounded: i32| {
                let Some((memory, backing)) = reach(&mut caller) else {
                    return FAILED;
                };
                let Some(table) = span(memory, table, table_len) else {
                    return FAILED;
                };
                if bounded == 0 {
                    return backing.prev(table, None);
                }
                match span(memory, before, before_len) {
                    Some(before) => backing.prev(table, Some(before)),
                    None => FAILED,
                }
            },
        )?;
        linker.func_wrap(
            HOST,
            "take",
            |mut caller: Caller<'_, Backing>, at: i32, len: i32| {
                let Some((memory, backing)) = reach(&mut caller) else {
                    return -1;
                };
                let (at, len) = (at.cast_unsigned() as usize, len.cast_unsigned() as usize);
                match memory.get_mut(at..).and_then(|rest| rest.get_mut(..len)) {
                    Some(into) => backing.take(into),
                    None => -1,
                }
            },
        )?;
        linker.func_wrap(
            HOST,
            "commit",
            |mut caller: Caller<'_, Backing>, at: i32, len: i32| {
                let Some((memory, backing)) = reach(&mut caller) else {
                    return -2;
                };
                match span(memory, at, len) {
                    Some(writes) => backing.commit(writes),
                    None => -2,
                }
            },
        )?;
        linker.func_wrap(
            HOST,
            "random",
            |mut caller: Caller<'_, Backing>, at: i32, len: i32| {
                let Some((memory, backing)) = reach(&mut caller) else {
                    return -1;
                };
                let (at, len) = (at.cast_unsigned() as usize, len.cast_unsigned() as usize);
                match memory.get_mut(at..).and_then(|rest| rest.get_mut(..len)) {
                    Some(into) => {
                        backing.random(into);
                        0
                    }
                    None => -1,
                }
            },
        )?;
        linker.func_wrap(
            HOST,
            "log",
            |mut caller: Caller<'_, Backing>, level: i32, at: i32, len: i32| {
                let Some((memory, backing)) = reach(&mut caller) else {
                    return -1;
                };
                match span(memory, at, len) {
                    Some(line) => {
                        backing.log(level, line);
                        0
                    }
                    None => -1,
                }
            },
        )?;
        Ok(linker)
    }

    /// A new instance over `store`: nothing is loaded, and no shard
    /// runs.
    ///
    /// # Errors
    ///
    /// [`Error::Module`] if the module does not import and export what
    /// contract 07 says, or is of another number of the boundary than
    /// this host (`ravm_cf::ABI`).
    pub fn instantiate(&self, store: Box<dyn Store>) -> Result<Instance> {
        let mut store = wasmtime::Store::new(&self.engine, Backing::new(store));
        let instance = self
            .imports()
            .map_err(invalid)?
            .instantiate(&mut store, &self.module)
            .map_err(invalid)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| invalid("no memory is exported"))?;
        let abi: Gives = instance
            .get_typed_func(&mut store, "ravm_abi")
            .map_err(invalid)?;
        let number = abi.call(&mut store, ()).map_err(invalid)?;
        if number != ravm_cf::ABI {
            return Err(invalid(format_args!(
                "its boundary is number {number}, and this host is written for {}",
                ravm_cf::ABI
            )));
        }
        macro_rules! export {
            ($name:literal) => {
                instance
                    .get_typed_func(&mut store, $name)
                    .map_err(invalid)?
            };
        }
        let exports = Exports {
            input: export!("ravm_input"),
            output: export!("ravm_output"),
            load: export!("ravm_load"),
            hold: export!("ravm_hold"),
            release: export!("ravm_release"),
            open: export!("ravm_open"),
            resources: export!("ravm_resources"),
            start: export!("ravm_start"),
            begun: export!("ravm_begun"),
            fetching: export!("ravm_fetching"),
            absent: export!("ravm_absent"),
            retire: export!("ravm_retire"),
            result: export!("ravm_result"),
            advance: export!("ravm_advance"),
            run: export!("ravm_run"),
            persist: export!("ravm_persist"),
            next_timer: export!("ravm_next_timer"),
            spawn: export!("ravm_spawn"),
            send: export!("ravm_send"),
            whereis: export!("ravm_whereis"),
            status: export!("ravm_status"),
            take: export!("ravm_take"),
            channels: export!("ravm_channels"),
            busy: export!("ravm_busy"),
            levels: export!("ravm_levels"),
            inspect: export!("ravm_inspect"),
            tracing: export!("ravm_tracing"),
            trace: export!("ravm_trace"),
            batch: export!("ravm_batch"),
            acked: export!("ravm_acked"),
            deliver: export!("ravm_deliver"),
            check_store: export!("ravm_check_store"),
        };
        Ok(Instance {
            store,
            memory,
            exports,
            failed: None,
        })
    }
}

impl Instance {
    /// The store of the instance.
    #[must_use]
    pub fn store(&self) -> &dyn Store {
        self.store.data().store()
    }

    /// How many bytes the memory of the instance is (specification
    /// §7.6).
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        self.memory.data_size(&self.store)
    }

    /// The instance is to be dropped from here on (contract 07 §6.4).
    fn fail(&mut self, why: impl core::fmt::Display) -> Error {
        let why = why.to_string();
        self.failed = Some(why.clone());
        Error::Failed(why)
    }

    /// Calls an export, unless the instance has failed.
    fn call<P, R>(&mut self, export: fn(&Exports) -> &TypedFunc<P, R>, with: P) -> Result<R>
    where
        P: wasmtime::WasmParams,
        R: wasmtime::WasmResults,
    {
        if let Some(why) = &self.failed {
            return Err(Error::Failed(why.clone()));
        }
        export(&self.exports)
            .call(&mut self.store, with)
            .map_err(|trap| self.fail(trap))
    }

    /// A result that is a number: negative is a refusal.
    fn number(result: i32) -> Result<i32> {
        if result < 0 {
            Err(Error::Refused(result))
        } else {
            Ok(result)
        }
    }

    /// The bytes a call left in the output buffer, of which it returned
    /// the length.
    fn output(&mut self, length: i32) -> Result<Vec<u8>> {
        let length = Self::number(length)?;
        // Read again after every call: the memory may have grown.
        let at = self.call(|exports| &exports.output, ())?;
        match span(self.memory.data(&self.store), at, length) {
            Some(bytes) => Ok(bytes.to_vec()),
            None => Err(self.fail("the output buffer is not in the memory")),
        }
    }

    /// Calls an export that takes nothing and gives bytes.
    fn gives(&mut self, export: fn(&Exports) -> &Gives) -> Result<Vec<u8>> {
        let length = self.call(export, ())?;
        self.output(length)
    }

    /// Calls an export that takes `input` and gives bytes.
    fn takes(&mut self, export: fn(&Exports) -> &Takes, input: &[u8]) -> Result<Vec<u8>> {
        let Ok(len) = i32::try_from(input.len()) else {
            return Err(Error::Refused(ravm_cf::runtime::Refusal::BadInput.code()));
        };
        let at = self.call(|exports| &exports.input, len)?;
        if at == 0 {
            return Err(self.fail("the module gave no input buffer"));
        }
        let at = at.cast_unsigned() as usize;
        if self.memory.write(&mut self.store, at, input).is_err() {
            return Err(self.fail("the input buffer is not in the memory"));
        }
        let length = self.call(export, len)?;
        self.output(length)
    }
}

impl Boundary for Instance {
    fn load(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.load, input)
    }

    fn hold(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.hold, input)
    }

    fn release(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.release, input)
    }

    fn open(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.open, input)
    }

    fn resources(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.resources, input)
    }

    fn start(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.start, input)
    }

    fn begun(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.begun, input)
    }

    fn fetching(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.fetching, input)
    }

    fn absent(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.absent, input)
    }

    fn retire(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.retire, input)
    }

    fn result(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.result, input)
    }

    fn advance(&mut self, now: i64) -> Result<i32> {
        Self::number(self.call(|exports| &exports.advance, now)?)
    }

    fn run(&mut self) -> Result<i32> {
        Self::number(self.call(|exports| &exports.run, ())?)
    }

    fn persist(&mut self) -> Result<i32> {
        Self::number(self.call(|exports| &exports.persist, ())?)
    }

    fn next_timer(&mut self) -> Result<Option<i64>> {
        Ok(Some(self.call(|exports| &exports.next_timer, ())?).filter(|time| *time >= 0))
    }

    fn spawn(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.spawn, input)
    }

    fn send(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.send, input)
    }

    fn whereis(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.whereis, input)
    }

    fn status(&mut self) -> Result<Vec<u8>> {
        self.gives(|exports| &exports.status)
    }

    fn take(&mut self) -> Result<Vec<u8>> {
        self.gives(|exports| &exports.take)
    }

    fn channels(&mut self) -> Result<Vec<u8>> {
        self.gives(|exports| &exports.channels)
    }

    fn levels(&mut self) -> Result<Vec<u8>> {
        self.gives(|exports| &exports.levels)
    }

    fn busy(&mut self) -> Result<Vec<u8>> {
        self.gives(|exports| &exports.busy)
    }

    fn inspect(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.inspect, input)
    }

    fn tracing(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.tracing, input)
    }

    fn trace(&mut self) -> Result<Vec<u8>> {
        self.gives(|exports| &exports.trace)
    }

    fn batch(&mut self, peer: u32) -> Result<Vec<u8>> {
        // The index of a shard is unsigned (contract 08 §10).
        let length = self.call(|exports| &exports.batch, peer.cast_signed())?;
        self.output(length)
    }

    fn acked(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.acked, input)
    }

    fn deliver(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.takes(|exports| &exports.deliver, input)
    }

    fn check_store(&mut self) -> Result<Vec<u8>> {
        self.gives(|exports| &exports.check_store)
    }

    fn asked(&self) -> Asked {
        self.store.data().asked()
    }
}
