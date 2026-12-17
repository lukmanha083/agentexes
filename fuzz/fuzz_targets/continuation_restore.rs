//! Any bytes, given to the decoder of continuations (contract 06 §4.3).
//!
//! It must end with a process or an error however its work is cut, and
//! never panic. What it accepts must be what the encoder writes for the
//! process it built, byte for byte: the decoder is strict.
#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use ravm_core::atoms::AtomTable;
use ravm_core::budget::{Budget, Step};
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::{Persist, Restore};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;

/// The program the seeds are continuations of.
const SOURCE: &str = include_str!("../../crates/ravm-core/tests/continuation.rasm");
/// The atoms the seeds' terms hold besides the program's.
const ATOMS: [&str; 4] = ["a", "b", "one", "kept"];
const SHARD: u32 = 1;
const WORDS: usize = 1 << 14;

static WORLD: LazyLock<(AtomTable, Release)> = LazyLock::new(|| {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let module = assemble(SOURCE, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
    release.add(loaded).expect("a new name");
    for name in ATOMS {
        atoms.intern(name).expect("room");
    }
    (atoms, release)
});

fuzz_target!(|data: &[u8]| {
    let Some((choice, input)) = data.split_first() else {
        return;
    };
    let slice = match choice & 3 {
        0 => 1,
        1 => 3,
        2 => 40,
        _ => u64::MAX,
    };
    let (atoms, release) = &*WORLD;
    let mut restore = Restore::new(SHARD, WORDS);
    let restored = loop {
        let mut budget = Budget::new(slice);
        match restore.run(input, release, atoms, &mut budget) {
            Ok(Step::Done(restored)) => break restored,
            Ok(Step::Paused) => assert!(budget.is_spent()),
            Err(_) => return,
        }
    };
    let mut persist = Persist::new(restored.turn, usize::MAX);
    let bytes = loop {
        let mut budget = Budget::new(slice);
        match persist.run(&restored.process, release, atoms, &mut budget) {
            Ok(Step::Done(bytes)) => break bytes,
            Ok(Step::Paused) => assert!(budget.is_spent()),
            Err(error) => panic!("{error}"),
        }
    };
    assert_eq!(bytes, input);
});
