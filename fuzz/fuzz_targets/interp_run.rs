//! Any bytes that are a valid module, run (specification §5.7: a validated
//! module cannot corrupt the runtime).
//!
//! The first three bytes choose how: the size of a slice, the memory
//! limit, and whether collections are asked for. The rest is a module
//! file. Every function of an accepted module is run twice, in one piece
//! and in slices, with small integers as arguments. A run must not panic,
//! must never report a fault of the runtime, must stay inside its memory
//! limit, and must give the same result both ways.
//!
//! "The same result" is the same kind of outcome and, for a term, the same
//! bounded digest: its first few thousand parts, and the first 64 bytes of
//! each binary. Two runs are not compared when either needs more than the
//! reductions allowed.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ravm_core::arena::{Arena, View};
use ravm_core::atoms::AtomTable;
use ravm_core::budget::Budget;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::{Class, Outcome, Process};
use ravm_core::word::Word;
use ravm_format::instr::Opcode;
use ravm_format::module::Module;

const MODULE_LIMIT: usize = 1 << 16;
/// Reductions one run may use; a run that needs more is not compared.
const REDUCTIONS: u64 = 20_000;
/// Parts of a result that are looked at when two results are compared.
const DIGEST_PARTS: usize = 4_096;

/// What a term is, part by part and in a fixed order, up to
/// [`DIGEST_PARTS`] parts. A term can refer to the same sub-term many
/// times, so that written out as a tree it would not fit in memory;
/// following the first few thousand parts is enough to tell results apart.
fn digest(arena: &Arena, term: Word) -> Vec<u64> {
    let mut parts = Vec::new();
    let mut todo = vec![term];
    while let Some(word) = todo.pop() {
        if parts.len() >= DIGEST_PARTS {
            break;
        }
        // The terms still to do never number more than the parts allowed.
        let mut later = |words: &[Word]| {
            let room = DIGEST_PARTS.saturating_sub(todo.len());
            // Pushed last first, so that the first is looked at first.
            todo.extend(words.iter().rev().take(room).copied());
        };
        match arena.view(word) {
            View::Integer(value) => parts.extend([1, value.cast_unsigned()]),
            View::Float(value) => parts.extend([2, value.get().to_bits()]),
            View::Atom(index) => parts.extend([3, u64::from(index)]),
            View::Nil => parts.push(4),
            View::List { head, tail } => {
                parts.push(5);
                later(&[head, tail]);
            }
            View::Tuple(elements) => {
                parts.extend([6, elements.len() as u64]);
                later(elements);
            }
            View::Map(map) => {
                parts.extend([7, map.keys.len() as u64]);
                later(map.values);
                later(map.keys);
            }
            View::Binary(binary) => {
                parts.extend([8, binary.len() as u64]);
                parts.extend(binary.iter().take(64).map(u64::from));
            }
            View::Closure(closure) => {
                parts.extend([9, u64::from(closure.function)]);
                parts.push(closure.captured.len() as u64);
                parts.extend(closure.module().iter().map(|byte| u64::from(*byte)));
                later(closure.captured);
            }
            View::Reference(_) => parts.push(10),
            View::Pid(_) => parts.push(11),
            View::Capability(_) => parts.push(12),
            View::Invalid => panic!("a result is not a term"),
        }
    }
    parts
}

#[derive(Debug, PartialEq)]
enum Res {
    Value(Vec<u64>),
    Raised(Class, Vec<u64>),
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
            let export = |word| digest(process.arena(), word);
            return match outcome {
                Outcome::Paused | Outcome::Yielded => continue,
                Outcome::Returned(word) => Res::Value(export(word)),
                Outcome::Raised { class, reason } => Res::Raised(class, export(reason)),
                Outcome::HeapLimit => Res::HeapLimit,
                Outcome::Unsupported(opcode) => Res::Unsupported(opcode),
                // Only a process that a shard runs reaches a receive.
                Outcome::Receive { .. } => panic!("a receive outside a shard"),
                Outcome::Wants => panic!("a wait for a module outside a shard"),
                Outcome::Asks => panic!("a question to a shard outside one"),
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
    for (function, declared) in (0u32..).zip(functions) {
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
