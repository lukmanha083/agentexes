//! Workloads that need a shard: sending, spawning, turns that commit, and
//! many actors at once. The first two are the examples of
//! `examples/actors/`.

use std::time::{Duration, Instant};

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Priority, Progress, Record, Shard};
use ravm_format::rasm::assemble;
use ravm_format::term::Term;

pub const PING_PONG: &str = include_str!("../../examples/actors/ping_pong.rasm");
pub const FAN_OUT: &str = include_str!("../../examples/actors/fan_out.rasm");

/// What only a measurement needs.
pub const BENCH: &str = "module bench abi 1
const #{}

; N turns that do nothing but end: a receive that does not wait.
func turns/1 export locals 1 stack 2
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    INT 0
    RECEIVE @none
    POP
none:
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    NIL
    RETURN
end

; Sends Next every message it gets.
func node/1 export locals 1 stack 2
    LOAD_LOCAL 0
    ATOM infinity
    RECEIVE @none
    SEND
    LOAD_LOCAL 0
    TAIL_CALL node/1
none:
    POP
    NIL
    RETURN
end

; A ring of Nodes actors and this one. Tokens numbers go round it, each
; Laps times and once more; ends with {laps, Laps}.
func ring/3 export locals 5 stack 5
    SELF
    STORE_LOCAL 3               ; where this one sends: the last node made
    LOAD_LOCAL 0
    STORE_LOCAL 4
build:
    LOAD_LOCAL 4
    INT 0
    EQ
    JUMP_IF_TRUE @inject
    ATOM bench
    ATOM node
    LOAD_LOCAL 3
    NIL
    CONS
    CONST 0
    SPAWN
    STORE_LOCAL 3
    LOAD_LOCAL 4
    INT 1
    SUB
    STORE_LOCAL 4
    JUMP @build
inject:
    LOAD_LOCAL 1
    STORE_LOCAL 4
tokens:
    LOAD_LOCAL 4
    INT 0
    EQ
    JUMP_IF_TRUE @wait
    LOAD_LOCAL 3
    LOAD_LOCAL 2
    SEND
    LOAD_LOCAL 4
    INT 1
    SUB
    STORE_LOCAL 4
    JUMP @tokens
wait:
    LOAD_LOCAL 1
    STORE_LOCAL 4               ; tokens still on their way
again:
    LOAD_LOCAL 4
    INT 0
    EQ
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @done
    DUP
    INT 0
    EQ
    JUMP_IF_TRUE @home
    INT 1
    SUB
    LOAD_LOCAL 3
    SWAP
    SEND
    JUMP @again
home:
    POP
    LOAD_LOCAL 4
    INT 1
    SUB
    STORE_LOCAL 4
    JUMP @again
done:
    ATOM laps
    LOAD_LOCAL 2
    MAKE_TUPLE 2
    RAISE exit
end

; Monitors Target N times, then waits.
func watch/2 export locals 2 stack 2
loop:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @wait
    LOAD_LOCAL 0
    MONITOR
    POP
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
wait:
    ATOM infinity
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end

; Spawns N linked actors that wait, then waits.
func brood/1 export locals 1 stack 4
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @wait
    ATOM bench
    ATOM once
    NIL
    CONST 0
    SPAWN_LINK
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
wait:
    ATOM infinity
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end

; Never ends its turn.
func spin/0 export locals 0 stack 1
on:
    JUMP @on
end

; Ends when a message comes.
func once/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end
";

pub struct ActorWorkload {
    pub name: &'static str,
    /// The kind of work it leans on.
    pub kind: &'static str,
    module: &'static str,
    function: &'static str,
    arguments: &'static [i64],
}

pub const ACTOR_WORKLOADS: [ActorWorkload; 4] = [
    ActorWorkload {
        name: "send",
        kind: "a call and its answer, 20,000 times",
        module: "ping_pong",
        function: "ping",
        arguments: &[20_000],
    },
    ActorWorkload {
        name: "spawn",
        kind: "5,000 linked actors, each sending one result",
        module: "fan_out",
        function: "fan_out",
        arguments: &[5_000],
    },
    ActorWorkload {
        name: "commit",
        kind: "100,000 turns that do nothing",
        module: "bench",
        function: "turns",
        arguments: &[100_000],
    },
    ActorWorkload {
        name: "busy",
        kind: "a ring of 1,000 actors, 50 messages going round",
        module: "bench",
        function: "ring",
        arguments: &[1_000, 50, 4],
    },
];

/// What a run in a shard cost.
#[derive(Debug, Clone, Copy, Default)]
pub struct ActorCost {
    /// Reductions charged to turns: the slices and what went beyond them.
    pub reductions: u64,
    /// Actor slices.
    pub slices: u64,
    /// Actors that began.
    pub actors: u64,
    /// The time the shard ran, without setting it up.
    pub time: Duration,
}

/// The examples and the measuring programs, loaded.
pub struct World {
    atoms: AtomTable,
    release: Release,
}

impl World {
    pub fn new() -> Self {
        let mut atoms = AtomTable::default();
        let mut release = Release::new();
        for source in [PING_PONG, FAN_OUT, BENCH] {
            let module = assemble(source, 1 << 20).expect("the programs assemble");
            let loaded = LoadedModule::load(&module, 1, &mut atoms).expect("the module loads");
            release.add(loaded).expect("a new name");
        }
        Self { atoms, release }
    }

    /// A shard that holds the programs.
    pub fn shard(&self, config: Config) -> Shard {
        Shard::new(1, config, self.atoms.clone(), self.release.clone())
    }

    /// Runs a workload until nothing is runnable.
    pub fn run(&self, workload: &ActorWorkload) -> ActorCost {
        let mut shard = self.shard(Config::default());
        shard.trace_slices(true);
        let module = shard.atoms().lookup(workload.module).expect("the module");
        let function = shard.atoms().lookup(workload.function).expect("the name");
        let arguments: Vec<Term> = workload
            .arguments
            .iter()
            .map(|value| Term::Integer(*value))
            .collect();
        let begun = Instant::now();
        let root = shard
            .spawn(module, function, &arguments, Priority::Normal)
            .expect("spawns");
        let mut cost = ActorCost::default();
        let mut ended = false;
        loop {
            let progress = shard.run();
            for record in shard.take_records() {
                match record {
                    Record::Slice {
                        reductions, beyond, ..
                    } => {
                        cost.reductions += reductions + beyond;
                        cost.slices += 1;
                    }
                    Record::Spawned { .. } => cost.actors += 1,
                    Record::Exited { pid, exit, .. } => {
                        // The root returns or raises `exit`; nobody fails.
                        assert!(exit.committed(), "{}: {pid:?} {exit:?}", workload.name);
                        ended |= pid == root;
                    }
                }
            }
            if progress == Progress::Idle {
                break;
            }
        }
        cost.time = begun.elapsed();
        assert!(ended, "{} did not end", workload.name);
        cost
    }
}
