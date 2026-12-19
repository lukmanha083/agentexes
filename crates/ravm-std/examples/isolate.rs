//! The runtime as a Worker loads it: a program for `wasm32-unknown-unknown`
//! that holds what a shard needs and nothing of the tools around it
//! (specification §18, fact 2; `docs/ravm/platform.md`). It decodes and
//! loads the modules of the library, activates a shard over a store in
//! memory, and has an actor reverse a list in it.
//!
//! ```sh
//! cargo build --profile wasm-release --target wasm32-unknown-unknown \
//!     -p ravm-std --example isolate
//! ```
//!
//! The program takes nothing and prints nothing. It ends with 0 when the
//! actor ended as it should, and with the number of the step that failed
//! otherwise. Its size is that of the runtime without the glue of an
//! adapter: the assembler is not in it, and neither is anything that is
//! there for tests.

use std::process::ExitCode;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_core::store::MemoryStore;
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::term::Term;

const SHARD: u32 = 1;

/// The length of the list that is reversed.
const LENGTH: i64 = 10_000;

fn run() -> Result<(), u8> {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    for module in ravm_std::MODULES {
        let module = Module::decode(module.bytes, DEFAULT_MAX_MODULE_BYTES).map_err(|_| 1)?;
        let loaded = LoadedModule::load(&module, SHARD, &mut atoms).map_err(|_| 2)?;
        release.add(loaded).map_err(|_| 3)?;
    }
    let store = Box::new(MemoryStore::new());
    let mut shard = Shard::open(SHARD, Config::default(), atoms, release, store).map_err(|_| 4)?;
    let lists = shard.atoms().lookup("lists").ok_or(5)?;
    let reverse = shard.atoms().lookup("reverse").ok_or(5)?;
    let list = Term::list((0..LENGTH).map(Term::Integer).collect());
    let root = shard
        .spawn(lists, reverse, &[list], Priority::Normal)
        .map_err(|_| 6)?;
    shard.trace_slices(true);
    let mut ended = false;
    loop {
        let progress = shard.run();
        ended |= shard
            .take_records()
            .iter()
            .any(|record| matches!(record, Record::Exited { pid, exit: Exit::Normal, .. } if *pid == root));
        if progress != Progress::More {
            break;
        }
    }
    shard.check().map_err(|_| 7)?;
    if ended && shard.actors() == 0 {
        Ok(())
    } else {
        Err(8)
    }
}

fn main() -> ExitCode {
    run().map_or_else(ExitCode::from, |()| ExitCode::SUCCESS)
}
