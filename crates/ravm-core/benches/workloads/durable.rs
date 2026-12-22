//! Workloads over a store: what persistence costs (contract 06). A turn
//! of a durable actor that is committed, a shard that recovers, and
//! actors that are dropped from memory and loaded again.
//!
//! The programs are the examples of durable actors
//! (`crates/ravm-host/examples/`) and one that only a measurement needs.
//! Nothing here depends on which store it is: `ravm-host` includes this
//! file for its benchmarks and its measurements over the SQLite file,
//! and `ravm-wasmtime`'s example `transcript` for the inputs of the
//! same workloads in a Durable Object (`-- measure`).
#![allow(dead_code)] // Each user takes a part of this.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Priority, Progress, Record, Shard};
use ravm_core::store::{MemoryStore, Store, rows};
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};

pub const DURABLE_COUNTER: &str = include_str!("../../../ravm-host/examples/durable_counter.rasm");
pub const IDLE_ACTORS: &str = include_str!("../../../ravm-host/examples/idle_actors.rasm");

/// What only a measurement needs.
pub const PERSIST: &str = "module persist abi 1

; Spawns persist:holder on State under Options, and returns.
func start/2 export locals 2 stack 5
    ATOM persist
    ATOM holder
    LOAD_LOCAL 0
    INT 0
    NIL
    CONS
    CONS
    LOAD_LOCAL 1
    SPAWN
    RETURN
end

; Holds State and counts the messages it takes: a turn that does
; nothing with what the actor holds.
func holder/2 export locals 2 stack 3
    ATOM infinity
    RECEIVE @none
    POP
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    INT 1
    ADD
    TAIL_CALL holder/2
none:
    NIL
    RETURN
end
";

/// Messages one holder takes, each in a transaction of its own.
pub const TURNS: u64 = 1_000;
/// Actors that are stored, dropped and loaded.
pub const ACTORS: usize = 1_000;
/// After how long an actor that waits is dropped, where it is.
const AFTER: u64 = 1_000;

/// Where a shard's rows are, which outlives the shard.
pub trait Place {
    /// A store that holds nothing: what was there is gone.
    fn fresh(&self) -> Box<dyn Store>;
    /// The store as the shard that was dropped last left it.
    fn again(&self) -> Box<dyn Store>;
}

/// The store in memory.
#[derive(Default)]
pub struct InMemory(RefCell<MemoryStore>);

impl Place for InMemory {
    fn fresh(&self) -> Box<dyn Store> {
        *self.0.borrow_mut() = MemoryStore::new();
        self.again()
    }

    fn again(&self) -> Box<dyn Store> {
        Box::new(self.0.borrow().clone())
    }
}

impl InMemory {
    /// The bytes of the keys and values of the rows of actors.
    pub fn actor_bytes(&self) -> usize {
        self.0
            .borrow()
            .rows()
            .iter()
            .filter(|(table, _, _)| rows::TABLES.contains(&table.as_str()))
            .map(|(_, key, value)| key.len() + value.len())
            .sum()
    }
}

/// What a durable actor holds besides its count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Nothing.
    Small,
    /// A list of 1,000 integers.
    List,
    /// A map of 1,000 records.
    Map,
    /// A binary of 64 KiB.
    Binary,
}

impl State {
    pub const ALL: [Self; 4] = [Self::Small, Self::List, Self::Map, Self::Binary];

    pub fn name(self) -> &'static str {
        match self {
            Self::Small => "nothing",
            Self::List => "a list of 1,000 integers",
            Self::Map => "a map of 1,000 records",
            Self::Binary => "a binary of 64 KiB",
        }
    }

    /// What the actor is given to hold.
    pub fn term(self) -> Term {
        let record = |n: i64| {
            Term::tuple(vec![
                Term::atom("user").expect("atom"),
                Term::Integer(n),
                Term::atom("active").expect("atom"),
            ])
            .expect("tuple")
        };
        match self {
            Self::Small => Term::Nil,
            Self::List => Term::list((0..1_000).map(|n| Term::Integer(n * 977)).collect()),
            Self::Map => {
                Term::map((0..1_000).map(|n| (Term::Integer(n), record(n))).collect()).expect("map")
            }
            Self::Binary => Term::binary(vec![7; 64 << 10]).expect("binary"),
        }
    }
}

/// What a run cost.
#[derive(Debug, Clone, Copy, Default)]
pub struct Cost {
    /// Reductions charged to turns in the time measured.
    pub reductions: u64,
    /// The time measured: what is set up first is not in it.
    pub time: Duration,
}

/// The programs, loaded.
pub struct Programs {
    atoms: AtomTable,
    release: Release,
}

impl Programs {
    pub fn new() -> Self {
        let mut atoms = AtomTable::default();
        let mut release = Release::new();
        for source in [DURABLE_COUNTER, IDLE_ACTORS, PERSIST] {
            let module = assemble(source, 1 << 20).expect("the programs assemble");
            let loaded = LoadedModule::load(&module, 1, &mut atoms).expect("the module loads");
            release.add(loaded).expect("a new name");
        }
        Self { atoms, release }
    }

    /// A shard that holds the programs, activated over `store`.
    pub fn shard(&self, config: Config, store: Box<dyn Store>) -> Shard {
        let mut shard = Shard::open(1, config, self.atoms.clone(), self.release.clone(), store)
            .expect("activates");
        shard.trace_slices(true);
        shard
    }
}

/// Runs the shard until nothing is runnable: the reductions of its
/// turns, and the actors that actors spawned.
fn settle(shard: &mut Shard) -> (u64, Vec<Id>) {
    let (mut spent, mut spawned) = (0, Vec::new());
    loop {
        let progress = shard.run();
        for record in shard.take_records() {
            match record {
                Record::Slice {
                    reductions, beyond, ..
                } => spent += reductions + beyond,
                Record::Spawned {
                    pid,
                    parent: Some(_),
                    ..
                } => spawned.push(pid),
                _ => {}
            }
        }
        match progress {
            Progress::More => {}
            Progress::Idle => return (spent, spawned),
            Progress::Stopped => panic!("the store failed"),
        }
    }
}

/// Starts `module:function` on `arguments` and runs to rest: the actors
/// it spawned.
fn start(shard: &mut Shard, module: &str, function: &str, arguments: &[Term]) -> Vec<Id> {
    let atom = |name| shard.atoms().lookup(name).expect("the name");
    let (module, function) = (atom(module), atom(function));
    shard
        .spawn(module, function, arguments, Priority::Normal)
        .expect("spawns");
    settle(shard).1
}

/// A shard with [`ACTORS`] durable actors that wait, all in memory.
fn sleepers(programs: &Programs, store: Box<dyn Store>) -> (Shard, Vec<Id>) {
    asleep(programs, store, ACTORS)
}

/// The same, with `actors` of them.
fn asleep(programs: &Programs, store: Box<dyn Store>, actors: usize) -> (Shard, Vec<Id>) {
    let config = Config {
        // All of them may be in memory, until they have waited.
        max_loaded: ACTORS,
        passivate_after: AFTER,
        ..Config::default()
    };
    let mut shard = programs.shard(config, store);
    let count = Term::Integer(i64::try_from(actors).expect("small"));
    let sleepers = start(&mut shard, "idle_actors", "main", &[count]);
    assert_eq!((sleepers.len(), shard.in_memory()), (actors, actors));
    (shard, sleepers)
}

/// What `bytes` says of the place when a shard with `actors` durable
/// actors that wait has been dropped: the size of a file.
pub fn file_of(
    programs: &Programs,
    place: &dyn Place,
    actors: usize,
    bytes: &dyn Fn() -> u64,
) -> u64 {
    let (shard, _) = asleep(programs, place.fresh(), actors);
    drop(shard);
    bytes()
}

/// Lets them wait until none is in memory. One call drops a bounded
/// number (contract 06 §8.3).
fn drop_all(shard: &mut Shard) {
    shard.advance(shard.now() + AFTER);
    while shard.in_memory() > 0 {
        assert_eq!(shard.run(), Progress::Idle);
    }
}

/// Sends each of them `poke` and runs to rest: one turn of each.
fn poke(shard: &mut Shard, sleepers: &[Id]) -> u64 {
    let poke = Term::atom("poke").expect("atom");
    for sleeper in sleepers {
        shard.send(*sleeper, &poke).expect("sent");
    }
    settle(shard).0
}

/// [`TURNS`] messages to an actor that holds `state`, each taken in,
/// run and committed before the next: with `durable`, the actor's
/// continuation is written at each.
pub fn turns(programs: &Programs, place: &dyn Place, state: State, durable: bool) -> Cost {
    turns_of(programs, place, state, durable, TURNS)
}

/// The same, with `turns` messages.
pub fn turns_of(
    programs: &Programs,
    place: &dyn Place,
    state: State,
    durable: bool,
    turns: u64,
) -> Cost {
    let mut shard = programs.shard(Config::default(), place.fresh());
    let flag = Term::atom(if durable { "true" } else { "false" }).expect("atom");
    let options = Term::map(vec![(Term::atom("durable").expect("atom"), flag)]).expect("map");
    let holder = start(&mut shard, "persist", "start", &[state.term(), options])[0];
    let message = Term::Integer(1);
    let mut reductions = 0;
    let begun = Instant::now();
    for _ in 0..turns {
        shard.send(holder, &message).expect("sent");
        reductions += settle(&mut shard).0;
    }
    let time = begun.elapsed();
    assert_eq!(shard.actors(), 1);
    Cost { reductions, time }
}

/// What `actors` durable actors that wait go through, for one who watches
/// the store: they are spawned, dropped from memory, each loaded by a
/// message, and recovered by a shard that is activated over their rows.
/// `step` is told which of these begins.
pub fn life(programs: &Programs, place: &dyn Place, actors: usize, step: &dyn Fn(&str)) {
    step("spawn");
    let (mut shard, sleepers) = asleep(programs, place.fresh(), actors);
    step("drop");
    drop_all(&mut shard);
    step("load");
    poke(&mut shard, &sleepers);
    drop(shard);
    step("recover");
    let mut shard = programs.shard(Config::default(), place.again());
    settle(&mut shard);
    assert!(!shard.is_recovering());
}

/// A shard is activated over the rows of [`ACTORS`] durable actors and
/// recovers.
pub fn recovery(programs: &Programs, place: &dyn Place) -> Cost {
    let (shard, _) = sleepers(programs, place.fresh());
    drop(shard);
    let begun = Instant::now();
    let mut shard = programs.shard(Config::default(), place.again());
    let reductions = settle(&mut shard).0;
    assert!(!shard.is_recovering());
    let time = begun.elapsed();
    assert_eq!(shard.actors(), ACTORS);
    Cost { reductions, time }
}

/// [`ACTORS`] durable actors that have waited are dropped from memory.
pub fn passivate(programs: &Programs, place: &dyn Place) -> Cost {
    let (mut shard, _) = sleepers(programs, place.fresh());
    let begun = Instant::now();
    drop_all(&mut shard);
    let time = begun.elapsed();
    assert_eq!(shard.actors(), ACTORS);
    Cost {
        reductions: 0,
        time,
    }
}

/// A message to each of [`ACTORS`] durable actors, which takes it in a
/// turn. With `passive` none of them is in memory, and each is loaded
/// for it; otherwise all are.
pub fn wake(programs: &Programs, place: &dyn Place, passive: bool) -> Cost {
    let (mut shard, sleepers) = sleepers(programs, place.fresh());
    if passive {
        drop_all(&mut shard);
    }
    let loaded = shard.moved().1;
    let begun = Instant::now();
    let reductions = poke(&mut shard, &sleepers);
    let time = begun.elapsed();
    let expected = if passive { ACTORS } else { 0 };
    assert_eq!(
        usize::try_from(shard.moved().1 - loaded).expect("small"),
        expected
    );
    Cost { reductions, time }
}

/// One thing that is measured as a regression.
pub struct DurableWorkload {
    pub name: &'static str,
    /// The kind of work it leans on.
    pub kind: &'static str,
    pub run: fn(&Programs, &dyn Place) -> Cost,
}

pub const DURABLE_WORKLOADS: [DurableWorkload; 6] = [
    DurableWorkload {
        name: "turn",
        kind: "a message to a durable actor, committed, 1,000 times",
        run: |programs, place| turns(programs, place, State::Small, true),
    },
    DurableWorkload {
        name: "state",
        kind: "the same, the actor holding a list of 1,000 integers",
        run: |programs, place| turns(programs, place, State::List, true),
    },
    DurableWorkload {
        name: "volatile",
        kind: "the same, of an actor that is not durable",
        run: |programs, place| turns(programs, place, State::List, false),
    },
    DurableWorkload {
        name: "recovery",
        kind: "a shard activated over 1,000 durable actors",
        run: recovery,
    },
    DurableWorkload {
        name: "passivate",
        kind: "1,000 durable actors dropped from memory",
        run: passivate,
    },
    DurableWorkload {
        name: "load",
        kind: "1,000 durable actors loaded, a turn of each",
        run: |programs, place| wake(programs, place, true),
    },
];

/// The fastest of the runs of `measure`, and at least one.
fn best(measure: Duration, run: &dyn Fn() -> Cost) -> Cost {
    let mut best = run();
    let begun = Instant::now();
    while begun.elapsed() < measure {
        let cost = run();
        if cost.time < best.time {
            best = cost;
        }
    }
    best
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

/// Prints what persistence costs over `place`, each number the fastest
/// of the runs of `measure`: the tables of `docs/ravm/calibration.md`
/// §11.
pub fn report(place: &dyn Place, measure: Duration) {
    let programs = Programs::new();
    println!(
        "| The actor holds | Reductions, volatile | durable | Time, volatile | durable | ns per reduction, volatile | durable | of what a durable turn adds |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|");
    for state in State::ALL {
        let volatile = best(measure, &|| turns(&programs, place, state, false));
        let durable = best(measure, &|| turns(&programs, place, state, true));
        let each = |cost: Cost| cost.time.as_secs_f64() * 1e9 / cost.reductions as f64;
        let added = (durable.time.as_secs_f64() - volatile.time.as_secs_f64()) * 1e9
            / (durable.reductions - volatile.reductions) as f64;
        println!(
            "| {} | {} | {} | {:.2} ms | {:.2} ms | {:.1} | {:.1} | {:.1} |",
            state.name(),
            volatile.reductions,
            durable.reductions,
            millis(volatile.time),
            millis(durable.time),
            each(volatile),
            each(durable),
            added
        );
    }
    println!();
    let recovery = best(measure, &|| recovery(&programs, place));
    let passivate = best(measure, &|| passivate(&programs, place));
    let awake = best(measure, &|| wake(&programs, place, false));
    let load = best(measure, &|| wake(&programs, place, true));
    let each = |time: Duration| time.as_secs_f64() * 1e6 / ACTORS as f64;
    println!("| Of {ACTORS} durable actors that wait | Time | For each actor |");
    println!("|---|---:|---:|");
    for (what, time) in [
        (
            "A shard activated over them, until it has recovered",
            recovery.time,
        ),
        ("All dropped from memory", passivate.time),
        ("A message to each and its turn, all in memory", awake.time),
        ("The same, none in memory: each is loaded first", load.time),
    ] {
        println!("| {what} | {:.2} ms | {:.2} µs |", millis(time), each(time));
    }
    println!();
    println!(
        "A turn of those actors is {} reductions; loading one adds {:.2} µs to it.",
        load.reductions / ACTORS as u64,
        each(load.time.saturating_sub(awake.time))
    );
}

/// Prints the bytes the rows of one durable actor come to, for each
/// thing it may hold, and of one of many that wait.
pub fn stored() {
    let programs = Programs::new();
    println!("| A durable actor that holds | Bytes of its rows |");
    println!("|---|---:|");
    for state in State::ALL {
        let place = InMemory::default();
        let mut shard = programs.shard(Config::default(), place.fresh());
        let options = Term::map(vec![(
            Term::atom("durable").expect("atom"),
            Term::atom("true").expect("atom"),
        )])
        .expect("map");
        start(&mut shard, "persist", "start", &[state.term(), options]);
        println!("| {} | {} |", state.name(), place.actor_bytes());
    }
    let place = InMemory::default();
    let (shard, _) = sleepers(&programs, place.fresh());
    drop(shard);
    println!(
        "| its number and a count (one of {ACTORS}) | {} |",
        place.actor_bytes() / ACTORS
    );
}
