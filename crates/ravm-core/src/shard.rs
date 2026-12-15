//! A shard: the actors of one Durable Object and the scheduler that runs
//! them (specification §6 and §9, contract 05).
//!
//! A [`Shard`] owns its atom table, its release and its actors. It has no
//! clock and takes nothing from outside except through its methods, so
//! what it does is a function of the calls made to it, in order
//! (specification §9.7): the same calls give the same schedule on every
//! run, natively and in Wasm.
//!
//! [`Shard::run`] is one **shard slice**. It gives runnable actors **actor
//! slices** in turn until the slice's reductions are spent or nothing is
//! runnable. There are three run queues (specification §9.2): `max` always
//! goes first; `high` goes before `normal`, except that after
//! [`HIGH_RUN`] slices in a row given to `high` while `normal` waited, one
//! goes to `normal`. Within a queue actors take turns.
//!
//! # Turns
//!
//! An actor runs in **turns** (contract 05 §2). What a turn does to
//! anything but the actor's own memory is not done: it is put in the
//! turn's effect buffer, and done when the turn **commits**, all of it,
//! in the order it was buffered. A turn that **aborts** leaves nothing
//! but the actor's exit: its buffer is dropped, and the actor is gone
//! with all its memory, because an aborted turn is always an actor's
//! last (§2.6). A turn may take many slices; one that has spent
//! [`Config::max_turn_reductions`] without ending is aborted with
//! `turn_limit` (§2.7).
//!
//! What exists so far: a turn ends only where the actor ends, because
//! there is no receive yet, so an actor's whole life is one turn. It
//! commits if the actor returns or ends with an `exit` it does not
//! catch, and aborts otherwise (§2.5). The only effect is a spawn, which
//! cannot fail at commit, so there is no commit-time check yet (§2.4):
//! each comes with the effect it checks. Messages, signals and names
//! come with the following parts of M3.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::num::NonZeroU64;

use ravm_format::instr::Opcode;
use ravm_format::term::{Id, Term};

use crate::atoms::AtomTable;
use crate::budget::Budget;
use crate::code::Release;
use crate::interp::{Class, Outcome, Process};
use crate::word::{MAX_PAYLOAD, Word};

/// Slices in a row that `high` may take while `normal` waits.
pub const HIGH_RUN: u32 = 8;
/// Serials reserved at a time (contract 05 §7).
pub const SERIAL_BLOCK: u64 = 4096;

/// Which run queue an actor waits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// System actors: always first. Not available to `SPAWN`.
    Max,
    /// Before `normal`, but never so that `normal` starves.
    High,
    /// The default.
    Normal,
}

impl Priority {
    fn queue(self) -> usize {
        match self {
            Self::Max => 0,
            Self::High => 1,
            Self::Normal => 2,
        }
    }
}

/// The sizes a shard works with. All are counts: none is a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Reductions an actor runs for before the next one has its turn.
    pub actor_slice: u64,
    /// Reductions one call of [`Shard::run`] spends. At least one actor
    /// slice is given whatever this is, so 0 does not stall the shard.
    pub shard_slice: u64,
    /// Actors the shard admits, counting those a running turn has spawned
    /// and not yet committed.
    pub max_actors: usize,
    /// Words an actor's terms and frames may hold together.
    pub actor_words: usize,
    /// Reductions one turn may spend (contract 05 §2.7). A turn that has
    /// spent them and has not ended is aborted, and its actor exits with
    /// `turn_limit`. At least 1.
    pub max_turn_reductions: u64,
}

impl Default for Config {
    /// The slices of specification §9.1 and the turn ceiling of contract
    /// 05 §2.7; 16,384 actors of at most 1 MiB.
    fn default() -> Self {
        Self {
            actor_slice: 2_000,
            shard_slice: 150_000,
            max_actors: 1 << 14,
            actor_words: 1 << 17,
            max_turn_reductions: 20_000_000,
        }
    }
}

/// One counter of serial numbers (contract 05 §7). Serials are issued from
/// a reserved block; `bound` is what a host must have stored before any
/// serial below it is issued.
#[derive(Debug, Clone, Copy)]
struct Counter {
    next: u64,
    bound: u64,
    /// Serials at and above this are never issued.
    end: u64,
}

impl Counter {
    fn new(start: u64, end: u64) -> Self {
        let next = start.max(1);
        Self {
            next,
            bound: next,
            end,
        }
    }

    fn issue(&mut self) -> Option<NonZeroU64> {
        if self.next >= self.end {
            return None;
        }
        if self.next == self.bound {
            // Storage arrives in M5; until then a reservation holds as
            // soon as it is made.
            self.bound = self.bound.saturating_add(SERIAL_BLOCK).min(self.end);
        }
        let serial = NonZeroU64::new(self.next)?;
        self.next += 1;
        Some(serial)
    }
}

/// The shard's serial numbers for Pids and References.
#[derive(Debug)]
pub(crate) struct Serials {
    pids: Counter,
    references: Counter,
}

impl Serials {
    pub(crate) fn pid(&mut self) -> Option<NonZeroU64> {
        self.pids.issue()
    }

    pub(crate) fn reference(&mut self) -> Option<NonZeroU64> {
        self.references.issue()
    }
}

/// Something a turn does to the shard, held until the turn commits
/// (contract 05 §2.2).
#[derive(Debug)]
pub(crate) enum Effect {
    /// Create an actor. Its first frame is entered already.
    Spawn {
        serial: NonZeroU64,
        /// The child's Pid, as a word.
        pid: Word,
        child: Box<Process>,
        priority: Priority,
        durable: bool,
    },
}

/// What the actor instructions of a running process act on.
#[derive(Debug)]
pub(crate) struct Turn<'a> {
    /// The running actor's Pid.
    pub(crate) pid: Word,
    pub(crate) serials: &'a mut Serials,
    pub(crate) effects: &'a mut Vec<Effect>,
    /// Actors the shard can still admit.
    pub(crate) free: &'a mut usize,
    /// The memory limit of a new actor.
    pub(crate) child_words: usize,
}

#[derive(Debug)]
struct Actor {
    /// Its Pid, as a word.
    pid: Word,
    process: Process,
    priority: Priority,
    /// The effects of the turn in progress.
    effects: Vec<Effect>,
    /// Reductions the turn in progress has spent, over all its slices.
    turn_reductions: u64,
}

/// How an actor ended (contract 05 §1.3, §1.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Its starting function returned. The exit reason is `normal`.
    Normal,
    /// An exception was not caught. `reason` is a term of the actor's
    /// memory, which the record holds. The exit reason is `reason` for
    /// `error` and `exit`, and `{nocatch, reason}` for `throw`.
    Raised {
        /// The class of the exception.
        class: Class,
        /// Its reason.
        reason: Word,
    },
    /// Its memory limit was reached. The exit reason is `heap_limit`.
    HeapLimit,
    /// Its turn spent [`Config::max_turn_reductions`] without ending. The
    /// exit reason is `turn_limit`.
    TurnLimit,
    /// It reached an instruction the shard does not run yet.
    Unsupported(Opcode),
    /// A defect in the runtime.
    Fault(&'static str),
}

impl Exit {
    /// Whether the actor's last turn committed (contract 05 §2.5): it
    /// returned, or ended itself with an `exit`.
    #[must_use]
    pub fn committed(self) -> bool {
        matches!(
            self,
            Self::Normal
                | Self::Raised {
                    class: Class::Exit,
                    ..
                }
        )
    }
}

/// Something that happened in the shard, in the order it happened.
#[derive(Debug)]
pub enum Record {
    /// An actor began to exist.
    Spawned {
        /// The new actor.
        pid: Id,
        /// The actor that spawned it; `None` if [`Shard::spawn`] did.
        parent: Option<Id>,
        /// Its run queue.
        priority: Priority,
        /// Whether it is durable (contract 05 §5.1). Nothing differs for
        /// a durable actor until storage exists (M5).
        durable: bool,
    },
    /// An actor ended.
    Exited {
        /// The actor.
        pid: Id,
        /// How.
        exit: Exit,
        /// What it left: the terms an [`Exit::Raised`] refers to are here.
        remains: Box<Process>,
    },
    /// An actor ran for a slice. Only recorded after
    /// [`Shard::trace_slices`].
    Slice {
        /// The actor.
        pid: Id,
        /// Reductions it spent.
        reductions: u64,
    },
}

/// Why [`Shard::spawn`] made no actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpawnError {
    /// The release has no such module, or the module does not export the
    /// function with that many arguments.
    #[error("undef")]
    Undefined,
    /// There are more than 255 arguments.
    #[error("badarg")]
    BadArg,
    /// The shard admits no more actors, or the arguments do not fit an
    /// actor's memory.
    #[error("system_limit")]
    SystemLimit,
}

/// What is left to do after a shard slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// No actor is runnable.
    Idle,
    /// Actors are still runnable: call [`Shard::run`] again.
    More,
}

/// The actors of one shard and their scheduler.
#[derive(Debug)]
pub struct Shard {
    id: u32,
    config: Config,
    atoms: AtomTable,
    release: Release,
    /// Live actors by Pid serial.
    actors: BTreeMap<NonZeroU64, Actor>,
    /// Runnable actors: `max`, `high`, `normal`.
    queues: [VecDeque<NonZeroU64>; 3],
    serials: Serials,
    /// Actors the shard can still admit.
    free: usize,
    /// Slices given to `high` in a row while `normal` waited.
    high_run: u32,
    records: Vec<Record>,
    trace: bool,
}

impl Shard {
    /// A shard with index `id` that runs the modules of `release`, whose
    /// atoms are in `atoms`. It has no actors.
    #[must_use]
    pub fn new(id: u32, config: Config, atoms: AtomTable, release: Release) -> Self {
        // A local Pid is held in a word with its serial, so Pid serials end
        // where a word's payload does.
        let serials = Serials {
            pids: Counter::new(1, MAX_PAYLOAD),
            references: Counter::new(1, u64::MAX),
        };
        Self {
            id,
            config,
            atoms,
            release,
            actors: BTreeMap::new(),
            queues: [VecDeque::new(), VecDeque::new(), VecDeque::new()],
            serials,
            free: config.max_actors,
            high_run: 0,
            records: Vec::new(),
            trace: false,
        }
    }

    /// The shard's index.
    #[must_use]
    pub fn id(&self) -> u32 {
        self.id
    }

    /// The shard's atoms.
    #[must_use]
    pub fn atoms(&self) -> &AtomTable {
        &self.atoms
    }

    /// The shard's atoms, to name a module or a function, or to make an
    /// argument.
    pub fn atoms_mut(&mut self) -> &mut AtomTable {
        &mut self.atoms
    }

    /// How many actors are alive.
    #[must_use]
    pub fn actors(&self) -> usize {
        self.actors.len()
    }

    /// Whether an actor is runnable.
    #[must_use]
    pub fn is_runnable(&self) -> bool {
        self.queues.iter().any(|queue| !queue.is_empty())
    }

    /// Records every actor slice from now on ([`Record::Slice`]), or stops
    /// doing so.
    pub fn trace_slices(&mut self, trace: bool) {
        self.trace = trace;
    }

    /// What has happened since the last call, oldest first.
    pub fn take_records(&mut self) -> Vec<Record> {
        core::mem::take(&mut self.records)
    }

    fn pid(&self, serial: NonZeroU64) -> Id {
        Id {
            shard: self.id,
            serial,
        }
    }

    /// Creates an actor from outside: it will run the exported function
    /// `function` of module `module` (both atoms of this shard) with
    /// `arguments`. Returns its Pid.
    ///
    /// This is an input event of the shard. The arguments are built in one
    /// call, so the caller bounds their size; a term that arrives encoded
    /// from another shard or from a request is decoded under a budget
    /// instead (later in M3).
    pub fn spawn(
        &mut self,
        module: u32,
        function: u32,
        arguments: &[Term],
        priority: Priority,
    ) -> Result<Id, SpawnError> {
        let arity = u8::try_from(arguments.len()).map_err(|_| SpawnError::BadArg)?;
        let index = self.release.by_name(module).ok_or(SpawnError::Undefined)?;
        let function = self
            .release
            .module(index)
            .and_then(|module| module.exported(function, arity))
            .ok_or(SpawnError::Undefined)?;
        if self.free == 0 {
            return Err(SpawnError::SystemLimit);
        }
        let mut process = Process::new(self.id, self.config.actor_words);
        let mut words = Vec::new();
        words
            .try_reserve(arguments.len())
            .map_err(|_| SpawnError::SystemLimit)?;
        for argument in arguments {
            let word = process
                .arena_mut()
                .import(argument, &mut self.atoms)
                .map_err(|_| SpawnError::SystemLimit)?;
            words.push(word);
        }
        process
            .start(&self.release, index, function, &words)
            .map_err(|_| SpawnError::SystemLimit)?;
        let serial = self.serials.pid().ok_or(SpawnError::SystemLimit)?;
        let pid = Word::local_pid(serial.get()).ok_or(SpawnError::SystemLimit)?;
        self.free -= 1;
        self.admit(serial, pid, process, priority, false, None);
        Ok(self.pid(serial))
    }

    /// Makes an actor part of the shard and runnable.
    fn admit(
        &mut self,
        serial: NonZeroU64,
        pid: Word,
        process: Process,
        priority: Priority,
        durable: bool,
        parent: Option<NonZeroU64>,
    ) {
        // No mark is set for the first turn (specification §7.4): what the
        // actor was given would lie below it and could never be collected,
        // and nothing reads the region below a mark again.
        self.actors.insert(
            serial,
            Actor {
                pid,
                process,
                priority,
                effects: Vec::new(),
                turn_reductions: 0,
            },
        );
        self.queues[priority.queue()].push_back(serial);
        self.records.push(Record::Spawned {
            pid: self.pid(serial),
            parent: parent.map(|parent| self.pid(parent)),
            priority,
            durable,
        });
    }

    /// The actor that runs next, taken out of its queue.
    fn pick(&mut self) -> Option<NonZeroU64> {
        let [max, high, normal] = &mut self.queues;
        if let Some(serial) = max.pop_front() {
            return Some(serial);
        }
        if normal.is_empty() {
            self.high_run = 0;
            return high.pop_front();
        }
        if self.high_run < HIGH_RUN
            && let Some(serial) = high.pop_front()
        {
            self.high_run += 1;
            return Some(serial);
        }
        self.high_run = 0;
        normal.pop_front()
    }

    /// One shard slice: runs actors until the slice's reductions are spent
    /// or none is runnable.
    pub fn run(&mut self) -> Progress {
        let mut left = self.config.shard_slice.max(1);
        while left > 0 {
            let Some(serial) = self.pick() else {
                return Progress::Idle;
            };
            let Some(actor) = self.actors.get_mut(&serial) else {
                // A queue names only live actors.
                continue;
            };
            // A turn is not given more than is left of its ceiling, so it
            // is stopped there and not at the end of a slice beyond it.
            let ceiling = self.config.max_turn_reductions.max(1);
            let slice = self
                .config
                .actor_slice
                .clamp(1, left)
                .min(ceiling.saturating_sub(actor.turn_reductions).max(1));
            let mut budget = Budget::new(slice);
            let mut turn = Turn {
                pid: actor.pid,
                serials: &mut self.serials,
                effects: &mut actor.effects,
                free: &mut self.free,
                child_words: self.config.actor_words,
            };
            let outcome = actor
                .process
                .run_in(&self.release, &self.atoms, &mut budget, &mut turn);
            let priority = actor.priority;
            // An actor that is given a slice pays for at least one
            // reduction, so a shard slice always ends.
            let spent = (slice - budget.left()).max(1);
            left = left.saturating_sub(spent);
            // The turn is charged in full, also for what its last
            // instruction cost beyond the slice, so that its count does
            // not depend on where its slices end.
            actor.turn_reductions = actor
                .turn_reductions
                .saturating_add(spent)
                .saturating_add(budget.overdrawn());
            let turn_reductions = actor.turn_reductions;
            if self.trace {
                self.records.push(Record::Slice {
                    pid: self.pid(serial),
                    reductions: spent,
                });
            }
            let exit = match outcome {
                // The turn goes on in another slice, unless it has had all
                // it may have.
                Outcome::Paused | Outcome::Yielded if turn_reductions >= ceiling => Exit::TurnLimit,
                Outcome::Paused | Outcome::Yielded => {
                    self.queues[priority.queue()].push_back(serial);
                    continue;
                }
                Outcome::Returned(_) => Exit::Normal,
                Outcome::Raised { class, reason } => Exit::Raised { class, reason },
                Outcome::HeapLimit => Exit::HeapLimit,
                Outcome::Unsupported(opcode) => Exit::Unsupported(opcode),
                Outcome::Fault(what) => Exit::Fault(what),
            };
            // A turn that ended, but only by going over its ceiling, did
            // not end in time. A defect of the runtime is reported as what
            // it is.
            let exit = match exit {
                Exit::Unsupported(_) | Exit::Fault(_) => exit,
                _ if turn_reductions > ceiling => Exit::TurnLimit,
                _ => exit,
            };
            self.exit(serial, exit);
        }
        if self.is_runnable() {
            Progress::More
        } else {
            Progress::Idle
        }
    }

    /// Ends an actor: its last turn commits or aborts (contract 05 §2.5),
    /// and it is gone.
    fn exit(&mut self, serial: NonZeroU64, exit: Exit) {
        let Some(actor) = self.actors.remove(&serial) else {
            return;
        };
        let Actor {
            process, effects, ..
        } = actor;
        // The record of the exit comes before those of what the last turn
        // did: the turn ended, then its effects happened.
        self.records.push(Record::Exited {
            pid: self.pid(serial),
            exit,
            remains: Box::new(process),
        });
        self.free += 1;
        if exit.committed() {
            self.commit(serial, effects);
        } else {
            self.abort(effects);
        }
    }

    /// Does what a turn of actor `serial` buffered, in the order it was
    /// buffered (contract 05 §2.3).
    fn commit(&mut self, serial: NonZeroU64, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Spawn {
                    serial: child,
                    pid,
                    child: process,
                    priority,
                    durable,
                } => self.admit(child, pid, *process, priority, durable, Some(serial)),
            }
        }
    }

    /// Drops what a turn buffered (contract 05 §2.6): none of it happens.
    fn abort(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                // The child never exists; its Pid names nothing, forever.
                // The place it held in the shard is free again.
                Effect::Spawn { .. } => self.free += 1,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
    use ravm_format::rasm::assemble;

    use super::*;
    use crate::code::LoadedModule;

    const SHARD: u32 = 1;

    const SOURCE: &str = "
module a abi 1
const #{}
func child/3 export locals 3 stack 1
    ATOM ok
    RETURN
end
func parent/0 export locals 0 stack 6
    ATOM a
    ATOM child
    INT 1
    INT 2
    INT 3
    NIL
    CONS
    CONS
    CONS
    CONST 0
    SPAWN
    RETURN
end
";

    /// Whether `a:child/3` starts on three small integers in `words` words,
    /// its arguments put there directly.
    fn starts(release: &Release, module: usize, function: u32, words: usize) -> bool {
        let mut child = Process::new(SHARD, words);
        let arguments: Vec<Word> = (1..=3)
            .map(|value| child.arena_mut().integer(value).expect("an immediate"))
            .collect();
        child.start(release, module, function, &arguments).is_ok()
    }

    /// Whether `SPAWN` of the same child succeeds when a child may hold
    /// `words` words. The spawner has all the room it wants.
    fn spawns(release: &Release, atoms: &AtomTable, module: usize, words: usize) -> bool {
        let parent = atoms.lookup("parent").expect("atom");
        let parent = release
            .module(module)
            .and_then(|module| module.exported(parent, 0))
            .expect("exported");
        let mut process = Process::new(SHARD, 1 << 12);
        process.start(release, module, parent, &[]).expect("starts");
        let mut serials = Serials {
            pids: Counter::new(2, MAX_PAYLOAD),
            references: Counter::new(1, u64::MAX),
        };
        let mut effects = Vec::new();
        let mut free = 1;
        let mut turn = Turn {
            pid: Word::local_pid(1).expect("a Pid"),
            serials: &mut serials,
            effects: &mut effects,
            free: &mut free,
            child_words: words,
        };
        let outcome = process.run_in(release, atoms, &mut Budget::new(1 << 20), &mut turn);
        match outcome {
            Outcome::Returned(_) => {
                assert_eq!((effects.len(), free), (1, 0));
                true
            }
            Outcome::Raised {
                class: Class::Error,
                ..
            } => {
                assert_eq!((effects.len(), free), (0, 1));
                false
            }
            other => panic!("{other:?}"),
        }
    }

    /// The cells of the argument list are not copied into the child: a
    /// child that starts when its arguments are put into its memory
    /// directly also starts when it is spawned, down to the last word.
    #[test]
    fn spawn_needs_no_more_of_the_child_than_its_arguments_and_frame() {
        let mut atoms = AtomTable::default();
        let module = assemble(SOURCE, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
        let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
        let mut release = Release::new();
        release.add(loaded).expect("a new name");
        let index = release
            .by_name(atoms.lookup("a").expect("atom"))
            .expect("module");
        let child = atoms.lookup("child").expect("atom");
        let child = release
            .module(index)
            .and_then(|module| module.exported(child, 3))
            .expect("exported");
        let mut fits = 0;
        for words in 0..64 {
            let expected = starts(&release, index, child, words);
            assert_eq!(
                spawns(&release, &atoms, index, words),
                expected,
                "{words} words"
            );
            fits += usize::from(expected);
        }
        // Both happen: some sizes are too small for the frame.
        assert!(0 < fits && fits < 64, "{fits}");
    }
}
