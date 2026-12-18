//! The programs that are measured, shared by the Criterion benchmarks
//! (`benches/vm.rs`) and the calibration run (`examples/calibrate.rs`).
//!
//! Each workload leans on one kind of work, so that the time one reduction
//! stands for can be compared between kinds (specification §9.3).
#![allow(dead_code)] // Each user takes a part of this.

pub mod actors;
pub mod durable;

use ravm_core::atoms::AtomTable;
use ravm_core::budget::Budget;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::{Outcome, Process};
use ravm_core::word::Word;
use ravm_format::rasm::assemble;

const PROGRAMS: &str = "module w abi 1
const <<1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16>>

; Simple instructions only: count(N, Acc) = count(N - 1, Acc + 1).
func count/2 export locals 0 stack 3
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 1
    SUB
    LOAD_LOCAL 1
    INT 1
    ADD
    TAIL_CALL count/2
done:
    LOAD_LOCAL 1
    RETURN
end

; Calls and returns: fib(N) = fib(N - 1) + fib(N - 2).
func fib/1 export locals 0 stack 3
    LOAD_LOCAL 0
    INT 2
    LT
    JUMP_IF_TRUE @small
    LOAD_LOCAL 0
    INT 1
    SUB
    CALL fib/1
    LOAD_LOCAL 0
    INT 2
    SUB
    CALL fib/1
    ADD
    RETURN
small:
    LOAD_LOCAL 0
    RETURN
end

; Small allocations that are dropped at once: tuples(N, T).
func tuples/2 export locals 0 stack 5
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 1
    SUB
    LOAD_LOCAL 0
    LOAD_LOCAL 0
    LOAD_LOCAL 0
    LOAD_LOCAL 0
    MAKE_TUPLE 4
    TAIL_CALL tuples/2
done:
    LOAD_LOCAL 1
    RETURN
end

; Allocations that are kept: a list of N elements, then its length.
func list/1 export locals 0 stack 2
    LOAD_LOCAL 0
    NIL
    CALL build/2
    LENGTH
    RETURN
end

; Walking: a list of N elements is made twice, and the two are compared
; R times. walk(N, R).
func walk/2 export locals 2 stack 3
    LOAD_LOCAL 0
    NIL
    CALL build/2
    STORE_LOCAL 2
    LOAD_LOCAL 0
    NIL
    CALL build/2
    STORE_LOCAL 3
again:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    EQ
    POP
    LOAD_LOCAL 2
    LENGTH
    POP
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @again
done:
    ATOM ok
    RETURN
end
func build/2 locals 0 stack 3
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 1
    SUB
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CONS
    TAIL_CALL build/2
done:
    LOAD_LOCAL 1
    RETURN
end

; Maps: N keys are put one by one, then each is looked up. maps(N).
func maps/1 export locals 2 stack 3
    MAKE_MAP 0
    STORE_LOCAL 1
    LOAD_LOCAL 0
    STORE_LOCAL 2
put:
    LOAD_LOCAL 2
    INT 0
    EQ
    JUMP_IF_TRUE @look
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 2
    MAP_PUT
    STORE_LOCAL 1
    LOAD_LOCAL 2
    INT 1
    SUB
    STORE_LOCAL 2
    JUMP @put
look:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 1
    LOAD_LOCAL 0
    MAP_GET @done
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @look
done:
    LOAD_LOCAL 1
    SIZE
    RETURN
end

; Binaries: a binary is doubled D times, then sliced R times.
; binaries(D, R).
func binaries/2 export locals 1 stack 4
    CONST 0
    STORE_LOCAL 2
double:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @slice
    LOAD_LOCAL 2
    LOAD_LOCAL 2
    BINARY_CONCAT
    STORE_LOCAL 2
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @double
slice:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 2
    INT 3
    LOAD_LOCAL 2
    SIZE
    INT 3
    SUB
    BINARY_SLICE
    POP
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @slice
done:
    LOAD_LOCAL 2
    SIZE
    RETURN
end

; Collection: a list of N elements is kept while R rounds of nothing
; pass; the driver asks for a collection every few reductions.
; keep(N, R).
func keep/2 export locals 1 stack 3
    LOAD_LOCAL 0
    NIL
    CALL build/2
    STORE_LOCAL 2
    LOAD_LOCAL 1
    INT 0
    CALL count/2
    POP
    LOAD_LOCAL 2
    LENGTH
    RETURN
end

; A list of N pairs whose keys are in no order, in front of Acc: pairs(N, Acc).
func pairs/2 locals 0 stack 5
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 1
    SUB
    LOAD_LOCAL 0
    INT 7919
    MUL
    INT 10007
    REM
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    LOAD_LOCAL 1
    CONS
    TAIL_CALL pairs/2
done:
    LOAD_LOCAL 1
    RETURN
end

; A map made of a list of N pairs, Rounds times and once more:
; from_list(N, Rounds).
func from_list/2 export locals 1 stack 2
    LOAD_LOCAL 0
    NIL
    CALL pairs/2
    STORE_LOCAL 2
again:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 2
    MAP_FROM_LIST
    POP
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @again
done:
    LOAD_LOCAL 2
    MAP_FROM_LIST
    SIZE
    RETURN
end";

/// One program to measure.
#[derive(Debug, Clone, Copy)]
pub struct Workload {
    /// A short name.
    pub name: &'static str,
    /// What kind of work it is mostly.
    pub kind: &'static str,
    function: &'static str,
    arguments: &'static [i64],
    /// Words the process may hold.
    limit: usize,
    /// Ask for a collection after every this many reductions.
    collect_every: Option<u64>,
    /// The integer the function returns, where it returns one.
    expected: Option<i64>,
}

/// The workloads, lightest kind of work first.
pub const WORKLOADS: &[Workload] = &[
    Workload {
        name: "dispatch",
        kind: "simple instructions",
        function: "count",
        arguments: &[300_000, 0],
        limit: 1 << 12,
        collect_every: None,
        expected: Some(300_000),
    },
    Workload {
        name: "calls",
        kind: "calls and returns",
        function: "fib",
        arguments: &[24],
        limit: 1 << 12,
        collect_every: None,
        expected: Some(46_368),
    },
    Workload {
        name: "tuples",
        kind: "allocation, dropped at once",
        function: "tuples",
        arguments: &[200_000, 0],
        limit: 1 << 16,
        collect_every: None,
        expected: None,
    },
    Workload {
        name: "list",
        kind: "allocation, kept",
        function: "list",
        arguments: &[100_000],
        limit: 1 << 20,
        collect_every: None,
        expected: Some(100_000),
    },
    Workload {
        name: "walk",
        kind: "comparison and length of long lists",
        function: "walk",
        arguments: &[20_000, 50],
        limit: 1 << 18,
        collect_every: None,
        expected: None,
    },
    Workload {
        name: "maps",
        kind: "map put and get",
        function: "maps",
        arguments: &[1_000],
        limit: 1 << 16,
        collect_every: None,
        expected: Some(1_000),
    },
    Workload {
        name: "binaries",
        kind: "binary concat and slice",
        function: "binaries",
        arguments: &[12, 200],
        limit: 1 << 18,
        collect_every: None,
        expected: Some(65_536),
    },
    Workload {
        name: "collect",
        kind: "collection of a live heap",
        function: "keep",
        arguments: &[50_000, 20_000],
        limit: 1 << 20,
        collect_every: Some(2_000),
        expected: Some(50_000),
    },
];

/// A map made of a list of 1,000 pairs, 200 times: what a reduction of
/// `MAP_FROM_LIST` stands for. Measured apart from [`WORKLOADS`], by
/// `calibrate from_list`.
pub const FROM_LIST: Workload = Workload {
    name: "from_list",
    kind: "map from a list of pairs",
    function: "from_list",
    arguments: &[1_000, 200],
    limit: 1 << 16,
    collect_every: None,
    expected: Some(1_000),
};

/// What a run cost.
#[derive(Debug, Clone, Copy)]
pub struct Cost {
    /// Reductions charged.
    pub reductions: u64,
    /// Collections that finished.
    pub collections: u64,
    /// Words in the arena at the end.
    pub words: usize,
}

/// The programs, loaded.
pub struct Machine {
    atoms: AtomTable,
    release: Release,
}

impl Machine {
    /// Assembles and loads the programs.
    pub fn new() -> Self {
        let module = assemble(PROGRAMS, 1 << 20).expect("the programs assemble");
        let mut atoms = AtomTable::default();
        let loaded = LoadedModule::load(&module, 1, &mut atoms).expect("the module loads");
        let mut release = Release::new();
        release.add(loaded).expect("one module");
        Self { atoms, release }
    }

    /// Runs a workload to its end, in slices of `slice` reductions.
    pub fn run(&self, workload: &Workload, slice: u64) -> Cost {
        let name = self.atoms.lookup(workload.function).expect("the name");
        let arity = u8::try_from(workload.arguments.len()).expect("few arguments");
        let function = self
            .release
            .module(0)
            .and_then(|module| module.function(name, arity))
            .expect("the function");
        let mut process = Process::new(1, workload.limit);
        let arguments: Vec<Word> = workload
            .arguments
            .iter()
            .map(|value| Word::small_int(*value).expect("a small integer"))
            .collect();
        process
            .start(&self.release, 0, function, &arguments)
            .expect("starts");
        let slice = workload.collect_every.unwrap_or(slice);
        let mut reductions = 0;
        loop {
            if workload.collect_every.is_some() {
                process.request_collection();
            }
            let mut budget = Budget::new(slice);
            let outcome = process.run(&self.release, &self.atoms, &mut budget);
            reductions += slice - budget.left();
            match outcome {
                Outcome::Paused => {}
                Outcome::Returned(word) => {
                    if let Some(expected) = workload.expected {
                        assert!(
                            Word::small_int(expected) == Some(word),
                            "{} returned something else",
                            workload.name
                        );
                    }
                    return Cost {
                        reductions,
                        collections: process.collections(),
                        words: process.arena().used(),
                    };
                }
                other => panic!("{}: {other:?}", workload.name),
            }
        }
    }
}
