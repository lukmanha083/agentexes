//! Fault injection over supervision trees (specification §15, the exit
//! criterion of M4).
//!
//! A seed gives a tree (every strategy and restart type, supervisors
//! under supervisors) and what is done to it: actors are killed from
//! outside, servers are told to fail or to stop, time passes, the tree is
//! told to shut down, between any two shard slices. After each round the
//! shard is run until nothing is left to do, and the tree is asked what
//! it is. Then, at rest:
//!
//! - **The tree is one its specifications allow, or it is gone.** A
//!   `permanent` child has an actor; a `transient` one has one or rests;
//!   a `temporary` one has one or has left; and the children are in their
//!   order.
//! - **No orphan.** The actors of the shard are those of the tree and the
//!   one that started it, and no other. When the tree is gone, none is
//!   left.
//! - **No child started twice.** No actor is two children, and so, by
//!   the line above, no child is two actors.
//!
//! These rules do not say whom a fault should have started again, or
//! whether a supervisor was right to give up: a run of many faults has no
//! simple answer to that. `tests/supervision.rs` asks it of one fault at
//! a time, and the cases of `tests/suite/supervisor.rasm` of the
//! intensity and of how children are stopped. Most faults of a seed's run
//! find the tree at rest; the tests that kill an actor at every point of
//! a start, a restart and a shutdown are in `tests/supervision.rs` too.
//!
//! What is done is replayed by the replay of `ravm-core`'s simulation, so
//! a seed has a commit sequence, which must be the same on every run,
//! natively and in Wasm (`examples/supervise.rs`).
//!
//! A seed has a second run, **with lives** (`run_lives`): some of the
//! servers of its tree are durable actors, the shard drops actors that
//! wait from its memory, and among the faults the process is lost and
//! the store fails (contract 06 §6.4). The supervisors are volatile, so a
//! loss takes the tree with it, and one more rule holds: **a tree that
//! is lost leaves nothing.** Every durable child ends with the
//! supervisor it was linked with (06 §7.2), and when the shard has
//! recovered no actor is left. The tree is started again then, and the
//! rules above hold of it as of the first.
//!
//! This file is used by `tests/supervision.rs` and by
//! `examples/supervise.rs`.
#![allow(dead_code)] // Each user takes a part of this.

#[path = "../../../ravm-core/tests/common/sim.rs"]
pub mod sim;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Shard};
use ravm_core::store::MemoryStore;
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};
use sim::{Event, Replay, Rng, SHARD};

const TREE: &str = include_str!("tree.rasm");

pub const STRATEGIES: [&str; 3] = ["one_for_one", "one_for_all", "rest_for_one"];
pub const RESTARTS: [&str; 3] = ["permanent", "transient", "temporary"];

/// What a child is.
#[derive(Debug, Clone)]
pub enum Kind {
    /// A server that does not trap exits.
    Plain,
    /// A server that traps exits and stops on an `'EXIT'`.
    Trap,
    /// A durable actor, which is no server.
    Durable,
    /// A supervisor.
    Supervisor(Spec),
}

#[derive(Debug, Clone)]
pub struct Child {
    pub id: String,
    pub restart: &'static str,
    pub kind: Kind,
}

/// A supervisor, as `tree.rasm` takes it.
#[derive(Debug, Clone)]
pub struct Spec {
    pub strategy: &'static str,
    pub intensity: u64,
    pub period: u64,
    pub children: Vec<Child>,
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

fn tuple(elements: Vec<Term>) -> Term {
    Term::tuple(elements).expect("a tuple")
}

fn integer(value: u64) -> Term {
    Term::Integer(i64::try_from(value).expect("a small number"))
}

impl Spec {
    pub fn term(&self) -> Term {
        let children = self
            .children
            .iter()
            .map(|child| {
                let kind = match &child.kind {
                    Kind::Plain => atom("plain"),
                    Kind::Trap => atom("trap"),
                    Kind::Durable => atom("durable"),
                    Kind::Supervisor(spec) => spec.term(),
                };
                tuple(vec![atom(&child.id), atom(child.restart), kind])
            })
            .collect();
        tuple(vec![
            atom(self.strategy),
            integer(self.intensity),
            integer(self.period),
            Term::list(children),
        ])
    }

    /// A tree from `rng`: `depth` more levels of supervisors at most.
    fn draw(rng: &mut Rng, depth: u32, names: &mut u32) -> Self {
        let count = 1 + rng.below(4);
        let children = (0..count)
            .map(|_| {
                *names += 1;
                let id = format!("c{names}");
                let kind = match rng.below(5) {
                    0 if depth > 0 => Kind::Supervisor(Self::draw(rng, depth - 1, names)),
                    1 | 2 => Kind::Trap,
                    _ => Kind::Plain,
                };
                Child {
                    id,
                    restart: rng.pick(&RESTARTS),
                    kind,
                }
            })
            .collect();
        Self {
            strategy: rng.pick(&STRATEGIES),
            intensity: rng.below(9),
            period: 1 + rng.below(2_000),
            children,
        }
    }
}

impl Spec {
    /// Makes two in five of the servers durable actors, here and below.
    /// Returns how many.
    fn keep(&mut self, rng: &mut Rng) -> u64 {
        let mut kept = 0;
        for child in &mut self.children {
            match &mut child.kind {
                Kind::Supervisor(inner) => kept += inner.keep(rng),
                kind if rng.below(5) < 2 => {
                    *kind = Kind::Durable;
                    kept += 1;
                }
                _ => {}
            }
        }
        kept
    }
}

/// The library and `tree.rasm`, loaded once.
fn world() -> &'static (AtomTable, Release) {
    static WORLD: OnceLock<(AtomTable, Release)> = OnceLock::new();
    WORLD.get_or_init(|| {
        let mut atoms = AtomTable::default();
        let mut release = Release::new();
        let mut add = |module: &Module| {
            let loaded = LoadedModule::load(module, SHARD, &mut atoms).expect("loads");
            release.add(loaded).expect("a new name");
        };
        for module in ravm_std::MODULES {
            add(&Module::decode(module.bytes, DEFAULT_MAX_MODULE_BYTES).expect("a valid module"));
        }
        let tree = assemble(TREE, DEFAULT_MAX_MODULE_BYTES)
            .unwrap_or_else(|error| panic!("tree.rasm:{}: {error} ({:?})", error.line, error.kind));
        add(&tree);
        // The tree of the release 1 is held from the start, as a host
        // holds the modules of a release before any life needs them.
        let next = sim::next_of(TREE).expect("tree.rasm says its side");
        let loaded = LoadedModule::load(&next, SHARD, &mut atoms).expect("loads");
        release.hold(loaded);
        (atoms, release)
    })
}

/// The modules of the release 1: the library, and `tree.rasm` with its
/// side changed.
fn next() -> Vec<[u8; 32]> {
    let next = sim::next_of(TREE).expect("tree.rasm says its side");
    ravm_std::MODULES
        .iter()
        .map(|module| ravm_format::module::hash(module.bytes))
        .chain([*next.hash()])
        .collect()
}

/// A tree in a shard of its own, and what was done to it.
pub struct Run {
    pub replay: Replay,
    pub spec: Spec,
    /// The actor that started the tree.
    pub boot: Id,
    /// How that actor ended, when it has: the tree is gone then.
    pub over: Option<Term>,
    /// The actor of each child, as the tree last said.
    pub pids: BTreeMap<String, Id>,
    /// How often the tree was found to be one its specifications allow.
    pub checked: u64,
    /// How many shards were lost when the tree was last started.
    lost: usize,
    /// How often a tree was lost and nothing of it was left.
    pub gone: u64,
}

fn elements(term: &Term) -> &[Term] {
    match term {
        Term::Tuple(tuple) => tuple.elements(),
        Term::List(list) => list.elements(),
        Term::Nil => &[],
        other => panic!("neither a tuple nor a list: {other:?}"),
    }
}

impl Run {
    /// Starts the tree of `spec`, and runs nothing yet.
    pub fn start(spec: Spec, config: Config) -> Self {
        let (atoms, release) = world();
        let store = MemoryStore::new();
        let shard = Shard::open(
            SHARD,
            config,
            atoms.clone(),
            release.clone(),
            Box::new(store.clone()),
        )
        .expect("activates");
        Self::of(Replay::over(shard, store), spec)
    }

    /// The same, in a replay with lives.
    pub fn start_lives(spec: Spec, config: Config) -> Self {
        let (atoms, release) = world();
        let store = MemoryStore::new();
        let replay = Replay::living(sim::memory(&store), move |store| {
            Shard::open(SHARD, config, atoms.clone(), release.clone(), store)
        });
        Self::of(replay, spec)
    }

    fn of(mut replay: Replay, spec: Spec) -> Self {
        replay.next = next();
        let boot = replay.spawn("tree", "boot", &[spec.term()]);
        Self {
            replay,
            spec,
            boot,
            over: None,
            pids: BTreeMap::new(),
            checked: 0,
            lost: 0,
            gone: 0,
        }
    }

    /// After a shard was lost and the next has come to rest: nothing of
    /// the tree is left, and it is started again. `false` if no shard was
    /// lost since the tree was started.
    fn lost(&mut self) -> bool {
        if self.replay.lost() == self.lost {
            return false;
        }
        self.lost = self.replay.lost();
        let left = self.alive();
        assert!(left.is_empty(), "the tree was lost and left {left:?}");
        self.gone += 1;
        self.replay.exits.clear();
        self.pids.clear();
        // A tree that had ended before is not started again.
        if self.over.is_none() {
            self.boot = self.replay.spawn("tree", "boot", &[self.spec.term()]);
        }
        true
    }

    /// Runs `slices` shard slices, or until nothing is runnable.
    pub fn step(&mut self, slices: u32) {
        self.replay.apply(&Event::Run(slices));
    }

    pub fn kill(&mut self, pid: Id) {
        self.replay.apply(&Event::Kill(pid.serial.get()));
    }

    pub fn send(&mut self, pid: Id, message: Term) {
        self.replay.apply(&Event::Send(pid.serial.get(), message));
    }

    /// Tells the tree to shut down.
    pub fn stop(&mut self) {
        self.send(self.boot, atom("stop"));
    }

    /// The actors there are, in the order of their serials.
    pub fn alive(&self) -> Vec<Id> {
        self.replay.alive().collect()
    }

    /// Does one thing to one of the actors there are, if there is one.
    pub fn fault(&mut self, rng: &mut Rng) {
        let mut alive = self.alive();
        // The root and the actor that started it are two of few: left
        // alone mostly, so that a tree lives long enough to be tried.
        let root = self.replay.shard.whereis("root");
        if rng.below(12) != 0 {
            alive.retain(|pid| *pid != self.boot && Some(*pid) != root);
        }
        if alive.is_empty() {
            return;
        }
        let victim = rng.pick(&alive);
        match rng.below(20) {
            0..=7 => self.kill(victim),
            8..=11 => self.send(victim, atom("crash")),
            12..=16 => {
                let reason = rng.pick(&["normal", "shutdown", "oops"]);
                self.send(victim, tuple(vec![atom("stop"), atom(reason)]));
            }
            17 => self.replay.apply(&Event::Collect(victim.serial.get())),
            // Time, while the tree may be in the middle of something: a
            // restart is forgotten, a wait for a child runs out.
            18 => self.replay.apply(&Event::Advance(1 + rng.below(2_500))),
            _ => match rng.below(4) {
                0 => self.stop(),
                // Asked to go to the release 1 (specification §11): a
                // supervisor and a server go there between two of
                // their messages, a durable actor that is no server
                // drops the message, and the tree is what it was.
                1 => self.replay.apply(&Event::Upgrade(victim.serial.get())),
                _ => self.kill(victim),
            },
        }
    }

    /// How the actor `pid` ended, if it has; what it left is taken away.
    fn ended(&mut self, pid: Id) -> Option<Option<Term>> {
        let at = self.replay.exits.iter().position(|(who, _)| *who == pid)?;
        Some(self.replay.exits.swap_remove(at).1)
    }

    /// Runs the shard until nothing is left to do, asks the tree what it
    /// is, and panics if one of the three lines at the head of this file
    /// does not hold.
    pub fn check(&mut self) {
        // Again from here whenever a shard is lost on the way.
        while !self.checked_once() {}
    }

    /// `false` if a shard was lost, and nothing was found out.
    fn checked_once(&mut self) -> bool {
        assert!(self.replay.settle(), "the tree did not come to rest");
        if self.lost() {
            return false;
        }
        if self.over.is_none()
            && let Some(reason) = self.ended(self.boot)
        {
            // Killed from outside, or it said how the tree ended.
            self.over = Some(reason.unwrap_or_else(|| atom("normal")));
        }
        self.replay.exits.clear();
        if let Some(how) = &self.over {
            let left = self.alive();
            assert!(
                left.is_empty(),
                "the tree is gone ({how:?}) and left {left:?}"
            );
            return true;
        }
        let probe = self.replay.spawn("tree", "probe", &[self.spec.term()]);
        assert!(self.replay.settle(), "the tree did not answer");
        if self.replay.lost() != self.lost {
            return false;
        }
        let said = self
            .ended(probe)
            .flatten()
            .expect("the probe ends with what it found");
        let [tag, nodes] = elements(&said) else {
            panic!("the probe said {said:?}");
        };
        assert_eq!(*tag, atom("tree"), "the probe said {said:?}");
        let root = self
            .replay
            .shard
            .whereis("root")
            .expect("the tree has a root");
        let mut actors = BTreeSet::from([self.boot, root]);
        self.pids.clear();
        let spec = self.spec.clone();
        self.compare(&spec, nodes, &mut actors);
        let alive: BTreeSet<Id> = self.replay.alive().collect();
        assert_eq!(
            alive, actors,
            "the actors of the shard are not those of the tree: {said:?}"
        );
        self.checked += 1;
        true
    }

    /// Whether `nodes` is what `spec` allows; adds its actors to `actors`.
    fn compare(&mut self, spec: &Spec, nodes: &Term, actors: &mut BTreeSet<Id>) {
        let listed = elements(nodes);
        let mut at = 0;
        for child in &spec.children {
            let node = listed
                .get(at)
                .map(elements)
                .filter(|node| node[0] == atom(&child.id));
            let pid = node.and_then(|node| actor(&node[1], &child.id));
            let allowed = match child.restart {
                "permanent" => pid.is_some(),
                "transient" => node.is_some(),
                _ => node.is_none() || pid.is_some(),
            };
            assert!(
                allowed,
                "the {} child {} is {node:?} in {nodes:?}",
                child.restart, child.id
            );
            let Some(node) = node else { continue };
            at += 1;
            let Some(pid) = pid else { continue };
            assert!(actors.insert(pid), "{pid:?} is two children: {nodes:?}");
            self.pids.insert(child.id.clone(), pid);
            if let Kind::Supervisor(inner) = &child.kind {
                self.compare(inner, &node[2], actors);
            }
        }
        assert_eq!(at, listed.len(), "children nobody specified: {nodes:?}");
    }
}

/// The Pid of `{some, Pid}`, and `None` for `none`: what `children` gives
/// for a child is one of the two, and nothing else.
fn actor(option: &Term, id: &str) -> Option<Id> {
    if let Term::Tuple(some) = option
        && let [tag, Term::Pid(pid)] = some.elements()
        && *tag == atom("some")
    {
        return Some(*pid);
    }
    assert_eq!(*option, atom("none"), "the actor of {id} is neither");
    None
}

/// What the seed's run came to.
pub struct Outcome {
    pub sequence: Vec<u8>,
    pub spec: Spec,
    /// How the tree ended, if it did.
    pub over: Option<Term>,
    pub checked: u64,
    /// How often a tree was lost with its shard, and left nothing.
    pub gone: u64,
    /// How many of the tree's children are durable actors.
    pub durable: u64,
    /// How many durable actors the store held when a shard was lost, all
    /// losses together.
    pub stored: u64,
}

/// The run of `seed`: a tree, and rounds of faults with a check after
/// each.
pub fn run(seed: u64) -> Outcome {
    let mut rng = Rng::new(seed);
    let spec = Spec::draw(&mut rng, 2, &mut 0);
    let actor_slice = rng.pick(&[7, 40, 300, 2_000]);
    let config = Config {
        actor_slice,
        shard_slice: actor_slice * rng.pick(&[1, 4]),
        ..Config::default()
    };
    let mut run = Run::start(spec, config);
    for _ in 0..4 + rng.below(8) {
        for _ in 0..1 + rng.below(3) {
            let slices = u32::try_from(rng.below(20)).expect("few");
            run.step(slices);
            run.fault(&mut rng);
        }
        run.check();
        // Nothing can be done to a tree that is gone.
        if run.over.is_some() {
            break;
        }
    }
    Outcome {
        sequence: run.replay.sequence,
        spec: run.spec,
        over: run.over,
        checked: run.checked,
        gone: 0,
        durable: 0,
        stored: 0,
    }
}

/// The run of `seed` with lives: its tree with some servers made durable
/// actors, in a shard that drops actors from memory, and among the
/// faults the loss of the process and a store that fails. What is
/// durable and what is lost is drawn apart from the rest.
pub fn run_lives(seed: u64) -> Outcome {
    let mut rng = Rng::new(seed);
    let mut lives = Rng::new(seed ^ 0x6c69_7665_735f_6f66);
    let mut spec = Spec::draw(&mut rng, 2, &mut 0);
    let durable = spec.keep(&mut lives);
    let actor_slice = rng.pick(&[7, 40, 300, 2_000]);
    let config = Config {
        actor_slice,
        shard_slice: actor_slice * rng.pick(&[1, 4]),
        max_loaded: [0, 3, usize::MAX][(seed % 3) as usize],
        passivate_after: [0, 40, u64::MAX][(seed / 3 % 3) as usize],
        ..Config::default()
    };
    let mut run = Run::start_lives(spec, config);
    for _ in 0..4 + rng.below(8) {
        for _ in 0..1 + rng.below(3) {
            let slices = u32::try_from(rng.below(20)).expect("few");
            run.step(slices);
            run.fault(&mut rng);
            match lives.below(12) {
                0 => run.replay.apply(&Event::Crash),
                1 => run.replay.apply(&Event::Fail(lives.below(40))),
                _ => {}
            }
        }
        run.check();
        if run.over.is_some() {
            break;
        }
    }
    let losses = &run.replay.lives.as_ref().expect("lives").losses;
    let stored = losses
        .iter()
        .flat_map(|loss| &loss.rows)
        .filter(|(table, _, _)| table == "actor")
        .count();
    Outcome {
        stored: stored as u64,
        sequence: run.replay.sequence,
        spec: run.spec,
        over: run.over,
        checked: run.checked,
        gone: run.gone,
        durable,
    }
}
