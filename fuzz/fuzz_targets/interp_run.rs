//! Any bytes that are a valid module, run (specification §5.7: a validated
//! module cannot corrupt the runtime).
//!
//! The first three bytes choose how: the size of a slice, the memory
//! limit, and whether collections are asked for. The rest is a module
//! file. Every function of an accepted module is run twice, in one piece
//! and in slices, with small integers as arguments. A run must not panic,
//! must never report a fault of the runtime, must stay inside its memory
//! limit, and must give the same result both ways.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ravm_core::atoms::AtomTable;
use ravm_core::budget::Budget;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::{Class, Outcome, Process};
use ravm_core::word::Word;
use ravm_format::instr::Opcode;
use ravm_format::module::Module;
use ravm_format::term::Term;

const MODULE_LIMIT: usize = 1 << 16;
/// Reductions one run may use; a run that needs more is not compared.
const REDUCTIONS: u64 = 20_000;
/// Functions of one module that are run.
const FUNCTIONS: u32 = 16;

#[derive(Debug, PartialEq)]
enum Res {
    Value(Term),
    Raised(Class, Term),
    HeapLimit,
    Unsupported(Opcode),
    OutOfTime,
}

struct Run<'a> {
    release: &'a Release,
    atoms: &'a AtomTable,
    function: u32,
    arity: u8,
    limit: usize,
}

impl Run<'_> {
    fn go(&self, slice: u64, collect: bool) -> Res {
        let mut process = Process::new(1, self.limit);
        let arguments: Vec<Word> = (0..i64::from(self.arity))
            .filter_map(Word::small_int)
            .collect();
        if process
            .start(self.release, 0, self.function, &arguments)
            .is_err()
        {
            // The first frame does not fit.
            return Res::HeapLimit;
        }
        let mut spent = 0;
        loop {
            if spent >= REDUCTIONS {
                return Res::OutOfTime;
            }
            if collect {
                process.request_collection();
            }
            let mut budget = Budget::new(slice.min(REDUCTIONS - spent));
            let before = budget.left();
            let outcome = process.run(self.release, self.atoms, &mut budget);
            spent += (before - budget.left()).max(1);
            let held = process.arena().used() + process.stack_words() + 4 * process.depth();
            assert!(held <= self.limit, "{held} words held under {}", self.limit);
            let export = |word| {
                process
                    .arena()
                    .export(word, self.atoms)
                    .expect("a result is a term")
            };
            return match outcome {
                Outcome::Paused => continue,
                Outcome::Returned(word) => Res::Value(export(word)),
                Outcome::Raised { class, reason } => Res::Raised(class, export(reason)),
                Outcome::HeapLimit => Res::HeapLimit,
                Outcome::Unsupported(opcode) => Res::Unsupported(opcode),
                Outcome::Fault(what) => panic!("the runtime reports a fault: {what}"),
            };
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&[slice, limit, collect], bytes)) = data.split_first_chunk() else {
        return;
    };
    let Ok(module) = Module::decode(bytes, MODULE_LIMIT) else {
        return;
    };
    let mut atoms = AtomTable::default();
    let Ok(loaded) = LoadedModule::load(&module, 1, &mut atoms) else {
        return;
    };
    let mut release = Release::new();
    release.add(loaded).expect("the first module of a release");

    let functions = &module.parts().functions;
    for (function, declared) in (0..FUNCTIONS).zip(functions) {
        let run = Run {
            release: &release,
            atoms: &atoms,
            function,
            arity: declared.arity,
            // 64 to 16,384 words.
            limit: 64 << (limit % 9),
        };
        let whole = run.go(REDUCTIONS, false);
        let sliced = run.go(u64::from(slice % 32) + 1, collect % 2 == 1);
        // A run cut into slices pays for a little less of what it does, so
        // only one of the two may run out of time.
        if whole != Res::OutOfTime && sliced != Res::OutOfTime {
            assert_eq!(whole, sliced, "function {function}");
        }
    }
});
