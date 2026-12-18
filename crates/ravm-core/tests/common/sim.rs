//! Deterministic simulation of a shard (specification §9.7, §15.2).
//!
//! A seed gives a configuration and an **event log**: what a host does to
//! a shard, in order. Replaying a log gives the **commit sequence**: every
//! actor that began or ended, with how it ended, every actor slice with
//! the reductions it spent, and what each event came to, as bytes. The
//! same log must give the same bytes on every run, natively and in Wasm.
//!
//! The log injects faults: an actor is killed, or asked to collect,
//! between any two shard slices, which with a slice of one reduction is at
//! any reduction; and the configuration is drawn so that turns run into
//! their ceiling, mailboxes fill and memory runs out.
//!
//! This file is used by `tests/simulation.rs` and by
//! `examples/simulate.rs`, and has no other file of the tests in it. The
//! fault-injection suite of `ravm-std` uses its replay over a world of its
//! own (`crates/ravm-std/tests/common/tree.rs`).
#![allow(dead_code)] // Each user takes a part of this.

use std::collections::BTreeSet;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::Class;
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, SendError, Shard, SpawnError};
use ravm_core::store::MemoryStore;
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::{Id, Term};

pub const SHARD: u32 = 1;

/// The actors of the simulated world.
pub const WORLD: &str = r"
module w abi 1
const #{}
const #{priority => high}
const #{durable => true}

; Spawns w:Function on Arguments as a durable actor, and returns.
func durable/2 export locals 2 stack 4
    ATOM w
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CONST 2
    SPAWN
    RETURN
end

; Takes messages for ever.
func sink/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    POP
none:
    TAIL_CALL sink/0
end

; Takes {From, X} and sends X to From, for ever. Anything else ends it.
func echo/0 export locals 1 stack 2
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 0
    LOAD_LOCAL 0
    GET_ELEMENT 0
    LOAD_LOCAL 0
    GET_ELEMENT 1
    SEND
none:
    TAIL_CALL echo/0
end

; Takes N messages, then returns.
func hold/1 export locals 1 stack 2
    LOAD_LOCAL 0
    INT 0
    LE
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @none
    POP
none:
    LOAD_LOCAL 0
    INT 1
    SUB
    TAIL_CALL hold/1
done:
    NIL
    RETURN
end

; Ends with the message that comes within Ms, or with `timeout`.
func timer/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RECEIVE @late
    RAISE exit
late:
    ATOM timeout
    RAISE exit
end

; Links with Pid and ends with the message that comes.
func linker/1 export locals 1 stack 1
    LOAD_LOCAL 0
    LINK
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Traps exits, links with Pid, and takes two messages.
func trapper/1 export locals 1 stack 1
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    LINK
    INT 2
    TAIL_CALL hold/1
end

; Monitors Pid and ends with its 'DOWN'.
func watcher/1 export locals 1 stack 2
    LOAD_LOCAL 0
    MONITOR
    ATOM infinity
    RECEIVE_REF @none
    RAISE exit
none:
    NIL
    RETURN
end

; Counts down from N; returns if N is even, ends with `boom` if not.
func worker/1 export locals 2 stack 2
    LOAD_LOCAL 0
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 1
    INT 0
    LE
    JUMP_IF_TRUE @done
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
done:
    LOAD_LOCAL 0
    INT 2
    REM
    INT 0
    EQ
    JUMP_IF_TRUE @ok
    ATOM boom
    RAISE exit
ok:
    NIL
    RETURN
end

; Spawns a linked worker, a monitored one and a sink, and takes two
; messages.
func parent/1 export locals 1 stack 5
    ATOM w
    ATOM worker
    LOAD_LOCAL 0
    NIL
    CONS
    CONST 0
    SPAWN_LINK
    POP
    ATOM w
    ATOM worker
    LOAD_LOCAL 0
    INT 1
    ADD
    NIL
    CONS
    CONST 0
    SPAWN_MONITOR
    POP
    ATOM w
    ATOM sink
    NIL
    CONST 1
    SPAWN
    POP
    INT 2
    TAIL_CALL hold/1
end

; Gives itself Name and ends with the message that comes.
func namer/1 export locals 1 stack 2
    LOAD_LOCAL 0
    SELF
    REGISTER
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Sends Message to Name and ends with what the name is.
func caller/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    LOAD_LOCAL 0
    WHEREIS
    RAISE exit
end

; Takes Name away.
func unnamer/1 export locals 1 stack 1
    LOAD_LOCAL 0
    UNREGISTER
    NIL
    RETURN
end

; Never ends its turn.
func spinner/0 export locals 0 stack 1
on:
    JUMP @on
end

; Builds a list of N elements and ends with its length.
func grower/1 export locals 2 stack 2
    NIL
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 0
    INT 0
    LE
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CONS
    STORE_LOCAL 1
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    LOAD_LOCAL 1
    LENGTH
    RAISE exit
end

; Throws X, which nothing catches.
func thrower/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RAISE throw
end

; Sends Pid an exit signal with Reason.
func killer/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    EXIT_SIGNAL
    NIL
    RETURN
end

; A chain of N linked actors below this one, each waiting for a message.
func chain/1 export locals 1 stack 5
    LOAD_LOCAL 0
    INT 0
    LE
    JUMP_IF_TRUE @wait
    ATOM w
    ATOM chain
    LOAD_LOCAL 0
    INT 1
    SUB
    NIL
    CONS
    CONST 0
    SPAWN_LINK
    POP
wait:
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Sends Pid the messages {Self, N} down to {Self, 1}, then takes one.
func relay/2 export locals 2 stack 3
loop:
    LOAD_LOCAL 1
    INT 0
    LE
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    SELF
    LOAD_LOCAL 1
    MAKE_TUPLE 2
    SEND
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
done:
    INT 1
    TAIL_CALL hold/1
end

; Makes and removes a link and a monitor, and waits a little.
func fickle/1 export locals 1 stack 2
    LOAD_LOCAL 0
    LINK
    YIELD
    LOAD_LOCAL 0
    UNLINK
    LOAD_LOCAL 0
    MONITOR
    DEMONITOR
    MAKE_REF
    POP
    INT 5
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end

; Programs whose result does not depend on the schedule.

; Sends Parent the square of I.
func square/2 export locals 2 stack 3
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    LOAD_LOCAL 1
    MUL
    SEND
    NIL
    RETURN
end

; Spawns a square/2 for each of N down to 1 and ends with the sum of what
; they send.
func sum/1 export locals 3 stack 6
    LOAD_LOCAL 0
    STORE_LOCAL 1
spawn:
    LOAD_LOCAL 1
    INT 0
    LE
    JUMP_IF_TRUE @collect
    ATOM w
    ATOM square
    SELF
    LOAD_LOCAL 1
    NIL
    CONS
    CONS
    CONST 0
    SPAWN
    POP
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @spawn
collect:
    INT 0
    STORE_LOCAL 2
    LOAD_LOCAL 0
    STORE_LOCAL 1
next:
    LOAD_LOCAL 1
    INT 0
    LE
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @done
    LOAD_LOCAL 2
    ADD
    STORE_LOCAL 2
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @next
done:
    LOAD_LOCAL 2
    RAISE exit
end

; Traps exits and starts a worker that fails again each time it has
; failed, K times; ends with {restarts, K}.
func keeper/1 export locals 2 stack 5
    ATOM true
    SET_TRAP_EXIT
    INT 0
    STORE_LOCAL 1
again:
    LOAD_LOCAL 1
    LOAD_LOCAL 0
    GE
    JUMP_IF_TRUE @done
    ATOM w
    ATOM worker
    INT 1
    NIL
    CONS
    CONST 0
    SPAWN_LINK
    POP
    ATOM infinity
    RECEIVE @done
    GET_ELEMENT 2
    POP
    LOAD_LOCAL 1
    INT 1
    ADD
    STORE_LOCAL 1
    JUMP @again
done:
    ATOM restarts
    LOAD_LOCAL 1
    MAKE_TUPLE 2
    RAISE exit
end

; Spawns an echo and sends it N, then what comes back less one, down to
; nothing; ends with {pong, 0}.
func pingpong/1 export locals 2 stack 5
    ATOM w
    ATOM echo
    NIL
    CONST 0
    SPAWN
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 0
    INT 0
    LE
    JUMP_IF_TRUE @done
    LOAD_LOCAL 1
    SELF
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    SEND
    ATOM infinity
    RECEIVE @done
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    ATOM pong
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    RAISE exit
end

; For the test that a turn that does not commit leaves no trace.

; Traps exits and ends with the first message that comes.
func first/0 export locals 0 stack 1
    ATOM true
    SET_TRAP_EXIT
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Links with Observer in a first turn. In a second it does what a turn can
; do that others can see, works for a while, and waits: it spawns, sends,
; gives Third a name, signals, and removes its link. (A monitor and
; `trap_exit` are there too; what they leave is gone with the actor in any
; case.)
func busy/2 export locals 2 stack 5
    LOAD_LOCAL 0
    LINK
    INT 0
    RECEIVE @go
    POP
go:
    ATOM w
    ATOM sink
    NIL
    CONST 0
    SPAWN
    POP
    ATOM w
    ATOM sink
    NIL
    CONST 0
    SPAWN_LINK
    POP
    ATOM w
    ATOM sink
    NIL
    CONST 0
    SPAWN_MONITOR
    POP
    LOAD_LOCAL 0
    ATOM hello
    SEND
    ATOM busy
    LOAD_LOCAL 1
    REGISTER
    LOAD_LOCAL 0
    MONITOR
    POP
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    ATOM leak
    EXIT_SIGNAL
    LOAD_LOCAL 0
    UNLINK
    INT 40
    CALL worker/1
    POP
    ATOM infinity
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end
";

/// The world, assembled and loaded.
pub fn world() -> (AtomTable, Release) {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let module = assemble(WORLD, DEFAULT_MAX_MODULE_BYTES)
        .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind));
    let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
    release.add(loaded).expect("a new name");
    (atoms, release)
}

/// A shard that holds the world.
pub fn shard(config: Config) -> Shard {
    let (atoms, release) = world();
    Shard::new(SHARD, config, atoms, release)
}

/// The same, activated over `store`.
pub fn shard_over(config: Config, store: &MemoryStore) -> Shard {
    let (atoms, release) = world();
    Shard::open(SHARD, config, atoms, release, Box::new(store.clone())).expect("activates")
}

/// Spawns `w:function` on `arguments` from outside.
pub fn spawn(shard: &mut Shard, function: &str, arguments: &[Term]) -> Result<Id, SpawnError> {
    let module = shard.atoms().lookup("w").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard.spawn(module, function, arguments, Priority::Normal)
}

/// Numbers from a seed, the same on every platform (SplitMix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `bound`, which is not 0.
    pub fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    pub fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[usize::try_from(self.below(of.len() as u64)).expect("an index")]
    }
}

/// What a host does to a shard.
#[derive(Debug, Clone)]
pub enum Event {
    /// Spawn `w:function` on the arguments.
    Spawn(&'static str, Vec<Term>),
    /// Send a message to the actor with this serial.
    Send(u64, Term),
    /// Kill the actor with this serial.
    Kill(u64),
    /// Ask the actor with this serial to collect.
    Collect(u64),
    /// Give the actor with this serial a name.
    Register(&'static str, u64),
    /// Let this much time pass.
    Advance(u64),
    /// Run this many shard slices.
    Run(u32),
}

/// A configuration and what is done to a shard that has it.
#[derive(Debug, Clone)]
pub struct Log {
    pub config: Config,
    pub events: Vec<Event>,
}

/// The serials events are about: those of the first actors of a run, so
/// that an event often finds one, also one that an actor spawned.
const SERIALS: u64 = 24;
const NAMES: [&str; 3] = ["door", "window", "gate"];

/// What an argument of a function of the world is.
#[derive(Clone, Copy)]
enum Arg {
    Pid,
    Count,
    /// A count that is too much for a small actor.
    Large,
    Time,
    Name,
    Any,
}

/// The functions a log spawns, with their arguments.
const FUNCTIONS: [(&str, &[Arg]); 21] = [
    ("sink", &[]),
    ("echo", &[]),
    ("hold", &[Arg::Count]),
    ("timer", &[Arg::Time]),
    ("linker", &[Arg::Pid]),
    ("trapper", &[Arg::Pid]),
    ("watcher", &[Arg::Pid]),
    ("worker", &[Arg::Count]),
    ("parent", &[Arg::Count]),
    ("namer", &[Arg::Name]),
    ("caller", &[Arg::Name, Arg::Any]),
    ("unnamer", &[Arg::Name]),
    ("spinner", &[]),
    ("grower", &[Arg::Large]),
    ("thrower", &[Arg::Any]),
    ("killer", &[Arg::Pid, Arg::Any]),
    ("chain", &[Arg::Count]),
    ("relay", &[Arg::Pid, Arg::Count]),
    ("fickle", &[Arg::Pid]),
    ("sum", &[Arg::Count]),
    ("keeper", &[Arg::Count]),
];

fn pid(serial: u64) -> Id {
    Id::new(SHARD, serial).expect("a serial")
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

fn any(rng: &mut Rng) -> Term {
    match rng.below(8) {
        0 => atom("kill"),
        1 => atom("normal"),
        2 => atom(rng.pick(&["boom", "hello", "stop"])),
        3 => Term::Integer(rng.below(100).cast_signed() - 50),
        4 => Term::tuple(vec![Term::Pid(pid(1 + rng.below(SERIALS))), atom("ping")])
            .expect("a tuple"),
        5 => Term::list(
            (0..rng.below(6))
                .map(|n| Term::Integer(n.cast_signed()))
                .collect(),
        ),
        6 => Term::binary(vec![7; usize::try_from(rng.below(200)).expect("a length")])
            .expect("a binary"),
        _ => Term::Pid(pid(1 + rng.below(SERIALS))),
    }
}

fn argument(rng: &mut Rng, arg: Arg) -> Term {
    match arg {
        Arg::Pid => Term::Pid(pid(1 + rng.below(SERIALS))),
        Arg::Count => Term::Integer(rng.below(40).cast_signed()),
        Arg::Large => Term::Integer(rng.below(3_000).cast_signed()),
        Arg::Time => Term::Integer(rng.below(60).cast_signed()),
        Arg::Name => atom(rng.pick(&NAMES)),
        Arg::Any => any(rng),
    }
}

/// The log of `seed`.
pub fn generate(seed: u64) -> Log {
    log(seed, false)
}

/// The log of `seed` with two in five of its spawns made durable: an
/// actor of the world spawns them, since one from outside is volatile.
/// Which they are is drawn apart from the rest, so that the events are
/// otherwise those of [`generate`].
pub fn generate_durable(seed: u64) -> Log {
    log(seed, true)
}

fn log(seed: u64, durable: bool) -> Log {
    let mut rng = Rng::new(seed);
    let mut kept = Rng::new(seed ^ 0x6475_7261_626c_6521);
    let config = Config {
        actor_slice: rng.pick(&[1, 3, 17, 100, 2_000]),
        shard_slice: rng.pick(&[1, 50, 1_000, 150_000]),
        max_actors: rng.pick(&[6, 40, 1_024]),
        actor_words: rng.pick(&[512, 4_096, 1 << 15]),
        max_turn_reductions: rng.pick(&[150, 4_000, 100_000]),
        max_message_bytes: rng.pick(&[48, 1 << 20]),
        max_mailbox_messages: rng.pick(&[2, 16, 10_000]),
        max_mailbox_bytes: rng.pick(&[256, 8 << 20]),
        max_turn_messages: rng.pick(&[3, 100_000]),
        max_turn_message_bytes: rng.pick(&[128, 8 << 20]),
        max_monitors: rng.pick(&[1, 4, 10_000]),
        max_state_bytes: rng.pick(&[96, 8 << 20]),
        load_bytes: 64,
        // What is dropped from memory and when cannot be seen (contract
        // 06 §8.3), so these are not drawn: a log is what it was before
        // there were any. They follow the seed all the same: no actor
        // kept that waits, a few, or all of them; dropped at once, after
        // a while, or never.
        max_loaded: [0, 3, usize::MAX][(seed % 3) as usize],
        passivate_after: [0, 40, u64::MAX][(seed / 3 % 3) as usize],
    };
    let count = 20 + rng.below(100);
    let events = (0..count)
        .map(|_| match rng.below(100) {
            0..30 => {
                let (function, arguments) = rng.pick(&FUNCTIONS);
                let arguments: Vec<Term> = arguments
                    .iter()
                    .map(|arg| argument(&mut rng, *arg))
                    .collect();
                if durable && kept.below(5) < 2 {
                    Event::Spawn("durable", vec![atom(function), Term::list(arguments)])
                } else {
                    Event::Spawn(function, arguments)
                }
            }
            30..55 => Event::Send(1 + rng.below(SERIALS), any(&mut rng)),
            55..80 => Event::Run(1 + u32::try_from(rng.below(20)).expect("a count")),
            80..88 => Event::Advance(rng.below(40)),
            88..93 => Event::Kill(1 + rng.below(SERIALS)),
            93..97 => Event::Collect(1 + rng.below(SERIALS)),
            _ => Event::Register(rng.pick(&NAMES), 1 + rng.below(SERIALS)),
        })
        .collect();
    Log { config, events }
}

/// Shard slices a replay runs after its last event, at most.
const SETTLE: usize = 20_000;

/// A replay: the shard, and the commit sequence so far.
pub struct Replay {
    pub shard: Shard,
    pub sequence: Vec<u8>,
    /// How many actors ended in each way: `normal`, the three classes of
    /// an exception, `heap_limit`, `turn_limit`, `mailbox_full`,
    /// `name_conflict`, and by a signal.
    pub ends: [u64; 10],
    /// The actors that ended, in order, with the reason of an exception
    /// or a signal. Whoever reads them may take them away.
    pub exits: Vec<(Id, Option<Term>)>,
    /// The shard's store, if it has one.
    pub store: Option<MemoryStore>,
    pub spawned: BTreeSet<Id>,
    exited: BTreeSet<Id>,
}

impl Replay {
    /// A replay over a new store. After every step what the store holds is
    /// compared with the shard.
    pub fn new(config: Config) -> Self {
        let store = MemoryStore::new();
        Self::over(shard_over(config, &store), store)
    }

    /// A replay of what is done to `shard`, which holds any world and was
    /// activated over `store`.
    pub fn over(shard: Shard, store: MemoryStore) -> Self {
        let mut replay = Self::bare(shard);
        replay.store = Some(store);
        replay
    }

    /// A replay of the next life of a shard, activated over the `store`
    /// an earlier life left. The actors it knows are those of the rows:
    /// the durable ones, and the lost volatile ones that a recovery ends.
    pub fn recovering(shard: Shard, store: MemoryStore) -> Self {
        let known: BTreeSet<Id> = store
            .rows()
            .into_iter()
            .filter(|(table, _, _)| table == "actor" || table == "volatile")
            .filter_map(|(_, key, _)| {
                ravm_core::store::rows::split(&key).map(|(serial, _)| pid(serial))
            })
            .collect();
        let mut replay = Self::over(shard, store);
        replay.spawned = known;
        replay
    }

    /// The same, of a shard without a store.
    pub fn bare(mut shard: Shard) -> Self {
        shard.trace_slices(true);
        Self {
            shard,
            store: None,
            sequence: Vec::new(),
            ends: [0; 10],
            exits: Vec::new(),
            spawned: BTreeSet::new(),
            exited: BTreeSet::new(),
        }
    }

    fn number(&mut self, value: u64) {
        self.sequence.extend_from_slice(&value.to_le_bytes());
    }

    fn term(&mut self, term: &Term) {
        let bytes = encode_document(term, Context::Storage, usize::MAX).expect("encodes");
        self.number(bytes.len() as u64);
        self.sequence.extend_from_slice(&bytes);
    }

    /// Adds what the shard has recorded to the sequence, and checks that
    /// the shard agrees with itself and with what it has recorded.
    fn record(&mut self) {
        for record in self.shard.take_records() {
            match record {
                Record::Spawned {
                    pid,
                    parent,
                    priority,
                    durable,
                } => {
                    assert!(self.spawned.insert(pid), "{pid:?} began twice");
                    self.sequence.push(1);
                    self.number(pid.serial.get());
                    self.number(parent.map_or(0, |parent| parent.serial.get()));
                    self.sequence.extend([priority as u8, u8::from(durable)]);
                }
                Record::Exited { pid, exit, remains } => {
                    assert!(self.spawned.contains(&pid), "{pid:?} ended and never began");
                    assert!(self.exited.insert(pid), "{pid:?} ended twice");
                    self.sequence.push(2);
                    self.number(pid.serial.get());
                    let kind = match &exit {
                        Exit::Normal => 0,
                        Exit::Raised { class, .. } => match class {
                            Class::Error => 1,
                            Class::Exit => 2,
                            Class::Throw => 3,
                        },
                        Exit::HeapLimit => 4,
                        Exit::TurnLimit => 5,
                        Exit::MailboxFull => 6,
                        Exit::NameConflict => 7,
                        Exit::Signal(_) => 8,
                        Exit::SystemLimit => 9,
                        // The world is valid code that uses what exists.
                        Exit::Unsupported(_) | Exit::Fault(_) => {
                            panic!("{pid:?} ended with {exit:?}")
                        }
                    };
                    self.sequence.push(kind);
                    self.ends[usize::from(kind)] += 1;
                    let reason = match &exit {
                        Exit::Raised { reason, .. } => Some(
                            remains
                                .arena()
                                .export(*reason, self.shard.atoms())
                                .expect("a reason is a term"),
                        ),
                        Exit::Signal(reason) => Some(reason.term().expect("a reason is a term")),
                        _ => None,
                    };
                    if let Some(term) = &reason {
                        self.term(term);
                    }
                    self.exits.push((pid, reason));
                }
                Record::Slice {
                    pid,
                    reductions,
                    beyond,
                } => {
                    self.sequence.push(3);
                    self.number(pid.serial.get());
                    self.number(reductions);
                    self.number(beyond);
                }
            }
        }
        // A shard that has stopped is to be dropped: nothing of it holds.
        if self.shard.stopped().is_some() {
            return;
        }
        if let Err(what) = self.shard.check() {
            panic!("the shard does not agree with itself: {what}");
        }
        if let Err(what) = self.shard.check_stored() {
            panic!("the store does not hold the shard: {what}");
        }
        // While the last turn of an actor commits, the records of what it
        // did are kept back, and so is that of its exit. While a recovery
        // is under way, not every actor is in memory.
        if !self.shard.is_settled() || self.shard.is_recovering() {
            return;
        }
        // The actors are those that began and did not end: as many, and
        // each of them is there.
        assert_eq!(
            self.shard.actors(),
            self.spawned.len() - self.exited.len(),
            "the actors are not as many as began and did not end"
        );
        for pid in self.spawned.difference(&self.exited) {
            assert!(
                self.shard.mailbox(*pid).is_some(),
                "{pid:?} is gone and did not end"
            );
        }
    }

    /// The actors that began and have not ended, in the order of their
    /// serials.
    pub fn alive(&self) -> impl Iterator<Item = Id> + '_ {
        self.spawned.difference(&self.exited).copied()
    }

    /// Spawns `module:function` on `arguments` from outside, as an event.
    pub fn spawn(&mut self, module: &str, function: &str, arguments: &[Term]) -> Id {
        let atom = |name| {
            self.shard
                .atoms()
                .lookup(name)
                .expect("an atom of the world")
        };
        let (module, function) = (atom(module), atom(function));
        let pid = self
            .shard
            .spawn(module, function, arguments, Priority::Normal)
            .expect("spawns");
        self.sequence.push(0);
        self.number(pid.serial.get());
        self.record();
        pid
    }

    /// Does `event` to the shard.
    pub fn apply(&mut self, event: &Event) {
        let came_to = match event {
            Event::Spawn(function, arguments) => {
                match spawn(&mut self.shard, function, arguments) {
                    Ok(pid) => pid.serial.get(),
                    Err(SpawnError::Undefined) => panic!("the world has no {function}"),
                    Err(SpawnError::BadArg) => u64::MAX,
                    Err(SpawnError::SystemLimit) => u64::MAX - 1,
                    Err(SpawnError::Stopped) => u64::MAX - 2,
                }
            }
            Event::Send(serial, message) => match self.shard.send(pid(*serial), message) {
                Ok(()) => 0,
                Err(SendError::SystemLimit) => 1,
                Err(SendError::MailboxFull) => 2,
                Err(SendError::NoActor) => 3,
                Err(SendError::Stopped) => 4,
            },
            Event::Kill(serial) => u64::from(self.shard.kill(pid(*serial))),
            Event::Collect(serial) => u64::from(self.shard.request_collection(pid(*serial))),
            Event::Register(name, serial) => u64::from(self.shard.register(name, pid(*serial))),
            Event::Advance(by) => {
                let now = self.shard.now() + by;
                self.shard.advance(now) as u64
            }
            Event::Run(slices) => {
                let mut ran = 0;
                for _ in 0..*slices {
                    ran += 1;
                    let progress = self.shard.run();
                    self.record();
                    if progress != Progress::More {
                        break;
                    }
                }
                ran
            }
        };
        self.sequence.push(0);
        self.number(came_to);
        self.record();
    }

    /// Runs until nothing is runnable and no timeout is left, or
    /// [`SETTLE`] shard slices have been run. Returns whether it came to
    /// rest.
    pub fn settle(&mut self) -> bool {
        for _ in 0..SETTLE {
            let progress = self.shard.run();
            self.record();
            match progress {
                Progress::More => continue,
                Progress::Stopped => return false,
                Progress::Idle => {}
            }
            let Some(time) = self.shard.next_timer() else {
                return true;
            };
            self.shard.advance(time);
            self.record();
        }
        false
    }
}

/// Replays `log` to its end, over a store.
pub fn run(log: &Log) -> Replay {
    finish(Replay::new(log.config), log)
}

/// Replays `log` to its end with a shard that has no store.
pub fn run_bare(log: &Log) -> Replay {
    run_in(shard(log.config), log)
}

/// Replays `log` to its end with `shard`, over whatever store it has.
pub fn run_in(shard: Shard, log: &Log) -> Replay {
    finish(Replay::bare(shard), log)
}

fn finish(mut replay: Replay, log: &Log) -> Replay {
    for event in &log.events {
        replay.apply(event);
    }
    let rested = replay.settle();
    // What is left: whether it came to rest, the actors, and the time.
    replay.sequence.push(u8::from(rested));
    let (actors, now) = (replay.shard.actors() as u64, replay.shard.now());
    replay.number(actors);
    replay.number(now);
    replay
}

/// Replays `log` and gives its commit sequence.
pub fn replay(log: &Log) -> Vec<u8> {
    run(log).sequence
}

/// A short name for a commit sequence (FNV-1a, 64 bits).
pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}
