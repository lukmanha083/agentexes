//! Assembling, loading and running programs in tests.
#![allow(dead_code)] // Each test file uses a part of this.

use ravm_core::atoms::AtomTable;
use ravm_core::budget::Budget;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::{Class, Outcome, Process};
use ravm_core::word::Word;
use ravm_format::instr::Opcode;
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::Term;

pub const SHARD: u32 = 1;
pub const ROOM: usize = 1 << 16;

pub struct Vm {
    pub atoms: AtomTable,
    pub release: Release,
}

/// Assembles and loads the given modules.
pub fn vm(sources: &[&str]) -> Vm {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    for source in sources {
        let module = match assemble(source, DEFAULT_MAX_MODULE_BYTES) {
            Ok(module) => module,
            Err(error) => panic!("{error} ({:?})\n{source}", error.kind),
        };
        let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
        release.add(loaded).expect("a new name");
    }
    Vm { atoms, release }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Res {
    Value(Term),
    Raised(Class, Term),
    HeapLimit,
    /// An exit signal with this reason ended an actor.
    Signal(Term),
    /// An actor ended in another way a shard knows, by its name.
    Ended(&'static str),
    Unsupported(Opcode),
    Fault(&'static str),
}

pub fn error(reason: &str) -> Res {
    Res::Raised(Class::Error, atom(reason))
}

pub fn value(term: Term) -> Res {
    Res::Value(term)
}

pub fn int(value: i64) -> Term {
    Term::Integer(value)
}

pub fn float(value: f64) -> Term {
    Term::float(value).expect("a finite float")
}

pub fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

pub fn tuple(elements: Vec<Term>) -> Term {
    Term::tuple(elements).expect("a tuple")
}

pub fn list(elements: Vec<Term>) -> Term {
    Term::list(elements)
}

pub fn binary(bytes: &[u8]) -> Term {
    Term::binary(bytes.to_vec()).expect("a binary")
}

impl Vm {
    /// Starts `module:function` on `arguments` in a process of `limit`
    /// words.
    pub fn start(
        &self,
        module: &str,
        function: &str,
        arguments: &[Term],
        limit: usize,
    ) -> (Process, AtomTable) {
        let mut atoms = self.atoms.clone();
        let mut process = Process::new(SHARD, limit);
        let words: Vec<Word> = arguments
            .iter()
            .map(|term| {
                process
                    .arena_mut()
                    .import(term, &mut atoms)
                    .expect("room for arguments")
            })
            .collect();
        let module = self
            .release
            .by_name(atoms.lookup(module).expect("module atom"))
            .expect("module");
        let name = atoms.lookup(function).expect("function atom");
        let arity = u8::try_from(arguments.len()).expect("few arguments");
        let function = self
            .release
            .module(module)
            .and_then(|m| m.function(name, arity))
            .expect("function");
        process
            .start(&self.release, module, function, &words)
            .expect("starts");
        (process, atoms)
    }

    /// Runs in slices of `slice` reductions and asks for a collection
    /// before each; also returns how many collections there were.
    pub fn collecting(
        &self,
        module: &str,
        function: &str,
        arguments: &[Term],
        limit: usize,
        slice: u64,
    ) -> (Res, u64) {
        self.driven(module, function, arguments, limit, slice, true)
    }

    /// Runs in slices of `slice` reductions; also returns how many slices.
    pub fn sliced(
        &self,
        module: &str,
        function: &str,
        arguments: &[Term],
        limit: usize,
        slice: u64,
    ) -> (Res, u64) {
        self.driven(module, function, arguments, limit, slice, false)
    }

    /// Runs in slices; returns the slices, or the collections if `collect`.
    fn driven(
        &self,
        module: &str,
        function: &str,
        arguments: &[Term],
        limit: usize,
        slice: u64,
        collect: bool,
    ) -> (Res, u64) {
        let (mut process, atoms) = self.start(module, function, arguments, limit);
        let mut slices = 0;
        loop {
            slices += 1;
            if collect {
                process.request_collection();
            }
            let export =
                |process: &Process, word| process.arena().export(word, &atoms).expect("a term");
            let result = match process.run(&self.release, &atoms, &mut Budget::new(slice)) {
                Outcome::Paused | Outcome::Yielded => continue,
                Outcome::Returned(word) => Res::Value(export(&process, word)),
                Outcome::Raised { class, reason } => Res::Raised(class, export(&process, reason)),
                Outcome::HeapLimit => Res::HeapLimit,
                Outcome::Unsupported(opcode) => Res::Unsupported(opcode),
                // Only a process that a shard runs reaches a receive.
                Outcome::Receive { .. } => Res::Fault("a receive outside a shard"),
                // Nor waits for a module.
                Outcome::Wants => Res::Fault("a wait for a module outside a shard"),
                Outcome::Asks => Res::Fault("a question to a shard outside one"),
                Outcome::Fault(what) => Res::Fault(what),
            };
            return (
                result,
                if collect {
                    process.collections()
                } else {
                    slices
                },
            );
        }
    }

    /// Runs in one piece and one reduction at a time, and requires the same
    /// result.
    pub fn limited(&self, module: &str, function: &str, arguments: &[Term], limit: usize) -> Res {
        let (whole, slices) = self.sliced(module, function, arguments, limit, u64::MAX);
        assert_eq!(slices, 1, "an unlimited budget is not spent");
        let (stepped, _) = self.sliced(module, function, arguments, limit, 1);
        assert_eq!(
            stepped, whole,
            "{module}:{function} one reduction at a time"
        );
        // Collecting at any point changes nothing either.
        for slice in [1, 3] {
            let (collected, _) = self.collecting(module, function, arguments, limit, slice);
            assert_eq!(
                collected, whole,
                "{module}:{function} collecting every {slice} reductions"
            );
        }
        let (chunked, _) = self.sliced(module, function, arguments, limit, 7);
        assert_eq!(
            chunked, whole,
            "{module}:{function} seven reductions at a time"
        );
        whole
    }

    pub fn call(&self, module: &str, function: &str, arguments: &[Term]) -> Res {
        self.limited(module, function, arguments, ROOM)
    }
}

/// A module `m` with one exported function per instruction name: each
/// loads its arguments and applies the instruction.
pub fn operators(names: &[(&str, usize)]) -> Vm {
    let mut source = String::from("module m abi 1\n");
    for (name, arity) in names {
        source.push_str(&format!(
            "func {}/{arity} export locals 0 stack {arity}\n",
            name.to_lowercase()
        ));
        for slot in 0..*arity {
            source.push_str(&format!("    LOAD_LOCAL {slot}\n"));
        }
        source.push_str(&format!("    {name}\n    RETURN\nend\n"));
    }
    vm(&[&source])
}
