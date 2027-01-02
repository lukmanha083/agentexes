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
//! A turn ends where the actor ends, and at every receive (§2.1). The
//! last turn of an actor commits if the actor returns or ends with an
//! `exit` it does not catch, and aborts otherwise (§2.5).
//!
//! # Messages
//!
//! `SEND` encodes its message as an RTF document at the sender's cost and
//! buffers it; at commit it is put in the receiver's mailbox, if it fits
//! there (§3.5): a turn whose messages do not all fit is aborted, and its
//! actor ends with `mailbox_full`. An actor in front of a receive searches
//! its mailbox at its own cost, as the first thing of its next turn, and
//! decodes the message it takes into its own memory. With nothing to
//! take it leaves the run queues until a message arrives that it takes,
//! or until its timeout expires.
//!
//! # Time
//!
//! The shard has no clock. It is told the time, in milliseconds, by
//! [`Shard::advance`], and never takes it from anywhere else, so that the
//! same calls with the same times give the same run (specification §9.7).
//! A timeout is measured from the commit that ended the turn (§3.4), by
//! the time the shard was last told. The timeouts of the actors that wait
//! are kept in the order in which they expire; [`Shard::next_timer`] is
//! the first of them, which a host turns into an alarm.
//!
//! # Exits and signals
//!
//! An actor that exits tells the actors linked with it, by an exit signal,
//! and the monitors on it, by a `'DOWN'` message, whether its last turn
//! committed or not (§4.1). An exit signal ends the actor it reaches or
//! becomes a message for it, by the value of `trap_exit` that the actor's
//! last commit left (§4.2, §4.3, §4.6). Links, monitors, `trap_exit` and
//! `EXIT_SIGNAL` are effects: they take hold when their turn commits.
//!
//! A reason travels as the RTF encoding of its term ([`Reason`]): made
//! once when an actor exits that somebody is told of, and shared by the
//! messages of all that get it as a message. It is joined to the rest of
//! such a message when its receiver takes it, who decodes it at its own
//! cost like any message. Signals are handled from a queue, one after
//! another: the exit of one actor can end any number of others, and none
//! of that is done inside the handling of another signal.
//!
//! That work is the shard's, and no actor pays for it. It is done by
//! [`Shard::run`] in pieces, each charged to the shard slice
//! ([`TOLD_REDUCTIONS`], [`SIGNAL_REDUCTIONS`]), so that no call does
//! more of it than a slice allows, however many actors an exit reaches.
//! A commit whose effects led to signals waits with its later effects
//! until they are handled. While any of this is under way the shard is
//! not **settled** ([`Shard::is_settled`]) and no actor runs: to the
//! actors an exit and all that follows from it still happen in one
//! step, between two actor slices (contract 05 §4.10).
//!
//! # Other shards
//!
//! A message for an actor of another shard is a record of the channel
//! to that shard (contract 08): the shard gives it a position, holds it
//! until that shard has answered for it ([`Shard::acked`]), and stores
//! it in `outbox` when a durable actor sent it. A host carries what is
//! held as a batch ([`Shard::batch`]) and gives the batch to the other
//! shard ([`Shard::deliver`]), which applies each record once: it
//! stores, in `inbox`, the position up to which it has applied the
//! sender's, and passes over what is not above it. A batch is applied
//! as the shard's own work, before any actor runs
//! ([`RECORD_REDUCTIONS`], [`PASSED_REDUCTIONS`]), and the answer is
//! recorded when its last record is applied ([`Record::Applied`]): like
//! every record it is a host's to pass on once the shard has committed
//! ([`Shard::persist`]).
//!
//! Links, monitors and exit signals reach actors of other shards as
//! records too (contract 08 §4). What an actor does to an actor of
//! another shard is a record when its turn commits; an exit is told to
//! the actors of other shards in the same pieces as to those of this
//! one, a record for each; and a record that arrives is applied as the
//! table of §4.2 says (`Shard::applied`): a link or a monitor that
//! finds nobody is answered with `noproc`, an unlink is always answered,
//! and a reason that does not decode becomes `invalid_reason`. Each of
//! these records has a row, whoever sent it, but an exit signal of a
//! volatile actor (`EXIT_SIGNAL`), which is lost as its messages are.
//! An actor has a row for every link and monitor with an actor of
//! another shard, a volatile actor too (§7.3): so a recovery, which
//! ends the volatile actors that were lost, tells the other shards
//! `shard_restart` from their rows, as it tells the durable actors of
//! this one. A durable actor also has a row for the unlinks an actor of
//! another shard has not answered: while there is one, a link of that
//! actor is passed over.
//!
//! A channel has limits (contract 08 §8, [`Config::max_outbox_messages`],
//! [`Config::max_outbox_bytes`]): a turn whose messages or exit signals
//! for one other shard would take the channel past one is aborted when
//! it is to commit, and its actor exits with `outbox_full`. Every other
//! record is never refused. What the channels hold is part of
//! [`Shard::memory`]: all of it, and the records in memory only in the
//! part that admission is held against.
//!
//! What does not exist yet: nothing bounds the links and monitors the
//! actors of another shard have with one actor of this one (a row for
//! each; `max_monitors` is of the monitors an actor holds), nor the
//! records that are never refused. The batch that is being applied is
//! not held against the shard's budget. And a recovery reads every row
//! of `outbox` when it is finished, where contract 08 §7.4 has the records of a channel read
//! when a batch of it is asked for.
//!
//! # Children and names
//!
//! `SPAWN_LINK` and `SPAWN_MONITOR` make the link or the monitor in the
//! step that makes the child (§5.3): a child never exists without it.
//!
//! The registry of names (§6) is two maps, name to actor and actor to
//! name. A running actor sees them with what its own turn has changed
//! (`Changes`): a name it has given or taken away, a child it has
//! spawned. `REGISTER` is checked against that view at the instruction
//! and again when the turn commits, against the registry as it is then;
//! a name that can no longer be given aborts the turn, and its actor
//! exits with `name_conflict`.
//!
//! # The store
//!
//! A shard may be activated over a store ([`Shard::open`]; contract 06).
//! Then every change to what is stored of an actor (06 §3) is written
//! where it is made in memory, in the order of 06 §6.2: the commit of a
//! turn, each effect as it is applied, an exit, an input from outside.
//! A volatile actor writes only the rows of its links and monitors with
//! durable actors. The transaction ends when a [`Shard::run`] leaves the
//! shard settled, or at [`Shard::persist`]; a store that fails stops the
//! shard ([`Shard::stopped`]). With a store the continuations are kept
//! there and not in memory. Without one nothing is written, and the
//! shard does what it did before there were stores.
//!
//! Of itself the shard stores its format and index, its incarnation, its
//! atoms, its time and counts, and the bounds of its serials (06 §5.1,
//! §5.2). An activation reads them ([`Shard::open`], 06 §7.1) and goes on
//! from them. A serial is issued only below a bound that a committed
//! transaction holds (06 §6.3): the next block is reserved ahead in a
//! transaction that is committed anyway, and when none is left, in one
//! that ends where the serial is needed.
//!
//! # Recovery
//!
//! A shard that is activated over a store an earlier life left actors in
//! recovers (06 §7), in pieces done by [`Shard::run`] before any actor
//! runs. It loads no actor that it does not need: what it reads does
//! not grow with the actors that have nothing to do. A turn that was in
//! progress never happened: every durable actor is where its last
//! commit left it, at its start or in front of its receive.
//!
//! First every volatile actor of the earlier life that a durable one
//! was linked with or monitored exits with `shard_restart` (§7.2). They
//! are the actors with rows in `volatile`, and each is told to the
//! durable actors its rows name, which are loaded for it, where their
//! own rows say the same: a row that no row of a durable actor bears out
//! tells nobody. Then the actors that are due or have a message join
//! their run queues in a fixed order (§7.3), read from the tables `due`
//! and `mailbox`. Each is loaded when its slice comes, or when something
//! else needs it first. The others wait, and are not loaded at all.
//!
//! # Passivation
//!
//! A durable actor that waits may be dropped from the shard's memory
//! (06 §8): its rows hold all of it, once its wait record is written,
//! which says what it has spent on its search and has not paid for. The
//! shard drops one that has waited for [`Config::passivate_after`], and,
//! while more than [`Config::max_loaded`] actors are in memory, those
//! that have waited longest. Of an actor that is not in memory it keeps
//! nothing: that there is one is its `actor` row, its timeout is its
//! `due` row, and its name is in the rows of the registry.
//!
//! Such an actor is an actor like any other. Whatever is for it loads
//! it first: a message, a signal, a link or a monitor, its timeout. It
//! is then what its rows say, in front of its receive, and what follows
//! is what would have followed had it never left. Loading and dropping
//! are charged to nobody and spend nothing of a slice (§8.3), so a run
//! in which actors are dropped has the commits and the charges of the
//! run in which none is. An actor whose rows cannot be read exits when
//! it is loaded, and not before (§9.3): its `actor` row is set aside in
//! `quarantine` and its messages with it, and its links and monitors
//! are told from what the rows of the others say.

use alloc::boxed::Box;
use alloc::collections::btree_map::Entry;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::Cell;
use core::num::NonZeroU64;

use ravm_format::instr::Opcode;
use ravm_format::module::Module;
use ravm_format::rtf::{
    AtomTable as _, Context, DecodeOptions, VERSION, decode_document, encode_document, encode_term,
};
use ravm_format::term::{Binary, HASH_BYTES, Id, Map, Term, TermType};

use crate::arena::Arena;
use crate::atoms::{AtomError, AtomTable, known};
use crate::budget::{Budget, Step};
use crate::channel::{self, BatchError, Body, Position};
use crate::code::{BASE, LoadError, LoadedModule, Release, ReleaseError};
use crate::host::{
    self, Grants, Host, MAX_GRANTS, Request, Resource, ResourceError, Seen, Standing, Whole,
};
use crate::interp::{
    Class, Outcome, Persist, Place, Process, Restore, RestoreError, Restored, Settle, SettleError,
    Timeout, named as named_in,
};
use crate::rtf::{Encode, EncodeError};
use crate::store::{Row, Store, StoreError, rows};
use crate::trace::{self, Trace, Traced};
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

    /// The priority in an `actor` row (contract 06 §5.3).
    fn stored(self) -> u8 {
        match self {
            Self::Max => 0,
            Self::High => 1,
            Self::Normal => 2,
        }
    }

    /// The priority an `actor` row gives.
    fn of(stored: u8) -> Self {
        match stored {
            0 => Self::Max,
            1 => Self::High,
            _ => Self::Normal,
        }
    }
}

/// The least format a store has once a shard has committed at a level.
const fn of_level(level: u32) -> u64 {
    #[cfg(feature = "rehearsal")]
    if level > 1 {
        return rows::FORMAT_REHEARSAL;
    }
    let _ = level;
    rows::FORMAT_VERSION
}

/// The levels this build runs at, the oldest and the newest (contract
/// 10 §6.2). Level 1 is what the release 0.8.0 writes.
pub const LEVELS: (u32, u32) = (1, if cfg!(feature = "rehearsal") { 2 } else { 1 });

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
    /// The most bytes one message encodes to (contract 02 §6.2).
    pub max_message_bytes: usize,
    /// The most messages a mailbox holds (contract 05 §3.5).
    pub max_mailbox_messages: usize,
    /// The most bytes the messages of a mailbox encode to together.
    pub max_mailbox_bytes: usize,
    /// The most messages one turn sends (contract 05 §3.5).
    pub max_turn_messages: usize,
    /// The most bytes the messages one turn sends encode to together.
    pub max_turn_message_bytes: usize,
    /// The most records the channel to one other shard holds when a
    /// turn's message or exit signal is added to it (contract 08 §8).
    pub max_outbox_messages: usize,
    /// The most bytes the terms of those records encode to together.
    pub max_outbox_bytes: usize,
    /// The most monitors one actor holds (contract 05 §4.5).
    pub max_monitors: usize,
    /// The most bytes a durable actor's continuation encodes to (contract
    /// 06 §4.5).
    pub max_state_bytes: usize,
    /// How many actors the shard keeps in its memory, if it has a store:
    /// while there are more, the durable actors that have waited longest
    /// are dropped from it (contract 06 §8). An actor that does not wait,
    /// and a volatile one, is never dropped, so there can be more.
    pub max_loaded: usize,
    /// After how many milliseconds of waiting a durable actor is dropped
    /// from memory whatever room there is.
    pub passivate_after: u64,
    /// The bytes the actors of the shard may hold together
    /// (specification §7.6), as [`Shard::memory`] counts them.
    pub shard_bytes: usize,
    /// The most records of a trace the shard holds between two calls
    /// of [`Shard::traced`] (contract 10 §5.3).
    pub max_trace_records: usize,
    /// The level of the deployment as its host says it at this opening
    /// (contract 10 §6.2): the shard writes the forms of it and of none
    /// after it. One of [`LEVELS`].
    pub level: u32,
    /// The most requests of one actor that are unanswered (contract 09
    /// §6).
    pub max_actor_requests: usize,
    /// The most requests of the shard that are unanswered.
    pub max_requests: usize,
    /// The most bytes the arguments of those encode to together.
    pub max_request_bytes: usize,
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
            max_message_bytes: 1 << 20,
            max_mailbox_messages: 10_000,
            max_mailbox_bytes: 8 << 20,
            max_turn_messages: 100_000,
            max_turn_message_bytes: 8 << 20,
            max_outbox_messages: 10_000,
            max_outbox_bytes: 8 << 20,
            max_monitors: 10_000,
            max_state_bytes: 8 << 20,
            max_loaded: 1 << 12,
            passivate_after: 60_000,
            // Some 1.7 times as much was the size of the Wasm memory when
            // a shard was full (`platform.md` §15), within 128 MB.
            shard_bytes: 48 << 20,
            max_trace_records: 1 << 15,
            level: LEVELS.0,
            max_actor_requests: 16,
            max_requests: 1024,
            max_request_bytes: 8 << 20,
        }
    }
}

/// One counter of serial numbers (contract 05 §7). Serials are issued from
/// a reserved block; `bound` is what the store must hold before any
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

    /// The bound after the next block.
    fn further(&self) -> u64 {
        self.bound.saturating_add(SERIAL_BLOCK).min(self.end)
    }

    /// Whether less than half a block is reserved, and there is more to
    /// reserve.
    fn is_low(&self) -> bool {
        self.bound < self.end && self.bound.saturating_sub(self.next) < SERIAL_BLOCK / 2
    }
}

/// The shard's serial numbers for Pids, References and Capabilities.
#[derive(Debug)]
pub(crate) struct Serials {
    pids: Counter,
    references: Counter,
    capabilities: Counter,
}

/// The counters, in the order of [`Serials::counters`], by the names of
/// their rows (contract 06 §5.1).
const COUNTERS: [&str; 3] = ["pids", "references", "capabilities"];

impl Serials {
    /// Counters that begin at 1. A local Pid is held in a word with its
    /// serial, so Pid serials end where a word's payload does.
    fn new() -> Self {
        Self {
            pids: Counter::new(1, MAX_PAYLOAD),
            references: Counter::new(1, u64::MAX),
            capabilities: Counter::new(1, u64::MAX),
        }
    }

    fn counter(&mut self, kind: Kind) -> &mut Counter {
        match kind {
            Kind::Pid => &mut self.pids,
            Kind::Reference => &mut self.references,
            Kind::Capability => &mut self.capabilities,
        }
    }

    fn counters(&mut self) -> [&mut Counter; 3] {
        [&mut self.pids, &mut self.references, &mut self.capabilities]
    }

    /// The serial the next reference gets. Every reference that exists has
    /// a smaller one.
    fn next_reference(&self) -> u64 {
        self.references.next
    }
}

/// Which counter a serial is taken from.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Pid,
    Reference,
    Capability,
}

/// Where serials come from, for a turn or for an input: the counters, and
/// the store their bounds are reserved in (contract 06 §6.3).
#[derive(Debug)]
pub(crate) struct Issuer<'a> {
    serials: &'a mut Serials,
    storage: &'a mut Storage,
    atoms: &'a AtomTable,
    /// The shard's time, and how many records it holds: what a commit
    /// writes and notes.
    now: u64,
    records: usize,
    /// Whether the shard is settled, so that a transaction can end here.
    settled: bool,
}

impl Issuer<'_> {
    pub(crate) fn pid(&mut self) -> Option<NonZeroU64> {
        self.issue(Kind::Pid)
    }

    pub(crate) fn reference(&mut self) -> Option<NonZeroU64> {
        self.issue(Kind::Reference)
    }

    fn capability(&mut self) -> Option<NonZeroU64> {
        self.issue(Kind::Capability)
    }

    /// The time the shard was last told.
    pub(crate) fn now(&self) -> u64 {
        self.now
    }

    /// Whether the store has failed, here or before: then there is no
    /// serial because the shard has stopped, and the actor that asked
    /// runs no further (contract 06 §9.1).
    pub(crate) fn has_stopped(&self) -> bool {
        self.storage.stopped.get().is_some()
    }

    /// The next serial of a counter. With a store it is below a bound
    /// that a committed transaction holds: if none is reserved, the next
    /// block is, in a transaction that ends here. That cannot be while
    /// the shard is not settled; then, and when the counter has come to
    /// its end or the store fails, there is no serial.
    fn issue(&mut self, kind: Kind) -> Option<NonZeroU64> {
        let Counter { next, bound, end } = *self.serials.counter(kind);
        if next >= end {
            return None;
        }
        if next >= bound {
            if self.storage.store.is_none() {
                // Without a store a reservation holds as soon as it is
                // made.
                for counter in self.serials.counters() {
                    if counter.next >= counter.bound {
                        counter.bound = counter.further();
                    }
                }
            } else if self.settled {
                self.storage
                    .commit(self.serials, self.atoms, self.now, self.records, true);
            }
            if next >= self.serials.counter(kind).bound || self.storage.stopped.get().is_some() {
                return None;
            }
        }
        self.serials.counter(kind).next += 1;
        NonZeroU64::new(next)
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
        /// A durable child's continuation at its start; empty otherwise.
        state: Vec<u8>,
        /// What joins the child to its spawner from the start.
        bond: Bond,
    },
    /// Give an actor a name.
    Register { name: u32, serial: NonZeroU64 },
    /// Take a name away.
    Unregister(u32),
    /// Deliver a message.
    Send {
        to: Id,
        /// Its RTF document.
        bytes: Vec<u8>,
        /// The reference a `RECEIVE_REF` finds it by, if it has one.
        key: Option<Id>,
    },
    /// Link the actor with another.
    Link(Id),
    /// Remove its link with another.
    Unlink(Id),
    /// Monitor `target` under `reference`.
    Monitor { reference: Id, target: Id },
    /// Remove the monitor it holds under this reference.
    Demonitor(Id),
    /// Send an exit signal.
    Signal { to: Id, reason: Reason },
    /// Trap exits from this commit on, or stop.
    TrapExit(bool),
    /// Be of this release (`REBIND`, contract 05 §10.1).
    Rebind,
    /// Ask the host (contract 09 §3.4).
    Request {
        /// The Reference the call gave.
        reference: Id,
        function: host::Function,
        /// Its class and its time, as the instruction found them.
        checked: host::Checked,
        /// The number of the turn, and the place of the call among its
        /// asynchronous calls.
        turn: u64,
        index: u32,
        /// The name of the resource.
        name: String,
        /// The arguments after the capability, encoded.
        arguments: Vec<u8>,
    },
}

/// What joins a child to its spawner from the moment it exists (contract
/// 05 §5.3).
#[derive(Debug, Clone, Copy)]
pub(crate) enum Bond {
    /// Nothing: `SPAWN`.
    None,
    /// A link: `SPAWN_LINK`.
    Link,
    /// The spawner's monitor under this reference: `SPAWN_MONITOR`.
    Monitor(Id),
}

/// What a turn in progress has done to the registry of names and to the
/// set of actors, as its own actor sees it before the commit (contract 05
/// §6).
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// Names the turn has given (`Some`) or taken away (`None`).
    names: BTreeMap<u32, Option<NonZeroU64>>,
    /// The actors the turn has given a name that it has not taken away
    /// again, with that name.
    given: BTreeMap<NonZeroU64, u32>,
    /// The actors the turn has spawned.
    born: BTreeSet<NonZeroU64>,
}

/// An exit reason as it travels to links and monitors (contract 05 §4.1):
/// the RTF encoding of the term, without a version byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason(Arc<[u8]>);

impl Reason {
    /// The reason that is the atom `name`.
    pub(crate) fn atom(name: &str) -> Self {
        Self(atom_bytes(name).into())
    }

    /// The reason whose term encodes to `term`.
    pub(crate) fn encoded(term: Vec<u8>) -> Self {
        Self(term.into())
    }

    /// The reason `{nocatch, Thrown}`, from the encoding of `Thrown`.
    fn nocatch(thrown: &[u8]) -> Self {
        let mut term = tuple_head(2);
        term.extend_from_slice(&atom_bytes("nocatch"));
        term.extend_from_slice(thrown);
        Self(term.into())
    }

    /// Whether the reason is the atom `name`.
    #[must_use]
    pub fn is(&self, name: &str) -> bool {
        matches!(
            &*self.0,
            [tag, length, rest @ ..]
                if *tag == TermType::Atom.tag()
                    && usize::from(*length) == name.len()
                    && rest == name.as_bytes()
        )
    }

    /// The reason as a term.
    #[must_use]
    pub fn term(&self) -> Option<Term> {
        let mut document = alloc::vec![VERSION];
        document.extend_from_slice(&self.0);
        decode_document(&document, &DecodeOptions::new(Context::Storage, usize::MAX)).ok()
    }
}

/// The encoding of the atom `name`, which is one of the short names the
/// runtime itself uses.
fn atom_bytes(name: &str) -> Vec<u8> {
    let mut bytes = alloc::vec![
        TermType::Atom.tag(),
        u8::try_from(name.len()).unwrap_or(u8::MAX)
    ];
    bytes.extend_from_slice(name.as_bytes());
    bytes
}

/// The beginning of the encoding of a tuple of `count` elements, fewer
/// than 128.
fn tuple_head(count: u8) -> Vec<u8> {
    alloc::vec![TermType::Tuple.tag(), count]
}

/// The beginning of the document of the message a signal or a monitor
/// becomes: a tuple of `tag`, the identities, and the reason, without the
/// reason, which is its last element and is put there when the message is
/// taken.
fn notice(tag: &str, identities: &[Term]) -> Vec<u8> {
    let mut document = alloc::vec![VERSION];
    document.extend_from_slice(&tuple_head(
        u8::try_from(identities.len() + 2).unwrap_or(u8::MAX),
    ));
    document.extend_from_slice(&atom_bytes(tag));
    for identity in identities {
        // An identity always encodes for storage.
        let _ = encode_term(identity, Context::Storage, usize::MAX, &mut document);
    }
    document
}

/// A signal on its way to an actor of this shard.
#[derive(Debug)]
enum Signal {
    /// An exit signal (contract 05 §4.2, §4.3). `sent` says that an
    /// `EXIT_SIGNAL` made it, and not the exit of a linked actor.
    Exit {
        to: NonZeroU64,
        from: Id,
        reason: Reason,
        sent: bool,
    },
    /// The `'DOWN'` of a monitor.
    Down {
        to: NonZeroU64,
        reference: Id,
        pid: Id,
        reason: Reason,
    },
}

/// What a shard slice is charged for telling one actor of an exit, or
/// for undoing one monitor that the actor which exited held.
pub const TOLD_REDUCTIONS: u64 = 4;

/// What a shard slice is charged for a signal it handles: a message put
/// in a mailbox, or an actor ended.
pub const SIGNAL_REDUCTIONS: u64 = 12;

/// How many actors one call drops from memory, at most (contract 06
/// §8.3: what a host does of it in one event is bounded).
const DROPPED: usize = 64;

/// What a record of another shard costs the shard slice when it is
/// applied (contract 08 §6.2), beside what its length costs.
pub const RECORD_REDUCTIONS: u64 = 12;
/// What a record costs that is passed over, because it was applied
/// before.
pub const PASSED_REDUCTIONS: u64 = 1;
/// Bytes of a record that are read for one reduction, as the RTF decoder
/// reads them.
const RECORD_BYTES_PER_REDUCTION: usize = 32;

/// A channel (contract 08 §2): the records the shard holds for another
/// shard, the oldest first.
#[derive(Debug, Default)]
struct Channel {
    /// Each with its position, and its body as it is stored and sent.
    records: VecDeque<(Position, Vec<u8>)>,
    /// How many of them, from the oldest on, have a row of `outbox`. The
    /// rest are in memory only, and are the end of the channel (§2.3).
    /// A shard without a store counts the same, and has no rows.
    stored: usize,
    /// What the terms of the records count together (§8,
    /// [`channel::term_bytes`]): of those that are in memory only, which
    /// is held against the shard's budget, and of all.
    bytes: (usize, usize),
}

/// A batch that was taken and is not yet applied (contract 08 §6).
#[derive(Debug)]
struct Incoming {
    /// The shard that sent it.
    from: u32,
    bytes: Vec<u8>,
    /// The records that are still to be applied: the position of each,
    /// and where its body is in `bytes`.
    records: VecDeque<(Position, core::ops::Range<usize>)>,
}

/// Why a message is not put in a mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    NoActor,
    MailboxFull,
    /// The shard's budget has no room for it.
    Budget,
    /// The atom table has no room for its atoms.
    Atoms,
    Stopped,
}

/// A commit that is under way: the effects of a turn of `serial` that
/// are still to be applied, in order.
#[derive(Debug)]
struct Commit {
    serial: NonZeroU64,
    effects: alloc::vec::IntoIter<Effect>,
    /// Whether effects are still applied. Until they all are, an exit
    /// signal for `serial` is held (contract 05 §4.8).
    open: bool,
    after: After,
    /// The time the shard knew when the commit began: that of every
    /// request of the turn (contract 09 §5.4), in however many pieces
    /// its effects are applied.
    now: u64,
    /// What the children among the effects count for the budget until
    /// they are born ([`Process::born_bytes`]), which [`Shard::memory`]
    /// holds.
    unborn: u64,
}

/// What follows a commit.
#[derive(Debug)]
enum After {
    /// The actor goes on to its receive.
    Receive {
        reference: Option<Id>,
        timeout: Timeout,
    },
    /// The actor is gone: it was its last turn. `at` is where the record
    /// of the exit goes, before those of what the turn did.
    Exit { exit: Exit, at: usize },
}

/// An actor that has exited, and whom that is still to be told.
#[derive(Debug)]
struct Telling {
    pid: Id,
    /// Whether it was durable.
    durable: bool,
    reason: Reason,
    /// The actors it was linked with that have not been told.
    links: BTreeSet<Id>,
    /// The monitors on it that have not been told.
    watchers: BTreeMap<u64, NonZeroU64>,
    /// Those that actors of other shards hold, which have not been told.
    far: BTreeMap<Id, NonZeroU64>,
    /// The monitors it held that their targets still know of.
    monitors: BTreeMap<u64, Id>,
    /// The reason as a document for another shard (contract 08 §3.1),
    /// once one was told.
    abroad: Option<Vec<u8>>,
}

/// What the actor instructions of a running process act on.
#[derive(Debug)]
pub(crate) struct Turn<'a> {
    /// The running actor's Pid.
    pub(crate) pid: Word,
    pub(crate) serials: Issuer<'a>,
    pub(crate) effects: &'a mut Vec<Effect>,
    /// Actors the shard can still admit.
    pub(crate) free: &'a mut usize,
    /// What the actors the turn has spawned hold, in bytes.
    pub(crate) spawned: &'a mut u64,
    /// Whether the host gives a module that is asked for.
    pub(crate) fetches: bool,
    /// What the shard's budget left when the slice began, in bytes
    /// (specification §7.6), and what the turn had sent and spawned
    /// then: what it sends and spawns after is held against the rest.
    pub(crate) room: u64,
    pub(crate) base: u64,
    /// The memory limit of a new actor.
    pub(crate) child_words: usize,
    /// The most bytes a durable child's continuation encodes to.
    pub(crate) max_state_bytes: usize,
    /// The registry of names, as the actor sees it (contract 05 §6).
    pub(crate) names: &'a BTreeMap<u32, NonZeroU64>,
    /// The same, by actor.
    pub(crate) named: &'a BTreeMap<NonZeroU64, u32>,
    /// The actors of the shard.
    pub(crate) live: &'a BTreeSet<NonZeroU64>,
    /// What the turn has changed of these, for its own actor's view.
    pub(crate) changes: &'a mut Changes,
    pub(crate) max_message_bytes: usize,
    /// How many messages the turn has sent and what they encode to
    /// together, and the most it may.
    pub(crate) sent: &'a mut (usize, usize),
    pub(crate) max_sent: (usize, usize),
    /// How many monitors the turn has made, and how many it may: those
    /// the actor may hold, less those it held when the slice began.
    pub(crate) monitored: &'a mut usize,
    pub(crate) max_monitored: usize,
    /// The resources of the shard, its capabilities and its host.
    pub(crate) grants: &'a mut Grants,
    /// The number of the turn (contract 05 §2.1).
    pub(crate) number: u64,
    /// The asynchronous host calls the turn has made, and what their
    /// arguments encode to together.
    pub(crate) asking: &'a mut (usize, usize),
    /// The unanswered requests that were committed when the slice
    /// began: the actor's, the shard's, and the bytes of the shard's;
    /// and the most of each (contract 09 §6).
    pub(crate) asked: (usize, usize, usize),
    pub(crate) max_asked: (usize, usize, usize),
    /// Where the host calls that pass their checks are noted, for a
    /// trace of them (contract 10 §5.2): the function, and the
    /// Reference of a request or 0.
    pub(crate) calls: Option<&'a mut Vec<(u8, u64)>>,
}

/// The actors of a shard and its registry of names (contract 05 §6), in
/// memory or not: of an actor that is in memory what the shard holds,
/// and of any other what its rows say (contract 06 §8.3).
#[derive(Debug, Clone, Copy)]
struct Known<'a> {
    names: &'a BTreeMap<u32, NonZeroU64>,
    named: &'a BTreeMap<NonZeroU64, u32>,
    live: &'a BTreeSet<NonZeroU64>,
    storage: &'a Storage,
    atoms: &'a AtomTable,
}

impl Known<'_> {
    /// Whether there is an actor `serial`.
    fn alive(&self, serial: NonZeroU64) -> bool {
        self.live.contains(&serial) || self.storage.holds(serial)
    }

    /// The actor that has the name `name`.
    fn holder(&self, name: u32) -> Option<NonZeroU64> {
        match self.names.get(&name) {
            Some(holder) => Some(*holder),
            None => self.storage.holder(self.atoms.name(name)?),
        }
    }

    /// The name of the actor `serial`.
    fn name(&self, serial: NonZeroU64) -> Option<u32> {
        if self.live.contains(&serial) {
            return self.named.get(&serial).copied();
        }
        let name = self.storage.name_of(serial)?;
        self.atoms.lookup(core::str::from_utf8(&name).ok()?)
    }
}

impl Changes {
    /// The actor that holds `name`, with these changes made to the
    /// registry.
    fn holder(&self, known: &Known, name: u32) -> Option<NonZeroU64> {
        match self.names.get(&name) {
            Some(changed) => *changed,
            None => known.holder(name),
        }
    }

    /// Whether `serial` has a name, with these changes made to the
    /// registry. The name it has there counts unless the turn has taken
    /// that name away: what others did to the registry since is seen.
    fn is_named(&self, known: &Known, serial: NonZeroU64) -> bool {
        self.given.contains_key(&serial)
            || known
                .name(serial)
                .is_some_and(|name| !self.names.contains_key(&name))
    }

    /// Gives `name` to `serial`.
    fn give(&mut self, name: u32, serial: NonZeroU64) {
        self.names.insert(name, Some(serial));
        self.given.insert(serial, name);
    }

    /// Takes `name` away from `holder`.
    fn take(&mut self, name: u32, holder: NonZeroU64) {
        self.names.insert(name, None);
        if self.given.get(&holder) == Some(&name) {
            self.given.remove(&holder);
        }
    }
}

impl Turn<'_> {
    /// What the shard's budget leaves for the messages and the actors
    /// the turn makes from here, in bytes.
    pub(crate) fn left(&self) -> u64 {
        let made = u64::try_from(self.sent.1)
            .unwrap_or(u64::MAX)
            .saturating_add(*self.spawned);
        self.room.saturating_sub(made.saturating_sub(self.base))
    }

    /// The actors and the names as they are without the turn.
    fn known(&self) -> Known<'_> {
        Known {
            names: self.names,
            named: self.named,
            live: self.live,
            storage: &*self.serials.storage,
            atoms: self.serials.atoms,
        }
    }

    /// The actor that holds `name`, as the running actor sees it.
    pub(crate) fn whereis(&self, name: u32) -> Option<NonZeroU64> {
        self.changes.holder(&self.known(), name)
    }

    /// Notes that the turn has spawned `serial`.
    pub(crate) fn bear(&mut self, serial: NonZeroU64) {
        self.changes.born.insert(serial);
    }

    /// `REGISTER` at the instruction (contract 05 §6): whether `name` can
    /// be given to `serial` in the running actor's view. If so it is
    /// given there.
    pub(crate) fn register(&mut self, name: u32, serial: NonZeroU64) -> bool {
        let known = self.known();
        let live = self.changes.born.contains(&serial) || known.alive(serial);
        if !live || self.whereis(name).is_some() || self.changes.is_named(&known, serial) {
            return false;
        }
        self.changes.give(name, serial);
        true
    }

    /// `UNREGISTER` at the instruction: whether `name` is registered in
    /// the running actor's view. If so it is taken away there.
    pub(crate) fn unregister(&mut self, name: u32) -> bool {
        let Some(holder) = self.whereis(name) else {
            return false;
        };
        self.changes.take(name, holder);
        true
    }
}

/// A message in a mailbox.
#[derive(Debug)]
struct Message {
    /// Its RTF document, or the beginning of it if `reason` ends it.
    bytes: Vec<u8>,
    /// The reason that is the last element of an `'EXIT'` or a `'DOWN'`.
    /// It is shared by all that are told of one exit, and joined to the
    /// rest only when the message is taken: however many are told, the
    /// reason is in memory once.
    reason: Option<Reason>,
    /// The reference that is its element at index 1, if it is a tuple with
    /// one there: what `RECEIVE_REF` looks for (contract 05 §3.3).
    key: Option<Id>,
    /// The serial the shard's next reference would get when the message
    /// arrived. A message cannot contain a reference of this shard with
    /// that serial or a greater one: it did not exist yet.
    stamp: u64,
    /// For a durable actor's message: how many messages the shard had
    /// stored before it, which is where its row is (contract 06 §5.5).
    arrival: u64,
}

impl Message {
    /// The size the message counts as in its mailbox.
    fn size(&self) -> usize {
        size(&self.bytes).saturating_add(self.reason.as_ref().map_or(0, |reason| reason.0.len()))
    }
}

/// The size a document counts as (contract 02 §6.1): without its version
/// byte.
fn size(document: &[u8]) -> usize {
    document.len().saturating_sub(1)
}

/// How many atoms of `term` the table does not hold yet.
fn new_atoms(term: &Term, atoms: &AtomTable) -> usize {
    let mut new = BTreeSet::new();
    let mut terms = alloc::vec![term];
    while let Some(term) = terms.pop() {
        match term {
            Term::Atom(atom) if atoms.lookup(atom.as_str()).is_none() => {
                new.insert(atom.as_str());
            }
            Term::Tuple(tuple) => terms.extend(tuple.elements()),
            Term::List(list) => terms.extend(list.elements()),
            Term::Map(map) => {
                terms.extend(map.pairs().iter().flat_map(|(key, value)| [key, value]));
            }
            Term::Closure(closure) => terms.extend(closure.captured()),
            _ => {}
        }
    }
    new.len()
}

/// The reference a `RECEIVE_REF` finds `message` by.
fn key(message: &Term) -> Option<Id> {
    match message {
        Term::Tuple(tuple) => match tuple.elements().get(1) {
            Some(Term::Reference(id)) => Some(*id),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a receive for `reference` takes a message with `key`.
fn takes(reference: Option<Id>, key: Option<Id>) -> bool {
    reference.is_none_or(|reference| key == Some(reference))
}

/// Messages looked at for one reduction while a mailbox is searched.
const MESSAGES_PER_REDUCTION: usize = 16;
/// What taking a message out of the mailbox costs besides finding it and
/// decoding it: giving it to the actor, and the room it had.
const TAKEN_REDUCTIONS: u64 = 10;
/// Messages moved for one reduction when one is taken from the middle.
const MOVED_PER_REDUCTION: usize = 16;

/// Where an actor is between its turns.
#[derive(Debug, Clone, Copy)]
enum Phase {
    /// In a turn.
    Running,
    /// In front of a receive, its turn committed: the mailbox is being
    /// searched from message `next` on.
    Looking {
        reference: Option<Id>,
        until: Until,
        next: usize,
    },
    /// In front of a receive, with nothing in the mailbox that it takes.
    /// Not in a run queue. `timer` is when its timeout expires, and is
    /// then in the shard's timers. `since` is the shard's time when it
    /// began to wait.
    Waiting {
        reference: Option<Id>,
        timer: Option<u64>,
        since: u64,
    },
    /// Its last turn is committing. To a signal it is gone already.
    Ending,
    /// Loaded while a recovery is not finished (contract 06 §7.3): where
    /// its last commit left it, in no run queue and with no timer,
    /// whatever arrives.
    Parked { place: Place },
}

/// How long an actor that finds nothing in its mailbox waits.
#[derive(Debug, Clone, Copy)]
enum Until {
    /// Not at all.
    Now,
    /// Until the shard's time is this.
    At(u64),
    /// Until a message arrives.
    Never,
}

/// What a shard says of its load ([`Shard::busy`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy {
    /// The actors that are runnable.
    pub runnable: usize,
    /// The shard's time since which the actor that has been runnable
    /// longest without a slice has been so; none when none is runnable.
    pub since: Option<u64>,
    /// The requests of host calls that are unanswered.
    pub requests: usize,
}

/// What a search of the mailbox came to.
enum Looked {
    Found(usize),
    Nothing,
    /// The budget is spent; the search goes on from here.
    Cut(usize),
}

#[derive(Debug)]
struct Actor {
    /// Its Pid, as a word.
    pid: Word,
    process: Process,
    priority: Priority,
    /// Whether it is durable (contract 05 §5.1).
    durable: bool,
    /// A durable actor's continuation as its last commit left it (contract
    /// 06 §4). Empty for a volatile actor.
    state: Vec<u8>,
    /// The continuation of the turn that is committing: it is the actor's
    /// when the commit is complete.
    written: Option<Vec<u8>>,
    /// What the store holds of a durable actor.
    stored: Stored,
    /// Whether the process is as the actor's continuation has it: nothing
    /// has run since that was written.
    clean: bool,
    /// A durable actor whose turn has reached its receive: what the
    /// receive waits for, and the storing that is the turn's last work
    /// (contract 06 §4.5).
    settling: Option<Box<(Option<Id>, Timeout, Settle)>>,
    /// The effects of the turn in progress.
    effects: Vec<Effect>,
    /// Reductions the turn in progress has spent, over all its slices.
    turn_reductions: u64,
    /// How many turns have committed (contract 05 §2.1).
    turn: u64,
    phase: Phase,
    mailbox: VecDeque<Message>,
    /// The sizes of the messages in the mailbox, and of the one the current
    /// turn took: that one counts until the turn commits (contract 05
    /// §2.3).
    mailbox_bytes: usize,
    /// The size of the message the current turn took.
    taken: Option<usize>,
    /// Where the row of that message is, if the actor is durable.
    consumed: Option<u64>,
    /// What the turn in progress has changed of names and actors.
    changes: Changes,
    /// Messages that arrived while the actor waited and were looked at and
    /// left: the actor pays for them when it next runs.
    unpaid: usize,
    /// The messages the turn in progress has sent: how many, and their
    /// sizes together.
    sent: (usize, usize),
    /// The actors it is linked with (contract 05 §4.4).
    links: BTreeSet<Id>,
    /// The monitors it holds: the serial of each one's reference, and its
    /// target (§4.5).
    monitors: BTreeMap<u64, Id>,
    /// The monitors on it: the serial of each one's reference, and the
    /// actor that holds it.
    watchers: BTreeMap<u64, NonZeroU64>,
    /// The monitors that actors of other shards hold on it (contract 08
    /// §4.2): the reference of each, which is one of that shard, and the
    /// serial of the actor of that shard that holds it.
    far: BTreeMap<Id, NonZeroU64>,
    /// How many of its unlinks each actor of another shard has not
    /// answered (contract 08 §4.2): until then a link of that actor is
    /// passed over.
    unlinks: BTreeMap<Id, u32>,
    /// Whether it traps exits, as its last commit left it (§4.6).
    trap_exit: bool,
    /// The monitors the turn in progress has made.
    monitored: usize,
    /// The asynchronous host calls the turn in progress has made, and
    /// what their arguments encode to together.
    asking: (usize, usize),
    /// What the actors the turn in progress has spawned hold until it
    /// commits, in bytes.
    spawned: u64,
    /// What [`Shard::memory`] counts of it.
    counted: (u64, u64),
    /// What is left of the slice in which it asked the shard what an
    /// actor or itself is: it has that, and no new slice, when it runs
    /// again at the front of its queue (contract 10 §4).
    rest: Option<u64>,
}

impl Actor {
    /// What the actor holds, in bytes, as the shard counts it: the part
    /// that its admission checks count, and all of it (specification
    /// §7.6). Words count eight bytes and messages and continuations what
    /// they encode to, so the count is the same on every platform. A
    /// durable actor that is as its continuation has it counts nothing
    /// in the first: whether it is in memory then is the shard's choice
    /// (contract 06 §8).
    fn figures(&self) -> (u64, u64) {
        let bytes = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
        let live = bytes(self.process.held_words())
            .saturating_mul(8)
            .saturating_add(bytes(self.mailbox_bytes))
            .saturating_add(bytes(self.sent.1))
            .saturating_add(self.spawned)
            .saturating_add(self.process.spawning_bytes());
        let held = live
            .saturating_add(bytes(self.state.len()))
            .saturating_add(bytes(self.written.as_ref().map_or(0, Vec::len)));
        let pinned = if self.durable && self.clean { 0 } else { live };
        (pinned, held)
    }
}

/// What the store holds of one actor, as far as the next write depends on
/// it.
#[derive(Debug, Clone, Copy, Default)]
struct Stored {
    /// How many pieces its continuation is stored in.
    pieces: u32,
    /// The time of its `due` row, if it has one.
    due: Option<u64>,
    /// The time its `actor` row says it waits until.
    until: Option<u64>,
    /// The wait record of its `actor` row (contract 06 §5.3): an
    /// incarnation, what was carried, and what is unpaid.
    wait: (u64, u64, u64),
    /// How many rows a volatile actor has: one for each link and monitor
    /// with a durable actor of the shard, or with an actor of another
    /// shard (contract 08 §7.3).
    rows: usize,
}

/// What is known of an actor whose rows could not be read.
#[derive(Debug)]
struct Unreadable {
    /// The exit reason (contract 06 §9.3).
    error: &'static str,
    /// The bytes of its `actor` row.
    row: Vec<u8>,
    /// The text of its name, if its rows give it one.
    name: Option<Vec<u8>>,
}

/// The links and monitors an actor's rows of contract 06 §5.6 give it.
#[derive(Debug, Default)]
struct Relations {
    links: BTreeSet<Id>,
    monitors: BTreeMap<u64, Id>,
    watchers: BTreeMap<u64, NonZeroU64>,
    far: BTreeMap<Id, NonZeroU64>,
    unlinks: BTreeMap<Id, u32>,
    /// The text of its name.
    name: Option<Vec<u8>>,
    /// Whether every row was one of §5.6.
    sound: bool,
}

impl Relations {
    /// Reads the rows of the actor `pid`: what follows the serial in
    /// each key, and the value.
    fn read(pid: Id, rows: &[Row]) -> Self {
        let mut relations = Self {
            sound: true,
            ..Self::default()
        };
        for (rest, value) in rows {
            let read = match rest.split_first() {
                Some((&rows::LINK, rest)) => rows::key_id(rest)
                    .filter(|peer| value.is_empty() && *peer != pid)
                    .map(|peer| relations.links.insert(peer)),
                Some((&rows::MONITOR, rest)) => <[u8; 8]>::try_from(rest)
                    .ok()
                    .map(u64::from_be_bytes)
                    .filter(|reference| *reference != 0)
                    .zip(rows::read_one_id(value))
                    .map(|(reference, target)| {
                        relations.monitors.insert(reference, target).is_none()
                    }),
                // A monitor is held under a reference of its holder's
                // shard.
                Some((&rows::WATCHER, rest)) => rows::key_id(rest)
                    .zip(rows::read_one_id(value))
                    .filter(|(reference, holder)| reference.shard == holder.shard)
                    .map(|(reference, holder)| {
                        if holder.shard == pid.shard {
                            relations
                                .watchers
                                .insert(reference.serial.get(), holder.serial)
                                .is_none()
                        } else {
                            relations.far.insert(reference, holder.serial).is_none()
                        }
                    }),
                Some((&rows::UNLINKS, rest)) => rows::key_id(rest)
                    .filter(|peer| peer.shard != pid.shard)
                    .zip(rows::numbers::<1>(value))
                    .and_then(|(peer, [count])| {
                        let count = u32::try_from(count).ok().filter(|count| *count > 0)?;
                        Some(relations.unlinks.insert(peer, count).is_none())
                    }),
                Some((&rows::NAMED, [])) if relations.name.is_none() => {
                    relations.name = Some(value.clone());
                    Some(true)
                }
                _ => None,
            };
            relations.sound &= read.is_some();
        }
        relations
    }
}

/// The names of the atoms of `atoms` from index `from` on, in order.
fn names(atoms: &AtomTable, from: usize) -> impl Iterator<Item = &str> {
    (from..atoms.len()).filter_map(|index| atoms.name(u32::try_from(index).ok()?))
}

/// The shard's store, and what the shard knows of it.
#[derive(Debug, Default)]
struct Storage {
    store: Option<Box<dyn Store>>,
    /// Why the shard has stopped: an operation of the store failed
    /// (contract 06 §9.1).
    stopped: Cell<Option<StoreError>>,
    /// Whether a transaction is open.
    open: bool,
    /// How many messages the shard has ever stored.
    arrivals: u64,
    /// How many of the shard's records that nobody has taken yet are of
    /// transactions that were committed.
    recorded: usize,
    /// How many durable actors are alive.
    durable: u64,
    /// How often the shard has been activated over its store.
    incarnation: u64,
    /// How many of the atoms of the shard's table have a row.
    atoms: usize,
    /// How many of those [`Shard::check_stored`] has found there: no row
    /// of an atom is ever deleted, so it looks at each once.
    checked: Cell<usize>,
    /// The `clock` row as it was last written: the time, the messages
    /// ever stored, the durable actors.
    clock: (u64, u64, u64),
    /// The format the store has when the open transaction has ended
    /// (contract 08 §7.5), and the one its `format` row says.
    format: (u64, u64),
    /// How many records for other shards the shard has made in this
    /// incarnation (contract 08 §2.1), and how many of them are of
    /// transactions that were committed.
    made: (u64, u64),
    /// The marks of the channels of other shards (contract 08 §2.2), as
    /// far as they were read or moved.
    marks: BTreeMap<u32, Position>,
    /// The shards whose `inbox` rows are behind their marks.
    unwritten: BTreeSet<u32>,
}

impl Storage {
    /// Does one write, unless there is no store or the shard has
    /// stopped. A failure stops the shard.
    fn write(&mut self, write: impl FnOnce(&mut dyn Store) -> Result<(), StoreError>) {
        if self.stopped.get().is_some() {
            return;
        }
        if let Some(store) = &mut self.store {
            self.open = true;
            if let Err(error) = write(&mut **store) {
                self.stopped.set(Some(error));
            }
        }
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) {
        self.write(|store| store.put(table, key, value));
    }

    /// The shard stops for `error`, if it has not stopped yet.
    fn fail(&self, error: StoreError) {
        if self.stopped.get().is_none() {
            self.stopped.set(Some(error));
        }
    }

    /// Does one read. A failure stops the shard, like that of a write
    /// (contract 06 §9.1).
    fn read<T>(
        &self,
        read: impl FnOnce(&dyn Store) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let result = match (&self.store, self.stopped.get()) {
            (_, Some(error)) => Err(error),
            (Some(store), None) => read(&**store),
            (None, None) => Err(StoreError::Failed),
        };
        if let Err(error) = result {
            self.fail(error);
        }
        result
    }

    /// The first row of `table` at or after `from`.
    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.read(|store| store.next(table, from))
    }

    /// The `actor` row of the actor `serial` (contract 06 §5.3).
    fn actor(&self, serial: NonZeroU64) -> Result<Option<Vec<u8>>, StoreError> {
        self.read(|store| store.get(rows::ACTOR, &rows::actor(serial.get())))
    }

    /// Whether the store has an actor `serial` (contract 06 §5.3):
    /// asked of one that is not in memory.
    fn holds(&self, serial: NonZeroU64) -> bool {
        self.store.is_some() && self.actor(serial).is_ok_and(|row| row.is_some())
    }

    /// The actor the registry's rows give the name `name` (06 §5.6).
    fn holder(&self, name: &str) -> Option<NonZeroU64> {
        if self.store.is_none() || !crate::store::is_key(name.as_bytes()) {
            return None;
        }
        let holder = self
            .read(|store| store.get(rows::NAME, name.as_bytes()))
            .ok()
            .flatten()?;
        let [serial] = rows::numbers(&holder)?;
        NonZeroU64::new(serial)
    }

    /// The text of the name the rows of the actor `serial` give it.
    fn name_of(&self, serial: NonZeroU64) -> Option<Vec<u8>> {
        self.store.as_ref()?;
        let key = rows::relation(serial.get(), rows::NAMED);
        self.read(|store| store.get(rows::RELATION, &key))
            .ok()
            .flatten()
    }

    /// Every row of `table` that belongs to the actor `serial`: what
    /// follows the serial in its key, and its value.
    fn rows_of(&self, table: &str, serial: u64) -> Result<Vec<Row>, StoreError> {
        let mut found = Vec::new();
        let mut from = rows::actor(serial);
        while let Some((key, value)) = self.next(table, &from)? {
            match rows::split(&key) {
                Some((owner, rest)) if owner == serial => found.push((rest.to_vec(), value)),
                _ => break,
            }
            from = key;
            from.push(0);
        }
        Ok(found)
    }

    fn delete(&mut self, table: &str, key: &[u8]) {
        self.write(|store| store.delete(table, key));
    }

    /// Deletes every row of `table` that belongs to the actor `serial`.
    fn delete_actor(&mut self, table: &str, serial: u64) {
        let (from, to) = (rows::actor(serial), rows::after(serial));
        self.write(|store| store.delete_range(table, &from, to.as_deref()));
    }

    /// Stores the continuation `state` of `serial`, which was stored in
    /// `before` pieces (contract 06 §5.4). Returns how many it is in now.
    fn put_state(&mut self, serial: u64, state: &[u8], before: u32) -> u32 {
        let pieces = rows::pieces(state.len());
        for (chunk, piece) in (0..).zip(state.chunks(rows::PIECE_BYTES)) {
            self.put(rows::STATE, &rows::state(serial, chunk), piece);
        }
        if pieces < before {
            let (from, to) = (rows::state(serial, pieces), rows::after(serial));
            self.write(|store| store.delete_range(rows::STATE, &from, to.as_deref()));
        }
        pieces
    }

    /// Stores the `actor` row of `serial`.
    fn put_actor(
        &mut self,
        serial: u64,
        priority: Priority,
        trap_exit: bool,
        stored: &Stored,
        release: u32,
    ) {
        let value = rows::actor_value_bound(
            priority.stored(),
            trap_exit,
            stored.until,
            stored.wait,
            release,
        );
        // A row that names a release is of a format of its own, which a
        // build before releases does not read (contract 06 §5.3).
        if release != BASE {
            self.format.0 = self.format.0.max(rows::FORMAT_RELEASES);
        }
        self.put(rows::ACTOR, &rows::actor(serial), &value);
    }

    /// Whether there is something to commit: a transaction is open, or
    /// the shard's own rows are behind its memory.
    fn is_behind(&self, atoms: &AtomTable, now: u64) -> bool {
        self.store.is_some()
            && (self.open
                || self.atoms != atoms.len()
                || self.clock != (now, self.arrivals, self.durable)
                || self.format.0 != self.format.1
                || !self.unwritten.is_empty())
    }

    /// Ends the open transaction, if there is something to commit, with
    /// what is written once in a transaction (contract 06 §6.2, step 5):
    /// the atoms that were added, and the time and the counts if they
    /// changed. The next block of each counter that is low is reserved in
    /// it (§6.3), and of each that has none left if `reserve` says that
    /// one is needed: then there is a transaction also when nothing else
    /// is to be committed. `records` is how many records the shard holds.
    fn commit(
        &mut self,
        serials: &mut Serials,
        atoms: &AtomTable,
        now: u64,
        records: usize,
        reserve: bool,
    ) {
        if self.store.is_none() {
            // Without a store the shard that is settled has committed:
            // what it made for other shards may leave it.
            self.made.1 = self.made.0;
            return;
        }
        if self.stopped.get().is_some() {
            return;
        }
        // A counter that is low is reason enough: so one is reserved
        // ahead also where nothing else is written.
        let low = serials
            .counters()
            .into_iter()
            .any(|counter| counter.is_low());
        if !(reserve || low || self.is_behind(atoms, now)) {
            // Nothing is open: what was recorded so far is durable, and
            // so is what was made for other shards.
            self.recorded = records;
            self.made.1 = self.made.0;
            return;
        }
        for name in names(atoms, self.atoms) {
            self.put(rows::ATOM, name.as_bytes(), &[]);
        }
        let clock = (now, self.arrivals, self.durable);
        if clock != self.clock {
            self.put(rows::META, rows::CLOCK.as_bytes(), &rows::clock(clock));
        }
        for (counter, name) in serials.counters().into_iter().zip(COUNTERS) {
            if counter.is_low() {
                let further = rows::number(counter.further());
                self.put(rows::META, name.as_bytes(), &further);
            }
        }
        // The marks that moved, and the format when the first row of a
        // channel is written (contract 08 §7.4, §7.5).
        for peer in core::mem::take(&mut self.unwritten) {
            if let Some(mark) = self.marks.get(&peer).copied() {
                self.put(rows::INBOX, &rows::peer(peer), &rows::mark(mark));
            }
        }
        if self.format.0 != self.format.1 {
            let format = rows::number(self.format.0);
            self.put(rows::META, rows::FORMAT.as_bytes(), &format);
        }
        self.write(|store| store.commit());
        if self.stopped.get().is_some() {
            return;
        }
        // The transaction is durable: so are the bounds in it.
        for counter in serials.counters() {
            if counter.is_low() {
                counter.bound = counter.further();
            }
        }
        self.open = false;
        self.atoms = atoms.len();
        self.clock = clock;
        self.recorded = records;
        self.format.1 = self.format.0;
        self.made.1 = self.made.0;
    }
}

/// The value of the `mailbox` row of `message` (contract 06 §5.5).
fn mailbox_value(message: &Message) -> Vec<u8> {
    let mut value = rows::mailbox_head(message.stamp, message.key);
    value.extend_from_slice(&message.bytes);
    if let Some(reason) = &message.reason {
        value.extend_from_slice(&reason.0);
    }
    value
}

impl Actor {
    /// How many messages count against the mailbox's limit.
    fn messages(&self) -> usize {
        self.mailbox.len() + usize::from(self.taken.is_some())
    }

    /// Searches the mailbox from message `next` on for the oldest one a
    /// receive for `reference` takes, as far as `budget` goes.
    fn look(&self, reference: Option<Id>, mut next: usize, budget: &mut Budget) -> Looked {
        loop {
            if next >= self.mailbox.len() {
                return Looked::Nothing;
            }
            if budget.is_spent() {
                return Looked::Cut(next);
            }
            budget.charge(1);
            let afforded = usize::try_from(budget.left())
                .unwrap_or(usize::MAX)
                .saturating_add(1)
                .saturating_mul(MESSAGES_PER_REDUCTION);
            let end = self.mailbox.len().min(next.saturating_add(afforded));
            let found = self
                .mailbox
                .range(next..end)
                .position(|message| takes(reference, message.key));
            let looked = found.map_or(end - next, |found| found + 1);
            budget.charge(u64::try_from(looked / MESSAGES_PER_REDUCTION).unwrap_or(u64::MAX));
            match found {
                Some(found) => return Looked::Found(next + found),
                None => next = end,
            }
        }
    }

    /// The actor, which stands at `place` as its last commit left it, is
    /// given to its run queue by a recovery (contract 06 §7.3): at its
    /// start it runs, and in front of a receive it searches its mailbox
    /// from the beginning, and waits no longer than it was to. `issued`
    /// is the serial the shard's next reference had when the recovery
    /// was finished.
    fn rouse(&mut self, place: Place, shard: u32, issued: u64) {
        let reference = match place {
            Place::Start => {
                self.phase = Phase::Running;
                return;
            }
            Place::Receive => None,
            Place::ReceiveRef(reference) => Some(reference),
        };
        self.phase = Phase::Looking {
            reference,
            until: self.stored.until.map_or(Until::Never, Until::At),
            next: self.first_candidate(reference, shard, issued),
        };
    }

    /// Where a search for `reference` begins: a message that arrived before
    /// a reference of this shard existed cannot contain it (contract 05
    /// §3.3). Arrivals are in the order of their stamps.
    ///
    /// `issued` is the serial the shard's next reference gets. A reference
    /// with that serial or a greater one was not made by this shard, though
    /// it names it: it came from outside, and nothing is known about it.
    fn first_candidate(&self, reference: Option<Id>, shard: u32, issued: u64) -> usize {
        match reference {
            Some(reference) if reference.shard == shard && reference.serial.get() < issued => self
                .mailbox
                .partition_point(|message| message.stamp <= reference.serial.get()),
            _ => 0,
        }
    }
}

/// How an actor ended (contract 05 §1.3, §1.4).
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// A message of the turn did not fit its receiver's mailbox when the
    /// turn was to commit (contract 05 §3.5). The exit reason is
    /// `mailbox_full`.
    MailboxFull,
    /// A message or an exit signal of the turn for an actor of another
    /// shard did not fit the channel to that shard when the turn was to
    /// commit (contract 08 §8). The exit reason is `outbox_full`.
    OutboxFull,
    /// A name the turn gave could not be given when the turn was to
    /// commit (contract 05 §6). The exit reason is `name_conflict`.
    NameConflict,
    /// Its continuation was over [`Config::max_state_bytes`] when the turn
    /// was to commit, or did not fit its memory when decoded (contract 06
    /// §4.5). The exit reason is `system_limit`.
    SystemLimit,
    /// An exit signal ended it (contract 05 §4.2, §4.3). The exit reason
    /// is the signal's, or `killed`. Also an actor that a recovery ended
    /// without running it: one that was lost with the shard's memory
    /// (`shard_restart`, contract 06 §7.2), and one whose rows could not
    /// be read (`state_corrupt`, `undef`, `system_limit`; §9.3).
    Signal(Reason),
    /// It reached an instruction the shard does not run yet.
    Unsupported(Opcode),
    /// A defect in the runtime.
    Fault(&'static str),
}

impl Exit {
    /// How the actor ended, as a number (contract 07 §3.6).
    #[must_use]
    pub fn how(&self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Raised { class, .. } => match class {
                Class::Error => 1,
                Class::Exit => 2,
                Class::Throw => 3,
            },
            Self::HeapLimit => 4,
            Self::TurnLimit => 5,
            Self::MailboxFull => 6,
            Self::NameConflict => 7,
            Self::Signal(_) => 8,
            Self::SystemLimit => 9,
            Self::Unsupported(_) | Self::Fault(_) => 10,
            Self::OutboxFull => 11,
        }
    }

    /// Whether the actor's last turn committed (contract 05 §2.5): it
    /// returned, or ended itself with an `exit`.
    #[must_use]
    pub fn committed(&self) -> bool {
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
        /// Whether it is durable (contract 05 §5.1): its continuation is
        /// written at each of its commits (contract 06 §4).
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
        /// Reductions it spent of its slice.
        reductions: u64,
        /// What its last instruction cost beyond the slice: charged to
        /// the turn, and not to the shard slice.
        beyond: u64,
    },
    /// A batch of another shard was applied ([`Shard::deliver`]): the
    /// answer to it (contract 08 §6.5).
    Applied {
        /// The shard that sent it.
        peer: u32,
        /// The position up to which its records are applied.
        mark: Position,
    },
    /// A request for the host to make (contract 09 §3.4, §9.3): of a
    /// turn that committed, or one that a recovery found unanswered. Like
    /// every record it is of the open transaction until that is
    /// committed: a host acts on it only then.
    Requested(Box<Request>),
    /// A request is no longer wanted (09 §3.5, §5.4): its actor ended, or
    /// its time came. No reply is taken for it any more.
    Unwanted {
        /// The Reference of the request.
        reference: Id,
    },
    /// An actor waits for a module the shard does not hold (contract 05
    /// §10): the host holds it ([`Shard::hold_module`]) or says that it
    /// has none ([`Shard::absent`]). Once for a module, whoever waits;
    /// said again in the next life of a shard that was lost meanwhile,
    /// and no part of a transaction.
    Wanted {
        /// The identity of the module.
        hash: [u8; HASH_BYTES],
    },
}

/// What [`Shard::retire`] took away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Retired {
    /// The numbers of the releases, in their order.
    pub releases: Vec<u32>,
    /// The identities of the modules that were forgotten.
    pub modules: Vec<[u8; HASH_BYTES]>,
}

/// Why [`Shard::result`] took no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ResultError {
    /// The result is neither `{ok, Value}` nor `{error, Reason}`, or it
    /// is for a request of the class Once that was not begun (contract
    /// 09 §9.3).
    #[error("bad_input")]
    BadInput,
    /// The shard has stopped (contract 06 §9.1).
    #[error("stopped")]
    Stopped,
}

/// The atom `name`, as a term.
fn word(name: &str) -> Term {
    Term::atom(name).unwrap_or(Term::Nil)
}

/// Whether `result` says that the host did not make the request: for a
/// quota, or since what counts it was not reached (contract 10 §2.4).
fn unmade(result: &Term) -> bool {
    *result == failure(word("quota")) || *result == failure(word("unavailable"))
}

/// `{error, Reason}`: a result the shard gives itself (contract 09 §3.4).
fn failure(reason: Term) -> Term {
    Term::tuple(alloc::vec![word("error"), reason]).unwrap_or(Term::Nil)
}

/// A request the shard holds (contract 09 §3.4).
#[derive(Debug)]
struct Held {
    request: Request,
    /// Whether it is that of a durable actor, and has a row of
    /// `host_call` if there is a store (09 §7.2). One that is not counts
    /// for the shard's budget.
    stored: bool,
    /// Whether the host of this life was given it: one that a recovery
    /// answers itself, or whose time had come, is not, and the host is
    /// not told that it is no longer wanted.
    given: bool,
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
    /// The shard admits no more actors, has no room in its budget for
    /// this one ([`Config::shard_bytes`]), or the arguments do not fit an
    /// actor's memory.
    #[error("system_limit")]
    SystemLimit,
    /// The shard has stopped ([`Shard::stopped`]).
    #[error("stopped")]
    Stopped,
}

/// Why [`Shard::open`] activated no shard (contract 06 §9.2). Nothing was
/// written, unless the store failed while it was: then the transaction
/// that is open goes with the store's memory, as after any failure
/// (§9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    /// An operation of the store failed.
    #[error("the store failed: {0}")]
    Store(#[from] StoreError),
    /// The store is of this format, which the build does not read.
    #[error("the store has format {0}")]
    Format(u32),
    /// The level the shard is opened at is none of [`LEVELS`], or is
    /// below one whose forms the store holds (contract 10 §6.2).
    #[error("the shard cannot be opened at level {0}")]
    Level(u32),
    /// The store is that of the shard with this index.
    #[error("the store is that of shard {0}")]
    Shard(u32),
    /// This row of `meta` is missing or does not decode.
    #[error("the row `{0}` of the shard is missing or cannot be read")]
    Meta(&'static str),
    /// A key of `atom` is not the text of an atom, or its row has a
    /// value.
    #[error("a stored atom is not an atom")]
    Atom,
    /// There are more atoms than the atom table takes.
    #[error("there are more stored atoms than the table takes")]
    Atoms,
    /// A row of `capability` is not one (contract 09 §7.1).
    #[error("a stored capability is not one")]
    Capability,
}

/// Why [`Shard::send`] delivered nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    /// The message is larger than `max_message_bytes`, the shard's
    /// budget has no room for it ([`Config::shard_bytes`]), or it holds an
    /// atom the full atom table has no place for.
    #[error("system_limit")]
    SystemLimit,
    /// The receiver's mailbox is full: the message is dropped (contract 05
    /// §3.5).
    #[error("mailbox_full")]
    MailboxFull,
    /// No such actor is alive: the message is dropped (contract 05 §3.6).
    #[error("noproc")]
    NoActor,
    /// The shard has stopped ([`Shard::stopped`]).
    #[error("stopped")]
    Stopped,
}

/// Why [`Shard::deliver`] took no batch (contract 08 §6.1). The shard is
/// as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DeliverError {
    /// Another batch is not yet applied, or the shard recovers: the
    /// batch may be given again.
    #[error("busy")]
    Busy,
    /// The batch is not the layout of contract 08 §5, or is not for this
    /// shard.
    #[error("bad_batch")]
    BadBatch,
    /// The batch is of a version this build does not read.
    #[error("bad_version")]
    BadVersion,
    /// The shard has stopped ([`Shard::stopped`]).
    #[error("stopped")]
    Stopped,
}

/// Why [`Shard::acked`] took no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AckError {
    /// The answer names this shard, or a position it cannot have made.
    #[error("bad_input")]
    BadInput,
    /// The shard has stopped ([`Shard::stopped`]).
    #[error("stopped")]
    Stopped,
}

/// What is left to do after a shard slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// No actor is runnable.
    Idle,
    /// Actors are still runnable: call [`Shard::run`] again.
    More,
    /// The shard has stopped ([`Shard::stopped`]): it runs no actor and
    /// takes no input.
    Stopped,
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
    /// Each with the shard's time when it joined its queue, which it
    /// has been runnable without a slice since (contract 10 §3.1).
    queues: [VecDeque<(NonZeroU64, u64)>; 3],
    /// The registry of names (contract 05 §6): atom to actor.
    names: BTreeMap<u32, NonZeroU64>,
    /// The same, by actor.
    named: BTreeMap<NonZeroU64, u32>,
    /// The serials of the actors in memory: what a running actor may
    /// know of the others without asking the store.
    live: BTreeSet<NonZeroU64>,
    /// How many actors are alive, in memory or not.
    count: usize,
    /// The time the shard was last told, in milliseconds.
    now: u64,
    /// The timeouts of the actors in memory that wait, in the order in
    /// which they expire: the time, and the actor. An actor has at most
    /// one. That of an actor that is not in memory is its `due` row.
    timers: BTreeSet<(u64, NonZeroU64)>,
    /// The time up to which the `due` rows have been looked at: an actor
    /// with a row at or before it is in memory, or among `roused`.
    fired: u64,
    /// Signals that are still to be handled, in order.
    signals: VecDeque<Signal>,
    /// The commit that is under way, and the signals for its actor that
    /// wait until its effects are all applied (contract 05 §4.8).
    commit: Option<Commit>,
    held: Vec<Signal>,
    /// The actor that has exited and whose links and monitors are being
    /// told.
    telling: Option<Telling>,
    serials: Serials,
    /// Actors the shard can still admit.
    free: usize,
    /// By how many its actors are more than it admits: a store may hold
    /// more than a limit that was lowered since (contract 06 §3).
    over: usize,
    /// Whether a recovery is under way (contract 06 §7).
    recovering: bool,
    /// The actors that a recovery put in their run queues and that have
    /// not been loaded since (06 §7.3), and the serial the shard's next
    /// reference had then: each is what it was when the recovery was
    /// finished, when it is loaded.
    roused: (BTreeSet<NonZeroU64>, u64),
    /// The actors that a recovery loaded and has not yet tried to drop
    /// again, in the order in which it loaded them (06 §7.2).
    parked: VecDeque<NonZeroU64>,
    /// The durable actors that wait and are in memory, in the order in
    /// which they began to: the time, and the actor. The first is the
    /// next to be dropped from memory (contract 06 §8).
    idle: BTreeSet<(u64, NonZeroU64)>,
    /// The actors whose rows could not be read when they were loaded,
    /// and whose exit is still to be told, with the reason of each (06
    /// §9.3).
    broken: VecDeque<(NonZeroU64, &'static str, Relations)>,
    /// How often an actor was dropped from memory, and how often one
    /// was loaded because it was needed.
    moved: (u64, u64),
    /// What the actors in memory hold, in bytes, as [`Actor::figures`]
    /// counts it, and the channels ([`Channel::bytes`]): the part that
    /// admission counts, and all of it.
    memory: (u64, u64),
    /// The part of all of it that the channels and the requests hold.
    channelled: u64,
    /// Slices given to `high` in a row while `normal` waited.
    high_run: u32,
    records: Vec<Record>,
    trace: bool,
    /// The trace of contract 10 §5, and the host calls of the slice
    /// that runs, for it.
    tracer: Trace,
    calls: Vec<(u8, u64)>,
    /// Whether the host gives modules that are asked for
    /// ([`Shard::fetching`]).
    fetches: bool,
    /// The identities of the modules the host was asked for and has
    /// not answered (contract 05 §10): the actors that wait for one are
    /// in no run queue ([`Actor::wants`]).
    lacking: Vec<[u8; HASH_BYTES]>,
    storage: Storage,
    /// The channels to other shards that hold a record (contract 08 §2).
    channels: BTreeMap<u32, Channel>,
    /// The batch that is being applied (contract 08 §6).
    incoming: Option<Incoming>,
    /// How many messages of other shards were dropped: at a full mailbox
    /// or budget, and because they did not decode (contract 08 §6.3).
    dropped: (u64, u64),
    /// The resources of the deployment, the capabilities granted, and
    /// the host (contract 09).
    grants: Grants,
    /// The unanswered requests (contract 09 §3.4), by the serial of the
    /// Reference of each: of the actors in memory and of those that are
    /// not, as the records of the channels are held (09 §6).
    requests: BTreeMap<u64, Held>,
    /// Their times, in the order in which they come: the time, and the
    /// serial of the Reference.
    deadlines: BTreeSet<(u64, u64)>,
    /// The requests of each actor that has one.
    asked: BTreeMap<NonZeroU64, BTreeSet<u64>>,
    /// What the arguments of all of them encode to together.
    request_bytes: usize,
    /// The requests a recovery found begun and of the class Once, which
    /// it still has to answer `interrupted` (09 §5.3); and whether it has
    /// read the rows of `host_call`.
    interrupted: VecDeque<u64>,
    reasked: bool,
}

impl Shard {
    /// A shard with index `id` that runs the modules of `release`, whose
    /// atoms are in `atoms`. It has no actors.
    #[must_use]
    pub fn new(id: u32, config: Config, atoms: AtomTable, release: Release) -> Self {
        let serials = Serials::new();
        Self {
            id,
            config,
            atoms,
            release,
            actors: BTreeMap::new(),
            queues: [VecDeque::new(), VecDeque::new(), VecDeque::new()],
            names: BTreeMap::new(),
            named: BTreeMap::new(),
            live: BTreeSet::new(),
            count: 0,
            now: 0,
            timers: BTreeSet::new(),
            fired: 0,
            signals: VecDeque::new(),
            commit: None,
            held: Vec::new(),
            telling: None,
            serials,
            free: config.max_actors,
            over: 0,
            recovering: false,
            roused: (BTreeSet::new(), 0),
            parked: VecDeque::new(),
            idle: BTreeSet::new(),
            broken: VecDeque::new(),
            moved: (0, 0),
            memory: (0, 0),
            channelled: 0,
            high_run: 0,
            records: Vec::new(),
            trace: false,
            tracer: Trace::default(),
            calls: Vec::new(),
            fetches: false,
            lacking: Vec::new(),
            storage: Storage::default(),
            channels: BTreeMap::new(),
            incoming: None,
            dropped: (0, 0),
            grants: Grants::default(),
            requests: BTreeMap::new(),
            deadlines: BTreeSet::new(),
            asked: BTreeMap::new(),
            request_bytes: 0,
            interrupted: VecDeque::new(),
            reasked: false,
        }
    }

    /// Activates a shard over `store` (contract 06 §7.1): one like
    /// [`Shard::new`], which keeps its durable actors, its atoms and the
    /// bounds of its serials there.
    ///
    /// A store that holds nothing is new, and is made the store of shard
    /// `id`. One that was a shard's store before must be of the format
    /// this build reads and of shard `id`: its atoms are added to `atoms`,
    /// its counters go on from their stored bounds, so that no serial an
    /// earlier life may have issued is issued again, and its incarnation
    /// is raised by one. If anything of that cannot be read, the shard is
    /// not activated and nothing is written (§9.2).
    ///
    /// No actor is loaded here (§7.1), and none is read. If an earlier
    /// life left actors, a recovery begins, which the [`Shard::run`]s
    /// that follow do in pieces ([`Shard::is_recovering`]).
    ///
    /// A row holds a message and a little more (contract 06 §2.1): with a
    /// store, `max_message_bytes` must not be above 1 MiB.
    ///
    /// The shard writes to the store as turns commit and as inputs are
    /// taken, and ends the transaction at the end of a [`Shard::run`]
    /// that leaves it settled, or when [`Shard::persist`] is called.
    pub fn open(
        id: u32,
        config: Config,
        mut atoms: AtomTable,
        release: Release,
        mut store: Box<dyn Store>,
    ) -> Result<Self, OpenError> {
        if !(LEVELS.0..=LEVELS.1).contains(&config.level) {
            return Err(OpenError::Level(config.level));
        }
        let mut is_new = true;
        for table in rows::ALL {
            is_new &= store.next(table, &[])?.is_none();
        }
        let read = |name: &'static str| -> Result<Vec<u8>, OpenError> {
            store
                .get(rows::META, name.as_bytes())?
                .ok_or(OpenError::Meta(name))
        };
        // One number, and nothing after it.
        let number = |name: &'static str| -> Result<u64, OpenError> {
            rows::numbers(&read(name)?)
                .map(|[number]| number)
                .ok_or(OpenError::Meta(name))
        };
        // The same, of 32 bits.
        let small = |name: &'static str| -> Result<u32, OpenError> {
            u32::try_from(number(name)?).map_err(|_| OpenError::Meta(name))
        };
        // Everything is read and checked before anything is written.
        let mut serials = Serials::new();
        let (mut incarnation, mut clock) = (0, (0, 0, 0));
        let mut format = rows::FORMAT_VERSION;
        // The `clock` row as it is, which may count actors that are not
        // there.
        let mut stored_clock = clock;
        let mut stored = BTreeSet::new();
        if !is_new {
            let found = small(rows::FORMAT)?;
            format = u64::from(found);
            // With the rows of channels, and without (contract 08 §7.5).
            // A shard does not go back below a level it has stored at.
            match rows::level_of(format) {
                None => return Err(OpenError::Format(found)),
                Some(level) if level > config.level => return Err(OpenError::Level(config.level)),
                Some(_) => {}
            }
            let shard = small(rows::SHARD)?;
            if shard != id {
                return Err(OpenError::Shard(shard));
            }
            incarnation = number(rows::INCARNATION)?;
            for (counter, name) in serials.counters().into_iter().zip(COUNTERS) {
                // A bound is a serial that could be issued, or the end.
                let bound = number(name)?;
                if bound == 0 || bound > counter.end {
                    return Err(OpenError::Meta(name));
                }
                counter.next = bound;
                counter.bound = bound;
            }
            let [now, arrivals, actors] =
                rows::numbers(&read(rows::CLOCK)?).ok_or(OpenError::Meta(rows::CLOCK))?;
            // No count of messages comes to this: one that did would
            // soon give a message the number of another.
            if arrivals > u64::MAX / 2 {
                return Err(OpenError::Meta(rows::CLOCK));
            }
            clock = (now, arrivals, actors);
            stored_clock = clock;
            let mut from = Vec::new();
            while let Some((key, value)) = store.next(rows::ATOM, &from)? {
                if !value.is_empty() {
                    return Err(OpenError::Atom);
                }
                let name = core::str::from_utf8(&key).map_err(|_| OpenError::Atom)?;
                atoms.intern(name).map_err(|error| match error {
                    AtomError::Limit => OpenError::Atoms,
                    _ => OpenError::Atom,
                })?;
                stored.insert(String::from(name));
                from = key;
                from.push(0);
            }
        }
        // Whether an earlier life left anything to recover (§7.2, §7.3):
        // an actor, or the rows of one that was lost. Where no actor is
        // stored none is counted.
        let mut recovers = false;
        let mut granted = Vec::new();
        if !is_new {
            let stored = store.next(rows::ACTOR, &[])?.is_some();
            if !stored {
                clock.2 = 0;
            }
            // Or a record for another shard, which is held again when
            // the recovery is finished (contract 08 §7.4).
            recovers = stored
                || store.next(rows::VOLATILE, &[])?.is_some()
                || store.next(rows::OUTBOX, &[])?.is_some()
                || store.next(rows::HOST_CALL, &[])?.is_some();
            // The capabilities the shard has granted (contract 09
            // §7.1): the table whole, which `max_capabilities` bounds.
            // One under a serial that this life may issue was never
            // committed with its bound, and goes below.
            let mut from = Vec::new();
            while let Some((key, value)) = store.next(rows::CAPABILITY, &from)? {
                let serial = <[u8; 8]>::try_from(key.as_slice())
                    .ok()
                    .map(u64::from_be_bytes);
                match (serial, String::from_utf8(value)) {
                    (Some(serial), Ok(name)) if serial != 0 && !name.is_empty() => {
                        if serial < serials.capabilities.next {
                            granted.push((name, serial));
                        }
                    }
                    _ => return Err(OpenError::Capability),
                }
                from = key;
                from.push(0);
            }
        }
        let incarnation = incarnation
            .checked_add(1)
            .ok_or(OpenError::Meta(rows::INCARNATION))?;
        if is_new {
            store.put(
                rows::META,
                rows::FORMAT.as_bytes(),
                &rows::number(rows::FORMAT_VERSION),
            )?;
            store.put(
                rows::META,
                rows::SHARD.as_bytes(),
                &rows::number(u64::from(id)),
            )?;
            store.put(rows::META, rows::CLOCK.as_bytes(), &rows::clock(clock))?;
        }
        store.put(
            rows::META,
            rows::INCARNATION.as_bytes(),
            &rows::number(incarnation),
        )?;
        for name in names(&atoms, 0).filter(|name| !stored.contains(*name)) {
            store.put(rows::ATOM, name.as_bytes(), &[])?;
        }
        for (counter, name) in serials.counters().into_iter().zip(COUNTERS) {
            let further = counter.further();
            store.put(rows::META, name.as_bytes(), &rows::number(further))?;
            counter.bound = further;
        }
        if !is_new {
            // No actor was given a serial that this life may issue: rows
            // under one are nobody's, and must not become the rows of
            // the actor that gets it.
            let first = rows::actor(serials.pids.next);
            for table in [rows::ACTOR, rows::STATE, rows::MAILBOX, rows::RELATION] {
                if store.next(table, &first)?.is_some() {
                    store.delete_range(table, &first, None)?;
                }
            }
            // Nor a capability one, or a request a Reference.
            let first = rows::actor(serials.capabilities.next);
            if store.next(rows::CAPABILITY, &first)?.is_some() {
                store.delete_range(rows::CAPABILITY, &first, None)?;
            }
            let first = rows::actor(serials.references.next);
            if store.next(rows::HOST_CALL, &first)?.is_some() {
                store.delete_range(rows::HOST_CALL, &first, None)?;
            }
        }
        store.commit()?;
        let mut shard = Self::new(id, config, atoms, release);
        for (name, serial) in granted {
            shard.grants.grant(&name, serial);
        }
        shard.serials = serials;
        shard.now = clock.0;
        // The stored actors count, in memory or not (§8.1): there are
        // as many as the store says.
        shard.count = usize::try_from(clock.2).unwrap_or(usize::MAX);
        shard.free = config.max_actors.saturating_sub(shard.count);
        shard.over = shard.count.saturating_sub(config.max_actors);
        shard.recovering = recovers;
        shard.fired = clock.0;
        shard.storage = Storage {
            store: Some(store),
            arrivals: clock.1,
            durable: clock.2,
            incarnation,
            atoms: shard.atoms.len(),
            clock: stored_clock,
            // The format of a level is written with the first commit
            // at it (contract 10 §6.3).
            format: (format.max(of_level(config.level)), format),
            ..Storage::default()
        };
        Ok(shard)
    }

    /// How often the shard has been activated over its store, this time
    /// included (contract 06 §5.1); 0 without a store.
    #[must_use]
    pub fn incarnation(&self) -> u64 {
        self.storage.incarnation
    }

    /// The serial that each counter gives next: of Pids, of References
    /// and of Capabilities. Every serial the shard has issued is smaller.
    #[must_use]
    pub fn next_serials(&self) -> [u64; 3] {
        [
            self.serials.pids.next,
            self.serials.references.next,
            self.serials.capabilities.next,
        ]
    }

    /// Why the shard has stopped, if it has: an operation of its store
    /// failed (contract 06 §9.1). It runs no actor and takes no input any
    /// more. Its memory is to be dropped, and with it the open
    /// transaction; what the store holds is the shard as of its last
    /// transaction.
    #[must_use]
    pub fn stopped(&self) -> Option<StoreError> {
        self.storage.stopped.get()
    }

    /// Ends the open transaction of the store, if the shard is settled
    /// (contract 06 §6.1). `true` if nothing is left open.
    ///
    /// [`Shard::run`] does this when it returns. A host calls it after an
    /// input that it took between two runs, before it tells anybody that
    /// the input was taken.
    pub fn persist(&mut self) -> bool {
        if self.is_settled() {
            self.storage.commit(
                &mut self.serials,
                &self.atoms,
                self.now,
                self.records.len(),
                false,
            );
        }
        !self.storage.is_behind(&self.atoms, self.now) && self.storage.stopped.get().is_none()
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
        self.count
    }

    /// How many of them are volatile: those a shard that loses its
    /// memory loses (specification §8.4). A host that ends its shard to
    /// give memory back asks this first.
    #[must_use]
    pub fn volatile(&self) -> usize {
        self.count
            .saturating_sub(usize::try_from(self.storage.durable).unwrap_or(usize::MAX))
    }

    /// How many of them are in the shard's memory. The others are
    /// passive: they are in the store only (contract 06 §8).
    #[must_use]
    pub fn in_memory(&self) -> usize {
        self.actors.len()
    }

    /// What the actors in memory and the channels hold, in bytes
    /// (specification §7.6): the part that spawning and sending are held
    /// against ([`Config::shard_bytes`]), which leaves out the durable
    /// actors that are as their continuations have them and the records
    /// of channels that have rows, and all of it. Words count eight
    /// bytes, and messages, continuations and the terms of records what
    /// they encode to.
    #[must_use]
    pub fn memory(&self) -> (u64, u64) {
        self.memory
    }

    /// How often this shard has dropped an actor from its memory, and
    /// how often it has loaded one that was needed (contract 06 §8).
    /// Nothing an actor can see depends on either.
    #[must_use]
    pub fn moved(&self) -> (u64, u64) {
        self.moved
    }

    /// Whether [`Shard::run`] has something to do: an actor is runnable,
    /// or the shard is not settled. An actor that a signal ended while it
    /// was runnable counts until the scheduler gets to it.
    #[must_use]
    pub fn is_runnable(&self) -> bool {
        self.storage.stopped.get().is_none()
            && (!self.is_settled()
                || self.recovering
                || self.incoming.is_some()
                || self.queues.iter().any(|queue| !queue.is_empty()))
    }

    /// Whether no commit and no exit is under way: every signal has been
    /// handled, and everybody who is told of an exit has been (contract 05
    /// §4.10). [`Shard::run`] settles the shard before it runs an actor.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.signals.is_empty()
            && self.commit.is_none()
            && self.telling.is_none()
            && self.broken.is_empty()
    }

    /// Says whether the host gives the shard a module it asks for
    /// (contract 05 §10): with one that does, an actor that calls a
    /// closure of a module the shard does not hold waits for it in its
    /// turn, the shard says which ([`Record::Wanted`]), and the host
    /// answers with [`Shard::hold_module`] or [`Shard::absent`]. Without
    /// one, as at first, such a call is `undef`.
    pub fn fetching(&mut self, fetches: bool) {
        self.fetches = fetches;
    }

    /// The host has no module of the identity `hash`: the actors that
    /// wait for it go on, and their call is `undef`. So is every later
    /// call of a closure of it, until a module of it is held.
    pub fn absent(&mut self, hash: [u8; HASH_BYTES]) {
        self.release.absent(hash);
        self.wake(&hash);
    }

    /// The actors that waited for the module of `hash` run again.
    fn wake(&mut self, hash: &[u8; HASH_BYTES]) {
        let before = self.lacking.len();
        self.lacking.retain(|lacking| lacking != hash);
        if self.lacking.len() == before {
            return;
        }
        for (serial, actor) in &mut self.actors {
            if actor.process.wants() == Some(hash) {
                actor.process.roused();
                self.queues[actor.priority.queue()].push_back((*serial, self.now));
            }
        }
    }

    /// Whether an actor waits for the module of `hash`.
    fn waited(&self, hash: &[u8; HASH_BYTES]) -> bool {
        self.actors
            .values()
            .any(|actor| actor.process.wants() == Some(hash))
    }

    /// The identities of the modules the host was asked for and has not
    /// answered, in the order they were asked for.
    #[must_use]
    pub fn wanted(&self) -> &[[u8; HASH_BYTES]] {
        &self.lacking
    }

    /// Takes away what no actor of the shard that runs needs any more
    /// (specification §11): the releases that no actor is of, other than
    /// the one new root actors are of, and of the modules that no
    /// release names then, those that no actor stands in. A release that
    /// is taken away is as one that was never declared. A module that is
    /// forgotten is one the shard does not hold: a closure of it that is
    /// called is waited for, or `undef` (contract 05 §10).
    ///
    /// The store is read for it: the row of every durable actor, and the
    /// beginning of its continuation if a module could be forgotten.
    /// `None`, with nothing changed, if there are more than `most`, if
    /// the shard is not settled, or if its store fails, which stops it.
    pub fn retire(&mut self, most: usize) -> Option<Retired> {
        if self.storage.stopped.get().is_some() || !self.is_settled() || self.recovering {
            return None;
        }
        let named = self.release.named();
        let declared: Vec<u32> = self.release.declared().collect();
        // A module can be forgotten if no release names it, now or once
        // a release has gone, and any but the current one may go.
        let current = self.release.current();
        let loose = named.contains(&false) || declared.iter().any(|number| *number != current);
        // Which of the releases an actor is of, and which of the modules
        // one stands in, by where the release has them.
        let mut bound = alloc::vec![false; declared.len()];
        let mut stands = alloc::vec![false; named.len()];
        let mut binds = |number: u32| {
            if let Ok(at) = declared.binary_search(&number) {
                bound[at] = true;
            }
        };
        let mut stand = |index: usize| {
            if let Some(stands) = stands.get_mut(index) {
                *stands = true;
            }
        };
        binds(current);
        // An actor of a turn that has not committed is one too.
        for actor in self.actors.values() {
            let unborn = actor.effects.iter().filter_map(|effect| match effect {
                Effect::Spawn { child, .. } => Some(&**child),
                _ => None,
            });
            // What a durable actor's last commit stands in is what its
            // next life is restored from, wherever its turn has gone
            // since.
            let stored = named_in(&actor.state).unwrap_or_default();
            stored
                .iter()
                .filter_map(|hash| self.release.by_hash(hash))
                .for_each(&mut stand);
            for process in core::iter::once(&actor.process).chain(unborn) {
                binds(process.bound());
                binds(process.binding());
                process.standing().for_each(&mut stand);
            }
        }
        let mut unread = false;
        if let Some(store) = &self.storage.store {
            let mut from = Vec::new();
            let mut read = 0usize;
            loop {
                let (key, value) = match store.next(rows::ACTOR, &from) {
                    Ok(None) => break,
                    Ok(Some(row)) => row,
                    Err(error) => {
                        self.storage.stopped.set(Some(error));
                        return None;
                    }
                };
                read += 1;
                if read > most {
                    return None;
                }
                match rows::read_release(&value) {
                    Some(release) => binds(release),
                    None => unread = true,
                }
                if loose
                    && let Ok(serial) = <[u8; 8]>::try_from(key.as_slice()).map(u64::from_be_bytes)
                {
                    match store.get(rows::STATE, &rows::state(serial, 0)) {
                        // A module it names and the shard does not hold
                        // is none that could be forgotten.
                        Ok(piece) => match piece.as_deref().and_then(named_in) {
                            Some(hashes) => hashes
                                .iter()
                                .filter_map(|hash| self.release.by_hash(hash))
                                .for_each(&mut stand),
                            None => unread = true,
                        },
                        Err(error) => {
                            self.storage.stopped.set(Some(error));
                            return None;
                        }
                    }
                }
                from = key;
                from.push(0);
            }
        }
        let mut retired = Retired::default();
        // A row that cannot be read is of an actor that will be ended
        // for it: until then nothing goes that it might be of.
        if unread {
            return Some(retired);
        }
        retired.releases = declared
            .into_iter()
            .zip(bound)
            .filter_map(|(number, bound)| (!bound).then_some(number))
            .collect();
        self.release.retire(&retired.releases);
        // What is named now: a release that went names nothing.
        let named = self.release.named();
        for (index, _) in named.iter().enumerate().filter(|(_, named)| !**named) {
            if stands.get(index) == Some(&false)
                && let Some(hash) = self.release.held(index)
            {
                self.release.forget(index);
                retired.modules.push(hash);
            }
        }
        Some(retired)
    }

    /// Records every actor slice from now on ([`Record::Slice`]), or stops
    /// doing so.
    pub fn trace_slices(&mut self, trace: bool) {
        self.trace = trace;
    }

    /// Traces the kinds of record `what` (the sets of [`crate::trace`])
    /// from now on, of the actors `only` alone when there are any, and
    /// of at most [`trace::MAX_TRACED`]; 0 turns the trace off (contract
    /// 10 §5.1). It changes nothing the shard does, and is of this
    /// shard in memory: a host says it again after every opening.
    /// `false` for more actors than a trace can be of.
    pub fn tracing(&mut self, what: u8, only: &[NonZeroU64]) -> bool {
        if only.len() > trace::MAX_TRACED {
            return false;
        }
        self.tracer.set(what, only);
        true
    }

    /// The records of the trace since the last call, in the order they
    /// were made, which are forgotten; and before them how many were
    /// dropped because the shard held its most (contract 10 §5.2).
    /// They are of turns that did not commit too, which
    /// [`Shard::take_records`] never gives.
    pub fn traced(&mut self) -> (u64, Vec<Traced>) {
        self.tracer.take()
    }

    /// The turn of `serial` that ended at a receive has committed.
    fn turned(&mut self, serial: NonZeroU64) {
        if !self.tracer.wants(trace::TURNS, serial) {
            return;
        }
        if let Some(actor) = self.actors.get(&serial) {
            let record = Traced::Turn {
                serial,
                turn: actor.turn,
                outcome: 0,
                reductions: actor.turn_reductions,
            };
            self.tracer
                .push(self.now, self.config.max_trace_records, record);
        }
    }

    /// The host calls of the slice of `serial`, which the instruction
    /// noted (`Turn::calls`), as records.
    #[cold]
    fn called(&mut self, serial: NonZeroU64) {
        for (function, reference) in core::mem::take(&mut self.calls) {
            self.tracer.push(
                self.now,
                self.config.max_trace_records,
                Traced::Call {
                    serial,
                    function,
                    reference,
                },
            );
        }
    }

    /// A record of the trace of the kind `kind` about `serial`, if such
    /// are made.
    #[inline]
    fn note(&mut self, kind: u8, serial: NonZeroU64, record: Traced) {
        if self.tracer.wants(kind, serial) {
            self.tracer
                .push(self.now, self.config.max_trace_records, record);
        }
    }

    /// What has happened since the last call, oldest first.
    ///
    /// While the last turn of an actor commits, what it has done so far is
    /// kept back: the record of the exit stands before it.
    ///
    /// The records are a trace of the shard's memory, for tests and for
    /// whoever watches a shard, and are there at once. With a store, those
    /// of the open transaction are not durable yet: a host lets nothing
    /// that follows from them out before [`Shard::persist`] gives `true`.
    /// Of a shard that has stopped, only the records of transactions that
    /// were committed are left: the rest has not happened (contract 06
    /// §9.1).
    pub fn take_records(&mut self) -> Vec<Record> {
        if self.storage.stopped.get().is_some() {
            self.records.truncate(self.storage.recorded);
            self.storage.recorded = 0;
            return core::mem::take(&mut self.records);
        }
        self.storage.recorded = 0;
        if let Some(Commit {
            after: After::Exit { at, .. },
            ..
        }) = &mut self.commit
        {
            // Nothing stands before the exit: all of it is kept back.
            if *at == 0 {
                return Vec::new();
            }
            let kept = self.records.split_off((*at).min(self.records.len()));
            *at = 0;
            return core::mem::replace(&mut self.records, kept);
        }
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
        self.spawn_durable(module, function, arguments, priority, false)
    }

    /// Starts an actor for the host, as [`Shard::spawn`] does, and makes
    /// it durable when `durable` is set (contract 06 §6.2). A durable
    /// actor's first continuation is encoded now and stored, and its rows
    /// are committed before this returns, so the host has its Pid only
    /// once they are in the store. That needs the shard settled, and a
    /// continuation within `max_state_bytes`; otherwise the spawn is
    /// refused with `system_limit`, and nothing is changed.
    ///
    /// # Errors
    ///
    /// As [`Shard::spawn`], and [`SpawnError::SystemLimit`] for a durable
    /// spawn the shard cannot store now.
    pub fn spawn_durable(
        &mut self,
        module: u32,
        function: u32,
        arguments: &[Term],
        priority: Priority,
        durable: bool,
    ) -> Result<Id, SpawnError> {
        if self.storage.stopped.get().is_some() {
            return Err(SpawnError::Stopped);
        }
        let arity = u8::try_from(arguments.len()).map_err(|_| SpawnError::BadArg)?;
        // A root actor is of the release the shard was declared last
        // (specification §11).
        let binding = self.release.current();
        let index = self
            .release
            .resolve(binding, module)
            .ok_or(SpawnError::Undefined)?;
        let function = self
            .release
            .module(index)
            .and_then(|module| module.exported(function, arity))
            .ok_or(SpawnError::Undefined)?;
        if self.free == 0 {
            return Err(SpawnError::SystemLimit);
        }
        let mut process = Process::new(self.id, self.config.actor_words);
        process.bind(binding);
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
        // A durable actor is stored as it is at its start, as a durable
        // child is (contract 06 §4.5).
        let mut state = Vec::new();
        if durable {
            if !self.is_settled() {
                return Err(SpawnError::SystemLimit);
            }
            // What a turn may take bounds the encoding too: one that pauses
            // is refused, since the Pid is given in this call. A
            // continuation is at most `max_state_bytes` (contract 06 §4.5).
            let mut settle = Settle::new(0, self.config.max_state_bytes);
            let mut budget = Budget::new(self.config.max_turn_reductions);
            match settle.run(&process, &self.release, &self.atoms, &mut budget) {
                Ok(Step::Done((child, bytes))) if budget.overdrawn() == 0 => {
                    process = child;
                    state = bytes;
                }
                Ok(Step::Done(_) | Step::Paused) | Err(_) => return Err(SpawnError::SystemLimit),
            }
        }
        // There must be room for it in the shard's budget (specification
        // §7.6).
        let held = u64::try_from(process.held_words())
            .unwrap_or(u64::MAX)
            .saturating_mul(8)
            .saturating_add(u64::try_from(state.len()).unwrap_or(u64::MAX));
        if self.memory.0.saturating_add(held) > self.budget() {
            return Err(SpawnError::SystemLimit);
        }
        let settled = self.is_settled();
        let serial = Issuer {
            serials: &mut self.serials,
            storage: &mut self.storage,
            atoms: &self.atoms,
            now: self.now,
            records: self.records.len(),
            settled,
        }
        .pid();
        if self.storage.stopped.get().is_some() {
            return Err(SpawnError::Stopped);
        }
        let serial = serial.ok_or(SpawnError::SystemLimit)?;
        let pid = Word::local_pid(serial.get()).ok_or(SpawnError::SystemLimit)?;
        self.free -= 1;
        self.admit(serial, pid, process, priority, durable, None);
        self.store_child(serial, priority, durable, state);
        self.recount(serial);
        if durable && !self.persist() {
            return Err(SpawnError::Stopped);
        }
        Ok(self.pid(serial))
    }

    /// Gives the shard the resources of its deployment as they are now
    /// (contract 09 §2.1), and the host its immediate calls reach. A host
    /// gives them before the shard runs, in every life; a second list
    /// replaces the first, and a capability whose name is not in it names
    /// nothing until the name is there again (09 §2.4).
    ///
    /// # Errors
    ///
    /// [`ResourceError::Malformed`] for a list that is not one; the shard
    /// keeps the list it had.
    pub fn resources(
        &mut self,
        resources: Vec<Resource>,
        host: Box<dyn Host>,
    ) -> Result<(), ResourceError> {
        self.grants.set(resources, host)
    }

    /// Starts a root actor that is granted resources (contract 09 §2.6):
    /// as [`Shard::spawn_durable`], with one argument before `arguments`,
    /// a map from the name of each granted resource, as a binary, to its
    /// capability. Returns the Pid, and how many of `grants` are not in
    /// the map: a name the deployment does not declare, and one that
    /// would be the shard's first grant past
    /// [`crate::host::MAX_CAPABILITIES`].
    ///
    /// The capability of a name is made when the name is first granted
    /// and is the same from then on. One that is made for a start that
    /// is then refused stays the name's.
    ///
    /// # Errors
    ///
    /// As [`Shard::spawn_durable`]; [`SpawnError::BadArg`] for more than
    /// 32 names or 254 arguments; and [`SpawnError::SystemLimit`] when a
    /// capability must be made and the shard cannot reserve its serial
    /// now.
    pub fn start(
        &mut self,
        module: u32,
        function: u32,
        arguments: &[Term],
        priority: Priority,
        durable: bool,
        grants: &[&str],
    ) -> Result<(Id, usize), SpawnError> {
        self.start_about(module, function, None, arguments, priority, durable, grants)
    }

    /// [`Shard::start`], with `about` as the argument before the map if
    /// there is one: the Pid of the actor a request through an entry is
    /// about (contract 09 §9.1), which no term from outside can hold.
    ///
    /// # Errors
    ///
    /// As [`Shard::start`], which has one argument more to give.
    #[allow(clippy::too_many_arguments)]
    pub fn start_about(
        &mut self,
        module: u32,
        function: u32,
        about: Option<Id>,
        arguments: &[Term],
        priority: Priority,
        durable: bool,
        grants: &[&str],
    ) -> Result<(Id, usize), SpawnError> {
        if self.storage.stopped.get().is_some() {
            return Err(SpawnError::Stopped);
        }
        if grants.len() > MAX_GRANTS {
            return Err(SpawnError::BadArg);
        }
        let mut pairs: Vec<(Term, Term)> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut left_out = 0;
        for name in grants {
            if !seen.insert(*name) {
                continue;
            }
            if !self.grants.declares(name) {
                left_out += 1;
                continue;
            }
            let serial = match self.grants.serial(name) {
                Some(serial) => serial,
                None if !self.grants.has_room() => {
                    left_out += 1;
                    continue;
                }
                None => {
                    let settled = self.is_settled();
                    let serial = Issuer {
                        serials: &mut self.serials,
                        storage: &mut self.storage,
                        atoms: &self.atoms,
                        now: self.now,
                        records: self.records.len(),
                        settled,
                    }
                    .capability();
                    if self.storage.stopped.get().is_some() {
                        return Err(SpawnError::Stopped);
                    }
                    let serial = serial.ok_or(SpawnError::SystemLimit)?.get();
                    self.grants.grant(name, serial);
                    // Its row, in the transaction of this start
                    // (contract 09 §7.1): never changed, never deleted.
                    if self.storage.store.is_some() {
                        self.storage.format.0 = self.storage.format.0.max(rows::FORMAT_REQUESTS);
                        self.storage
                            .put(rows::CAPABILITY, &rows::actor(serial), name.as_bytes());
                    }
                    serial
                }
            };
            let key = Binary::new(name.as_bytes().to_vec()).ok_or(SpawnError::BadArg)?;
            let capability = Id::new(self.id, serial).ok_or(SpawnError::SystemLimit)?;
            pairs.push((Term::Binary(key), Term::Capability(capability)));
        }
        let map = Map::new(pairs).ok_or(SpawnError::BadArg)?;
        let mut all = Vec::new();
        all.try_reserve(arguments.len().saturating_add(2))
            .map_err(|_| SpawnError::SystemLimit)?;
        all.extend(about.map(Term::Pid));
        all.push(Term::Map(map));
        all.extend_from_slice(arguments);
        let pid = self.spawn_durable(module, function, &all, priority, durable)?;
        Ok((pid, left_out))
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
                durable,
                state: Vec::new(),
                written: None,
                stored: Stored::default(),
                clean: false,
                settling: None,
                effects: Vec::new(),
                turn_reductions: 0,
                turn: 0,
                phase: Phase::Running,
                mailbox: VecDeque::new(),
                mailbox_bytes: 0,
                taken: None,
                consumed: None,
                changes: Changes::default(),
                unpaid: 0,
                sent: (0, 0),
                links: BTreeSet::new(),
                monitors: BTreeMap::new(),
                watchers: BTreeMap::new(),
                far: BTreeMap::new(),
                unlinks: BTreeMap::new(),
                trap_exit: false,
                monitored: 0,
                asking: (0, 0),
                spawned: 0,
                counted: (0, 0),
                rest: None,
            },
        );
        self.recount(serial);
        self.live.insert(serial);
        self.count += 1;
        self.queues[priority.queue()].push_back((serial, self.now));
        self.records.push(Record::Spawned {
            pid: self.pid(serial),
            parent: parent.map(|parent| self.pid(parent)),
            priority,
            durable,
        });
    }

    /// Whether a recovery is under way (contract 06 §7): the volatile
    /// actors an earlier life lost are being ended, and then the actors
    /// that have something to do join their run queues. Until it is
    /// finished no actor runs, no timeout fires, and a message only
    /// joins its mailbox (§7.3). [`Shard::run`] does it in pieces.
    #[must_use]
    pub fn is_recovering(&self) -> bool {
        self.recovering
    }

    /// The actors and the names, in memory or not.
    fn known(&self) -> Known<'_> {
        Known {
            names: &self.names,
            named: &self.named,
            live: &self.live,
            storage: &self.storage,
            atoms: &self.atoms,
        }
    }

    /// Whether there is an actor `serial`, in memory or not.
    fn alive(&self, serial: NonZeroU64) -> bool {
        self.known().alive(serial)
    }

    /// The process that the `state` rows `pieces` hold, whole and in
    /// their order (contract 06 §5.4), or the reason its actor exits with
    /// (§9.3). Loading is charged to nobody (§8.3).
    fn restore(&self, pieces: &[Row]) -> Result<Restored, &'static str> {
        let mut state = Vec::new();
        for (index, (chunk, piece)) in pieces.iter().enumerate() {
            let last = index + 1 == pieces.len();
            let whole = <[u8; 4]>::try_from(chunk.as_slice())
                .is_ok_and(|chunk| u32::try_from(index) == Ok(u32::from_be_bytes(chunk)))
                && (piece.len() == rows::PIECE_BYTES || (last && !piece.is_empty()))
                && piece.len() <= rows::PIECE_BYTES;
            if !whole {
                return Err("state_corrupt");
            }
            state.extend_from_slice(piece);
        }
        if pieces.is_empty() {
            return Err("state_corrupt");
        }
        match Restore::new(self.id, self.config.actor_words).run(
            &state,
            &self.release,
            &self.atoms,
            &mut Budget::new(u64::MAX),
        ) {
            // A count of turns that cannot go up is none.
            Ok(Step::Done(restored)) if restored.turn < u64::MAX => Ok(restored),
            Err(RestoreError::NoModule) => Err("undef"),
            Err(RestoreError::NoRoom) => Err("system_limit"),
            _ => Err("state_corrupt"),
        }
    }

    /// The mailbox that the `mailbox` rows `messages` hold, in the order
    /// of its rows, which is that of the arrivals, and its size. Every
    /// document must be one the actor can take, and every message one
    /// of the `arrivals` the shard has stored.
    fn stored_mailbox(
        &self,
        messages: &[Row],
        arrivals: u64,
    ) -> Option<(VecDeque<Message>, usize)> {
        let options = DecodeOptions::new(Context::Storage, usize::MAX);
        let mut mailbox = VecDeque::new();
        let mut bytes = 0usize;
        for (arrival, value) in messages {
            let arrival = u64::from_be_bytes(<[u8; 8]>::try_from(arrival.as_slice()).ok()?);
            let (stamp, found, document) = rows::read_mailbox(value)?;
            let term = decode_document(document, &options).ok()?;
            let later = mailbox
                .back()
                .is_none_or(|last: &Message| last.stamp <= stamp);
            // A message with a key of this shard is stamped after it, as
            // an arrival stamps it.
            let early = found.is_some_and(|key| {
                key.shard == self.id && stamp < key.serial.get().saturating_add(1)
            });
            if !later
                || early
                || arrival >= arrivals
                || key(&term) != found
                || new_atoms(&term, &self.atoms) != 0
            {
                return None;
            }
            let message = Message {
                bytes: document.to_vec(),
                reason: None,
                key: found,
                stamp,
                arrival,
            };
            bytes = bytes.saturating_add(message.size());
            mailbox.push_back(message);
        }
        Some((mailbox, bytes))
    }

    /// Builds the actor `serial` from its rows, where its last commit
    /// left it (contract 06 §8.3). While a recovery is under way it has
    /// no place yet: the recovery gives it one when it is finished
    /// (§7.3). One that the recovery put in its run queue is what it was
    /// then, in front of its receive with its search not begun. Any
    /// other waits as it did. Returns what is known of an actor whose
    /// rows cannot be read (§9.3): that one is not built.
    fn load(&mut self, serial: NonZeroU64, row: &[u8]) -> Option<Unreadable> {
        let own = serial.get();
        let pid = self.pid(serial);
        let recovering = self.recovering;
        let roused = self.roused.0.remove(&serial);
        let (Ok(related), Ok(pieces), Ok(messages)) = (
            self.storage.rows_of(rows::RELATION, own),
            self.storage.rows_of(rows::STATE, own),
            self.storage.rows_of(rows::MAILBOX, own),
        ) else {
            return None;
        };
        let arrivals = self.storage.arrivals;
        let relations = Relations::read(pid, &related);
        // The name must be an atom that may be a name, free, and this
        // actor's in the registry.
        let name = match relations.name.as_deref() {
            None => Ok(None),
            Some(text) => {
                let Ok(holder) = self.storage.read(|store| match crate::store::is_key(text) {
                    true => store.get(rows::NAME, text),
                    false => Ok(None),
                }) else {
                    return None;
                };
                core::str::from_utf8(text)
                    .ok()
                    .and_then(|text| self.atoms.lookup(text))
                    .filter(|name| {
                        *name != known::UNDEFINED
                            && self.names.get(name).is_none_or(|held| *held == serial)
                            && holder == Some(rows::number(own))
                    })
                    .map(Some)
                    .ok_or(())
            }
        };
        let restored = self.restore(&pieces);
        let mailbox = self.stored_mailbox(&messages, arrivals);
        let stored = rows::read_actor(row).zip(Word::local_pid(own));
        // An actor at its start waits for nothing.
        let sound = relations.sound
            && !matches!(
                (&restored, &stored),
                (Ok(restored), Some(((_, _, until), _)))
                    if restored.place == Place::Start && until.is_some()
            );
        let wait = rows::read_wait(row).unwrap_or_default();
        let (mut restored, (mailbox, mailbox_bytes), ((priority, trap_exit, until), word), name) =
            match (restored, mailbox, stored, name) {
                (Ok(restored), Some(mailbox), Some(stored), Ok(name)) if sound => {
                    (restored, mailbox, stored, name)
                }
                (restored, mailbox, stored, name) => {
                    // Rows that are not sound are corrupt, whatever the
                    // continuation is.
                    let error = match restored {
                        Err(error)
                            if sound && mailbox.is_some() && stored.is_some() && name.is_ok() =>
                        {
                            error
                        }
                        _ => "state_corrupt",
                    };
                    return Some(Unreadable {
                        error,
                        row: row.to_vec(),
                        name: relations.name,
                    });
                }
            };
        if let Some(name) = name {
            self.names.insert(name, serial);
            self.named.insert(serial, name);
        }
        // The release is in the actor's row, and not in its continuation.
        restored
            .process
            .bind(rows::read_release(row).unwrap_or(BASE));
        let Relations {
            links,
            monitors,
            watchers,
            far,
            unlinks,
            ..
        } = relations;
        let due = match restored.place {
            Place::Start => Some(0),
            Place::Receive | Place::ReceiveRef(_) => until,
        };
        // A recovery gives the actor its place when it is finished. One
        // that was dropped from memory waits as it did, with what it had
        // spent on its search and what it had not paid for: those are
        // in its wait record, if that is of this life (06 §5.3, P10).
        // An actor at its start has never waited: it is one the recovery
        // put in its queue, or its `due` row was not there, and it joins
        // its queue now.
        let starts = !recovering && restored.place == Place::Start;
        let phase = if recovering {
            self.parked.push_back(serial);
            Phase::Parked {
                place: restored.place,
            }
        } else if roused || starts {
            Phase::Running
        } else {
            Phase::Waiting {
                reference: match restored.place {
                    Place::ReceiveRef(reference) => Some(reference),
                    Place::Start | Place::Receive => None,
                },
                timer: until,
                since: self.now,
            }
        };
        let waits = matches!(phase, Phase::Waiting { .. });
        let (carried, unpaid) = if waits && wait.0 == self.storage.incarnation {
            (wait.1, usize::try_from(wait.2).unwrap_or(usize::MAX))
        } else {
            (0, 0)
        };
        if waits {
            self.idle.insert((self.now, serial));
            if let Some(time) = until {
                self.timers.insert((time, serial));
            }
        }
        let priority = Priority::of(priority);
        if starts && !roused {
            self.queues[priority.queue()].push_back((serial, self.now));
        }
        let place = restored.place;
        self.actors.insert(
            serial,
            Actor {
                pid: word,
                process: restored.process,
                priority,
                durable: true,
                state: Vec::new(),
                written: None,
                stored: Stored {
                    pieces: u32::try_from(pieces.len()).unwrap_or(u32::MAX),
                    due,
                    until,
                    wait,
                    rows: 0,
                },
                clean: true,
                settling: None,
                effects: Vec::new(),
                turn_reductions: carried,
                turn: restored.turn,
                phase,
                mailbox,
                mailbox_bytes,
                taken: None,
                consumed: None,
                changes: Changes::default(),
                unpaid,
                sent: (0, 0),
                links,
                monitors,
                watchers,
                far,
                unlinks,
                trap_exit,
                monitored: 0,
                asking: (0, 0),
                spawned: 0,
                counted: (0, 0),
                rest: None,
            },
        );
        self.live.insert(serial);
        // In front of its receive, the one the recovery roused has not
        // searched its mailbox, whatever has arrived since.
        if roused && let Some(actor) = self.actors.get_mut(&serial) {
            actor.rouse(place, self.id, self.roused.1);
        }
        self.recount(serial);
        None
    }

    /// The actor `serial` is in memory, if it is alive: one that is not
    /// is built from its rows (contract 06 §8.3). That is charged to
    /// nobody. `false` if there is no such actor; one whose rows cannot
    /// be read is none from here on: its rows are set aside at once, and
    /// its exit is told when what is under way has been done (§9.3).
    fn present(&mut self, serial: NonZeroU64) -> bool {
        if self.actors.contains_key(&serial) {
            return true;
        }
        if self.storage.store.is_none() {
            return false;
        }
        let Ok(Some(row)) = self.storage.actor(serial) else {
            return false;
        };
        let Some(unreadable) = self.load(serial, &row) else {
            let loaded = self.actors.contains_key(&serial);
            self.moved.1 += u64::from(loaded);
            return loaded;
        };
        if self.storage.stopped.get().is_some() {
            return false;
        }
        let (reason, abroad) = self.set_aside(serial, unreadable);
        self.broken.push_back((serial, reason, abroad));
        false
    }

    /// Drops the actor `serial` from memory, if it may be (contract 06
    /// §8.1): a durable actor that waits, of which the rows hold all
    /// there is. The shard need not be settled: what is on its way to an
    /// actor loads it again. Its wait record is written first if it is
    /// not current (§8.2). `true` if it was dropped.
    fn passivate(&mut self, serial: NonZeroU64) -> bool {
        if self.storage.store.is_none() || self.storage.stopped.get().is_some() {
            return false;
        }
        let Some(actor) = self.actors.get_mut(&serial) else {
            return false;
        };
        let (since, timer) = match actor.phase {
            Phase::Waiting { since, timer, .. } if !self.recovering => (since, timer),
            // One that a recovery loaded, to tell it of a lost actor:
            // the end of the recovery finds it by its rows (§7.3).
            Phase::Parked {
                place: Place::Receive | Place::ReceiveRef(_),
            } if self.recovering => (self.now, None),
            _ => return false,
        };
        // One whose time has come is about to be woken.
        if timer.is_some_and(|time| time <= self.now) {
            return false;
        }
        let stored = actor.durable
            && actor.clean
            && actor.settling.is_none()
            && actor.written.is_none()
            && actor.effects.is_empty()
            && actor.taken.is_none()
            && actor.consumed.is_none()
            && !actor.process.collection_requested();
        if !stored {
            return false;
        }
        let incarnation = self.storage.incarnation;
        let now = (
            actor.turn_reductions,
            u64::try_from(actor.unpaid).unwrap_or(u64::MAX),
        );
        let before = if actor.stored.wait.0 == incarnation {
            (actor.stored.wait.1, actor.stored.wait.2)
        } else {
            (0, 0)
        };
        if now != before {
            actor.stored.wait = (incarnation, now.0, now.1);
            self.storage.put_actor(
                serial.get(),
                actor.priority,
                actor.trap_exit,
                &actor.stored,
                actor.process.bound(),
            );
            if self.storage.stopped.get().is_some() {
                return false;
            }
        }
        // Nothing of it is kept: its timer is its `due` row, and its
        // name is in the registry's rows.
        self.idle.remove(&(since, serial));
        if let Some(time) = timer {
            self.timers.remove(&(time, serial));
        }
        if let Some(name) = self.named.remove(&serial) {
            self.names.remove(&name);
        }
        self.live.remove(&serial);
        if let Some(actor) = self.actors.remove(&serial) {
            self.uncount(actor.counted);
        }
        self.moved.0 += 1;
        true
    }

    /// Whether what the actors in memory hold is near the shard's budget:
    /// past seven eighths of it. Then the durable actors that have waited
    /// longest are dropped from memory (contract 06 §8.1); when is the
    /// shard's choice, which nothing can see (P11).
    ///
    /// What the channels hold is left out: no actor that is dropped
    /// gives any of it back, so a channel that nobody answers would
    /// have every actor dropped as soon as it waits.
    fn pressed(&self) -> bool {
        let budget = self.budget();
        self.memory.1.saturating_sub(self.channelled) > budget - budget / 8
    }

    /// [`Config::shard_bytes`], as the count is kept.
    fn budget(&self) -> u64 {
        u64::try_from(self.config.shard_bytes).unwrap_or(u64::MAX)
    }

    /// Counts again what the actor `serial` holds, if it is in memory
    /// ([`Shard::memory`]).
    fn recount(&mut self, serial: NonZeroU64) {
        let Some(actor) = self.actors.get_mut(&serial) else {
            return;
        };
        let now = actor.figures();
        let before = core::mem::replace(&mut actor.counted, now);
        self.uncount(before);
        self.memory.0 = self.memory.0.wrapping_add(now.0);
        self.memory.1 = self.memory.1.wrapping_add(now.1);
    }

    /// Stores what a durable actor that was just admitted begins with: its
    /// `actor` row, its state and its first `due` row (contract 06 §4.5).
    /// Nothing is done for a volatile one.
    fn store_child(
        &mut self,
        child: NonZeroU64,
        priority: Priority,
        durable: bool,
        state: Vec<u8>,
    ) {
        if durable && let Some(actor) = self.actors.get_mut(&child) {
            self.storage.durable += 1;
            actor.clean = true;
            if self.storage.store.is_some() {
                let own = child.get();
                self.storage
                    .put_actor(own, priority, false, &actor.stored, actor.process.bound());
                actor.stored.pieces = self.storage.put_state(own, &state, 0);
                actor.stored.due = Some(0);
                self.storage.put(rows::DUE, &rows::due(0, own), &[]);
            } else {
                actor.state = state;
            }
        }
    }

    /// Counts the children of a commit that begins, until they are born.
    fn carry(&mut self, unborn: u64) {
        self.memory.0 = self.memory.0.wrapping_add(unborn);
        self.memory.1 = self.memory.1.wrapping_add(unborn);
    }

    /// Takes off what an actor was counted as holding.
    fn uncount(&mut self, counted: (u64, u64)) {
        self.memory.0 = self.memory.0.wrapping_sub(counted.0);
        self.memory.1 = self.memory.1.wrapping_sub(counted.1);
    }

    /// Drops from memory the durable actors that have waited longer than
    /// the shard lets them, and, while more actors are in memory than it
    /// keeps there or what they hold is near its budget, those that have
    /// waited longest (contract 06 §8.1).
    /// At most [`DROPPED`] in one call.
    fn relieve(&mut self) {
        if self.storage.store.is_none() {
            return;
        }
        if self.recovering {
            // None waits yet. Those the recovery loaded are dropped, so
            // that it need not hold all it tells at once (§7.2).
            // One that may not be dropped does not stand for another,
            // and is not tried again: it waits when the recovery is
            // finished, and is dropped as any that waits (§7.3).
            let mut dropped = 0;
            while dropped < DROPPED
                && (self.actors.len() > self.config.max_loaded || self.pressed())
                && let Some(serial) = self.parked.pop_front()
            {
                dropped += usize::from(self.passivate(serial));
            }
            return;
        }
        let mut dropped = 0;
        // Those that may not be dropped now, which may be later.
        let mut refused = Vec::new();
        // In the middle of an exit no more are tried than may be
        // dropped: this is done after each of its pieces.
        let tried = if self.is_settled() {
            usize::MAX
        } else {
            DROPPED
        };
        while dropped < DROPPED
            && refused.len() < tried
            && let Some(&(since, serial)) = self.idle.first()
            && (self.actors.len() > self.config.max_loaded
                || self.pressed()
                || self.now.saturating_sub(since) >= self.config.passivate_after)
        {
            self.idle.remove(&(since, serial));
            if self.passivate(serial) {
                dropped += 1;
            } else {
                refused.push((since, serial));
            }
        }
        self.idle.extend(refused);
    }

    /// What the rows of the other actors say the actor `serial` has of
    /// links and monitors: the rows of the durable ones (contract 06
    /// §5.6), whether they are in memory or not, and the volatile ones
    /// themselves.
    fn related(&self, serial: NonZeroU64) -> Relations {
        let pid = self.pid(serial);
        let mut relations = Relations::default();
        let mut note = |owner: NonZeroU64, rest: &[u8], value: &[u8]| {
            if owner == serial {
                return;
            }
            match rest.split_first() {
                Some((&rows::LINK, peer)) if rows::key_id(peer) == Some(pid) => {
                    relations.links.insert(self.pid(owner));
                }
                Some((&rows::MONITOR, reference)) if rows::read_one_id(value) == Some(pid) => {
                    if let Ok(reference) = <[u8; 8]>::try_from(reference) {
                        relations
                            .watchers
                            .insert(u64::from_be_bytes(reference), owner);
                    }
                }
                Some((&rows::WATCHER, reference)) if rows::read_one_id(value) == Some(pid) => {
                    if let Some(reference) = rows::key_id(reference) {
                        relations
                            .monitors
                            .insert(reference.serial.get(), self.pid(owner));
                    }
                }
                _ => {}
            }
        };
        let mut from = Vec::new();
        while let Ok(Some((key, value))) = self.storage.next(rows::RELATION, &from) {
            if let Some((owner, rest)) = rows::split(&key)
                && let Some(owner) = NonZeroU64::new(owner)
            {
                note(owner, rest, &value);
            }
            from = key;
            from.push(0);
        }
        for (&owner, actor) in self.actors.iter().filter(|(_, actor)| !actor.durable) {
            let own = owner.get();
            for peer in &actor.links {
                note(owner, &rows::link(own, *peer)[8..], &[]);
            }
            for (&reference, target) in &actor.monitors {
                note(
                    owner,
                    &rows::monitor(own, reference)[8..],
                    &rows::id(*target),
                );
            }
            for (&reference, &holder) in &actor.watchers {
                if let Some(reference) = NonZeroU64::new(reference) {
                    let key = rows::watcher(own, self.pid(reference));
                    note(owner, &key[8..], &rows::id(self.pid(holder)));
                }
            }
        }
        relations
    }

    /// The actor `serial`, which is not there any more, has exited with
    /// `reason` without a last turn: it is recorded, and those that
    /// `relations` names are told by [`Shard::step`].
    fn tell(&mut self, serial: NonZeroU64, durable: bool, reason: &str, relations: Relations) {
        let Relations {
            links,
            monitors,
            watchers,
            far,
            ..
        } = relations;
        let pid = self.pid(serial);
        let reason = Reason::atom(reason);
        self.records.push(Record::Exited {
            pid,
            exit: Exit::Signal(reason.clone()),
            remains: Box::new(Process::new(self.id, 0)),
        });
        if !links.is_empty() || !watchers.is_empty() || !far.is_empty() || !monitors.is_empty() {
            self.telling = Some(Telling {
                pid,
                durable,
                reason,
                links,
                watchers,
                far,
                monitors,
                abroad: None,
            });
        }
    }

    /// One piece of a recovery, on a settled shard, and what it costs the
    /// shard slice. The next volatile actor that an earlier life lost
    /// exits with `shard_restart`, in the order of the serials (contract
    /// 06 §7.2): it is one that has rows in `volatile`. Those it is told
    /// to are the durable actors these rows name, which are loaded for
    /// it; one whose own rows do not say the same is not told. What its
    /// exit leads to is done by [`Shard::step`] before the next. When
    /// none is left the recovery is finished (§7.3).
    fn recover(&mut self) -> u64 {
        self.relieve();
        // First what was asked of the host (contract 09 §7.2): a
        // request that may have reached its service, and whose outcome
        // nobody knows, is answered before anything runs (§5.3).
        if !self.reasked {
            self.ask_again();
        }
        if let Some(reference) = self.interrupted.pop_front() {
            self.answer(reference, failure(word("interrupted")));
            return SIGNAL_REDUCTIONS;
        }
        loop {
            let Ok(found) = self.storage.next(rows::VOLATILE, &[]) else {
                return 0;
            };
            let Some((key, _)) = found else {
                self.recovering = false;
                self.finish();
                return 0;
            };
            let lost = rows::split(&key).and_then(|(owner, _)| NonZeroU64::new(owner));
            let Some(lost) = lost else {
                // No actor's row.
                self.storage.delete(rows::VOLATILE, &key);
                continue;
            };
            let Ok(said) = self.storage.rows_of(rows::VOLATILE, lost.get()) else {
                return 0;
            };
            self.storage.delete_actor(rows::VOLATILE, lost.get());
            // An actor that is stored was not lost.
            if self.alive(lost) {
                continue;
            }
            let pid = self.pid(lost);
            let mut relations = Relations::read(pid, &said);
            // What a durable actor that is there does not have, it is
            // not told of. One that has ended since has been told. Its
            // rows say it: none is loaded before it is told, so that
            // those of one exit need not be in memory together.
            let id = self.id;
            let known = self.known();
            let storage = &self.storage;
            let has = |key: Vec<u8>, other: Option<Id>| {
                storage
                    .read(|store| store.get(rows::RELATION, &key))
                    .ok()
                    .flatten()
                    .is_some_and(|row| other.is_none_or(|_| rows::read_one_id(&row) == other))
            };
            relations.links.retain(|peer| {
                peer.shard != id
                    || !known.alive(peer.serial)
                    || has(rows::link(peer.serial.get(), pid), None)
            });
            relations.watchers.retain(|reference, holder| {
                !known.alive(*holder) || has(rows::monitor(holder.get(), *reference), Some(pid))
            });
            relations.monitors.retain(|reference, target| {
                let Some(serial) = NonZeroU64::new(*reference) else {
                    return true;
                };
                target.shard != id
                    || !known.alive(target.serial)
                    || has(
                        rows::watcher(target.serial.get(), Id { shard: id, serial }),
                        Some(pid),
                    )
            });
            if self.storage.stopped.get().is_some() {
                return 0;
            }
            // It exits as an actor whose last turn aborted (05 §4.9).
            self.tell(lost, false, "shard_restart", relations);
            return SIGNAL_REDUCTIONS;
        }
    }

    /// The rows of the actor `serial`, which could not be read, are set
    /// aside (contract 06 §9.3): its `actor` row goes to `quarantine`,
    /// its `mailbox` rows go there behind it, so that no recovery finds
    /// them (§7.3), its `relation`, `name` and `due` rows are deleted,
    /// and its `state` rows stay as they are. It counts no more. Returns
    /// its exit reason, and what its own rows say of actors of other
    /// shards, whose rows cannot be read here (contract 08 §7.4).
    fn set_aside(
        &mut self,
        serial: NonZeroU64,
        unreadable: Unreadable,
    ) -> (&'static str, Relations) {
        let own = serial.get();
        let actor = rows::actor(own);
        let Unreadable { error, row, name } = unreadable;
        let value = rows::quarantine(self.storage.incarnation, error, &row);
        self.storage.put(rows::QUARANTINE, &actor, &value);
        self.storage.delete(rows::ACTOR, &actor);
        if let Ok(messages) = self.storage.rows_of(rows::MAILBOX, own) {
            // A row under the serial alone is no message, and would
            // take the place of the actor's row here: it only goes.
            for (rest, message) in messages.into_iter().filter(|(rest, _)| !rest.is_empty()) {
                let key = [actor.as_slice(), &rest].concat();
                self.storage.put(rows::QUARANTINE, &key, &message);
            }
            self.storage.delete_actor(rows::MAILBOX, own);
        }
        let mut abroad = Relations::default();
        if let Ok(related) = self.storage.rows_of(rows::RELATION, own) {
            let id = self.id;
            let said = Relations::read(self.pid(serial), &related);
            abroad.links = said.links;
            abroad.links.retain(|peer| peer.shard != id);
            abroad.monitors = said.monitors;
            abroad.monitors.retain(|_, target| target.shard != id);
            abroad.far = said.far;
        }
        self.storage.delete_actor(rows::RELATION, own);
        // The name, if the registry says it is this actor's.
        if let Some(name) = name.as_deref().filter(|name| crate::store::is_key(name))
            && self.storage.read(|store| store.get(rows::NAME, name)) == Ok(Some(rows::number(own)))
        {
            self.storage.delete(rows::NAME, name);
        }
        // Its `due` row: at its start, or where its own row says. One
        // that is elsewhere goes when its time is looked at.
        let until = rows::read_actor(&row).and_then(|(_, _, until)| until);
        for time in [Some(0), until.filter(|time| *time != 0)]
            .into_iter()
            .flatten()
        {
            let due = rows::due(time, own);
            if self.storage.read(|store| store.get(rows::DUE, &due)) == Ok(Some(Vec::new())) {
                self.storage.delete(rows::DUE, &due);
            }
        }
        self.storage.durable = self.storage.durable.saturating_sub(1);
        self.count = self.count.saturating_sub(1);
        self.vacate();
        self.forget(serial);
        (error, abroad)
    }

    /// The place of an actor that is gone is free again.
    fn vacate(&mut self) {
        if self.over > 0 {
            self.over -= 1;
        } else {
            self.free += 1;
        }
    }

    /// The `due` row `key` with the value `value`: its time and its
    /// actor, if it is one.
    fn read_due(key: &[u8], value: &[u8]) -> Option<(u64, NonZeroU64)> {
        let number = |bytes: &[u8]| <[u8; 8]>::try_from(bytes).ok().map(u64::from_be_bytes);
        let (time, serial) = key.split_at_checked(8).filter(|_| value.is_empty())?;
        Some((number(time)?, NonZeroU64::new(number(serial)?)?))
    }

    /// The recovery is finished: the actors that have something to do
    /// join their run queues (contract 06 §7.3). First those that are
    /// due by the shard's time, in the order of their `due` rows; then
    /// those with a message, in the order of their serials. The others
    /// wait. None has searched its mailbox.
    ///
    /// Who they are is read from the tables `due` and `mailbox`, and of
    /// each its `actor` row for its priority. None is loaded here: an
    /// actor that is not in memory is, when it is first needed, which is
    /// when its slice comes at the latest. This is one step, and what
    /// arrived during the recovery is in the rows it looks at.
    fn finish(&mut self) {
        self.hold_again();
        let issued = self.serials.next_reference();
        // Each with the key of its `due` row, if that is why it is here.
        let mut order: Vec<(NonZeroU64, Option<Vec<u8>>)> = Vec::new();
        let mut due = BTreeSet::new();
        let mut from = Vec::new();
        while let Ok(Some((key, value))) = self.storage.next(rows::DUE, &from) {
            match Self::read_due(&key, &value) {
                Some((time, _)) if time > self.now => break,
                // Of an actor that is in memory, the row it is stored
                // as due at; and any row of another, of which the first
                // gives its place. Which of them is the one it is stored
                // as due at, only its own row says.
                Some((time, serial))
                    if self
                        .actors
                        .get(&serial)
                        .is_none_or(|actor| actor.stored.due == Some(time)) =>
                {
                    if due.insert(serial) {
                        order.push((serial, Some(key.clone())));
                    }
                }
                // No actor's row, or not where its actor is due.
                _ => self.storage.delete(rows::DUE, &key),
            }
            from = key;
            from.push(0);
        }
        let mut from = Vec::new();
        while let Ok(Some((key, _))) = self.storage.next(rows::MAILBOX, &from) {
            let Some((owner, _)) = rows::split(&key) else {
                from = key;
                from.push(0);
                continue;
            };
            if let Some(serial) = NonZeroU64::new(owner)
                && !due.contains(&serial)
            {
                order.push((serial, None));
            }
            match rows::after(owner) {
                Some(next) => from = next,
                None => break,
            }
        }
        for (serial, key) in order {
            if let Some(actor) = self.actors.get_mut(&serial) {
                // One that was loaded during the recovery. An actor that
                // was spawned during it is in its queue already.
                if let Phase::Parked { place } = actor.phase {
                    actor.rouse(place, self.id, issued);
                    self.queues[actor.priority.queue()].push_back((serial, self.now));
                    self.recount(serial);
                }
                continue;
            }
            let Ok(row) = self.storage.actor(serial) else {
                return;
            };
            match row.as_deref().map(rows::read_actor) {
                Some(Some((priority, _, _))) => {
                    self.roused.0.insert(serial);
                    self.queues[Priority::of(priority).queue()].push_back((serial, self.now));
                }
                // Its row cannot be read: it exits here (§9.3).
                Some(None) => {
                    self.present(serial);
                }
                // There is no such actor. A `due` row is nobody's then;
                // a message is nobody's either, and is left.
                None => {
                    if let Some(key) = key {
                        self.storage.delete(rows::DUE, &key);
                    }
                }
            }
        }
        // Those that were loaded during the recovery and have nothing to
        // do wait, with their timeouts.
        for (&serial, actor) in &mut self.actors {
            let Phase::Parked { place } = actor.phase else {
                continue;
            };
            let reference = match place {
                Place::Start => {
                    // At its start and without its `due` row.
                    actor.phase = Phase::Running;
                    self.queues[actor.priority.queue()].push_back((serial, self.now));
                    continue;
                }
                Place::Receive => None,
                Place::ReceiveRef(reference) => Some(reference),
            };
            let timer = actor.stored.until;
            if let Some(time) = timer {
                self.timers.insert((time, serial));
            }
            actor.phase = Phase::Waiting {
                reference,
                timer,
                since: self.now,
            };
            self.idle.insert((self.now, serial));
        }
        self.parked.clear();
        self.roused.1 = issued;
        self.fired = self.now;
    }

    /// The actor that runs next, taken out of its queue.
    fn pick(&mut self) -> Option<(NonZeroU64, u64)> {
        let [max, high, normal] = &mut self.queues;
        if !max.is_empty() {
            max.pop_front()
        } else if normal.is_empty() {
            self.high_run = 0;
            high.pop_front()
        } else if self.high_run < HIGH_RUN && !high.is_empty() {
            self.high_run += 1;
            high.pop_front()
        } else {
            self.high_run = 0;
            normal.pop_front()
        }
    }

    /// One shard slice: runs actors until the slice's reductions are spent
    /// or none is runnable. If that leaves the shard settled, the open
    /// transaction of its store ends ([`Shard::persist`]).
    pub fn run(&mut self) -> Progress {
        if self.storage.stopped.get().is_some() {
            return Progress::Stopped;
        }
        let progress = self.slice();
        self.relieve();
        self.persist();
        if self.storage.stopped.get().is_some() {
            Progress::Stopped
        } else {
            progress
        }
    }

    fn slice(&mut self) -> Progress {
        let mut left = self.config.shard_slice.max(1);
        // The actor that ran last, whose memory is counted again.
        let mut ran = None;
        loop {
            if let Some(serial) = ran.take() {
                self.recount(serial);
            }
            if self.storage.stopped.get().is_some() {
                break;
            }
            // What an exit or a commit has begun is finished before an
            // actor runs. A commit that leads to no signal is complete
            // before the slice ends, whatever is left of it.
            left = left.saturating_sub(self.settle(left));
            if self.storage.stopped.get().is_some() {
                break;
            }
            if self.is_settled() && !self.recovering {
                // Timeouts whose time came while the shard was not
                // settled fire now: after the exit, as if it had been
                // one step.
                self.fire();
                if self.storage.stopped.get().is_some() {
                    break;
                }
            }
            if left == 0 {
                break;
            }
            if !self.is_settled() {
                // An actor that was to time out could not be read, and
                // exits before another runs.
                continue;
            }
            if self.recovering {
                // No actor runs before the recovery is finished
                // (contract 06 §7.2): its next piece, the shard being
                // settled here.
                left = left.saturating_sub(self.recover());
                if !self.recovering {
                    // The first actor runs in a slice of its own, so
                    // that what the recovery cost shortens none.
                    break;
                }
                continue;
            }
            if self.incoming.is_some() {
                // No actor runs before a batch that was taken is applied
                // (contract 08 §6.2): its next record, the shard being
                // settled here.
                left = left.saturating_sub(self.absorb());
                continue;
            }
            let high_run = self.high_run;
            let Some((serial, joined)) = self.pick() else {
                return Progress::Idle;
            };
            ran = Some(serial);
            // One that a recovery put in its queue is loaded when its
            // slice comes, if nothing needed it before (06 §7.3).
            if self.roused.0.contains(&serial) {
                // One that is not there any more is roused no longer.
                if !self.present(serial) {
                    self.roused.0.remove(&serial);
                }
                if !self.is_settled() || self.storage.stopped.get().is_some() {
                    continue;
                }
            }
            let Some(actor) = self.actors.get_mut(&serial) else {
                // It was ended by a signal while it was in its queue.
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
            // One that asked the shard in its slice has what was left of
            // that slice, and no new one.
            let slice = actor.rest.take().map_or(slice, |rest| slice.min(rest));
            let mut budget = Budget::new(slice);
            // An actor in front of a receive first finds its message, at
            // its own cost, and runs only once it has one or has timed out.
            let mut runs = true;
            // What arrived while it waited and was not taken was looked at.
            let unpaid = core::mem::take(&mut actor.unpaid);
            budget.charge(u64::try_from(unpaid / MESSAGES_PER_REDUCTION).unwrap_or(u64::MAX));
            if let Phase::Looking {
                reference,
                until,
                next,
            } = actor.phase
            {
                match actor.look(reference, next, &mut budget) {
                    Looked::Found(index) => {
                        let moved = index.min(actor.mailbox.len() - index - 1);
                        budget.charge(TAKEN_REDUCTIONS.saturating_add(
                            u64::try_from(moved / MOVED_PER_REDUCTION).unwrap_or(u64::MAX),
                        ));
                        if let Some(message) = actor.mailbox.remove(index) {
                            actor.taken = Some(message.size());
                            if self.tracer.wants(trace::MESSAGES, serial) {
                                self.tracer.push(
                                    self.now,
                                    self.config.max_trace_records,
                                    Traced::Taken {
                                        serial,
                                        // With the reason an `'EXIT'`
                                        // or a `'DOWN'` ends with.
                                        bytes: message.bytes.len().saturating_add(
                                            message
                                                .reason
                                                .as_ref()
                                                .map_or(0, |reason| reason.0.len()),
                                        ),
                                    },
                                );
                            }
                            actor.consumed = actor.durable.then_some(message.arrival);
                            let mut document = message.bytes;
                            if let Some(reason) = message.reason {
                                document.extend_from_slice(&reason.0);
                            }
                            actor.process.deliver(document);
                        }
                        actor.phase = Phase::Running;
                    }
                    Looked::Nothing => match until {
                        Until::At(time) if time > self.now => {
                            self.timers.insert((time, serial));
                            actor.phase = Phase::Waiting {
                                reference,
                                timer: Some(time),
                                since: self.now,
                            };
                            if actor.durable {
                                self.idle.insert((self.now, serial));
                            }
                            runs = false;
                        }
                        Until::Never => {
                            actor.phase = Phase::Waiting {
                                reference,
                                timer: None,
                                since: self.now,
                            };
                            if actor.durable {
                                self.idle.insert((self.now, serial));
                            }
                            runs = false;
                        }
                        // No wait at all, or the search took until the
                        // timeout had expired.
                        Until::Now | Until::At(_) => {
                            actor.process.time_out();
                            actor.phase = Phase::Running;
                        }
                    },
                    Looked::Cut(next) => {
                        actor.phase = Phase::Looking {
                            reference,
                            until,
                            next,
                        };
                        runs = false;
                    }
                }
            }
            let mut turn = Turn {
                pid: actor.pid,
                // Actors run only while the shard is settled.
                serials: Issuer {
                    serials: &mut self.serials,
                    storage: &mut self.storage,
                    atoms: &self.atoms,
                    now: self.now,
                    records: self.records.len(),
                    settled: true,
                },
                room: u64::try_from(self.config.shard_bytes)
                    .unwrap_or(u64::MAX)
                    .saturating_sub(self.memory.0),
                // What is counted already: a child that is still being
                // made is, with its spawner, until the spawn ends.
                base: u64::try_from(actor.sent.1)
                    .unwrap_or(u64::MAX)
                    .saturating_add(actor.spawned)
                    .saturating_add(actor.process.spawning_bytes()),
                effects: &mut actor.effects,
                free: &mut self.free,
                spawned: &mut actor.spawned,
                fetches: self.fetches,
                child_words: self.config.actor_words,
                max_state_bytes: self.config.max_state_bytes,
                names: &self.names,
                named: &self.named,
                live: &self.live,
                changes: &mut actor.changes,
                max_message_bytes: self.config.max_message_bytes,
                sent: &mut actor.sent,
                max_sent: (
                    self.config.max_turn_messages,
                    self.config.max_turn_message_bytes,
                ),
                monitored: &mut actor.monitored,
                max_monitored: self
                    .config
                    .max_monitors
                    .saturating_sub(actor.monitors.len()),
                grants: &mut self.grants,
                number: actor.turn,
                asking: &mut actor.asking,
                asked: (
                    self.asked.get(&serial).map_or(0, BTreeSet::len),
                    self.requests.len(),
                    self.request_bytes,
                ),
                max_asked: (
                    self.config.max_actor_requests,
                    self.config.max_requests,
                    self.config.max_request_bytes,
                ),
                calls: self
                    .tracer
                    .wants(trace::CALLS, serial)
                    .then_some(&mut self.calls),
            };
            // A durable actor whose turn has reached its receive writes its
            // continuation, which is still part of the turn.
            let mut settled = None;
            if let Some(settling) = &mut actor.settling {
                runs = false;
                let mut step =
                    settling
                        .2
                        .run(&actor.process, &self.release, &self.atoms, &mut budget);
                // A turn that has spent exactly its ceiling has ended in
                // time if nothing more is charged. What is left is tried:
                // done for nothing, it is done; if it charges, the turn is
                // over its ceiling by that.
                let at_ceiling = budget.overdrawn() == 0
                    && actor.turn_reductions.saturating_add(slice) == ceiling;
                if matches!(step, Ok(Step::Paused)) && at_ceiling {
                    let mut probe = Budget::new(1);
                    step = settling
                        .2
                        .run(&actor.process, &self.release, &self.atoms, &mut probe);
                    budget.charge((1 - probe.left()).saturating_add(probe.overdrawn()));
                }
                settled = Some(match step {
                    Ok(Step::Paused) => None,
                    Ok(Step::Done((process, state))) => {
                        actor.process = process;
                        actor.clean = true;
                        actor.written = Some(state);
                        Some(Ok((settling.0, settling.1)))
                    }
                    Err(SettleError::SystemLimit) => Some(Err(Exit::SystemLimit)),
                    Err(SettleError::Fault(what)) => Some(Err(Exit::Fault(what))),
                });
                if !matches!(settled, Some(None)) {
                    actor.settling = None;
                }
            }
            let durable = actor.durable;
            let turn_number = actor.turn;
            if runs {
                actor.clean = false;
            }
            let outcome = if runs {
                Some(
                    actor
                        .process
                        .run_in(&self.release, &self.atoms, &mut budget, &mut turn),
                )
            } else {
                None
            };
            if self.storage.stopped.get().is_some() {
                // The store failed under the actor, where it reserved
                // serials: nothing follows from what it did.
                break;
            }
            let priority = actor.priority;
            let phase = actor.phase;
            // An actor that is given a slice pays for at least one
            // reduction, so a shard slice always ends.
            let spent = (slice - budget.left()).max(1);
            left = left.saturating_sub(spent);
            // The turn is charged in full, also for what its last
            // instruction cost beyond the slice: no work is free because
            // a slice ended in it.
            let beyond = budget.overdrawn();
            actor.turn_reductions = actor
                .turn_reductions
                .saturating_add(spent)
                .saturating_add(beyond);
            let turn_reductions = actor.turn_reductions;
            if !self.calls.is_empty() {
                self.called(serial);
            }
            self.note(
                trace::SLICES,
                serial,
                Traced::Slice {
                    serial,
                    reductions: spent,
                    beyond,
                },
            );
            if self.trace {
                self.records.push(Record::Slice {
                    pid: self.pid(serial),
                    reductions: spent,
                    beyond,
                });
            }
            if let Some(settled) = settled {
                match settled {
                    None if turn_reductions >= ceiling => self.exit(serial, Exit::TurnLimit),
                    None => self.queues[priority.queue()].push_back((serial, self.now)),
                    Some(Ok(_)) if turn_reductions > ceiling => self.exit(serial, Exit::TurnLimit),
                    Some(Ok((reference, timeout))) => self.end_turn(serial, reference, timeout),
                    // As for any other end of a turn: over its ceiling, it
                    // did not end in time; a defect is reported as what it
                    // is.
                    Some(Err(exit @ Exit::Fault(_))) => self.exit(serial, exit),
                    Some(Err(_)) if turn_reductions > ceiling => {
                        self.exit(serial, Exit::TurnLimit);
                    }
                    Some(Err(exit)) => self.exit(serial, exit),
                }
                continue;
            }
            let Some(outcome) = outcome else {
                // Still searching, or waiting for a message to arrive. The
                // search is part of the turn and of what it may spend.
                if turn_reductions >= ceiling {
                    self.exit(serial, Exit::TurnLimit);
                } else if let Phase::Looking { .. } = phase {
                    self.queues[priority.queue()].push_back((serial, self.now));
                }
                continue;
            };
            let exit = match outcome {
                Outcome::Receive { .. } if turn_reductions > ceiling => Exit::TurnLimit,
                Outcome::Receive { reference, timeout } if durable => {
                    let settle =
                        Settle::new(turn_number.saturating_add(1), self.config.max_state_bytes);
                    if let Some(actor) = self.actors.get_mut(&serial) {
                        actor.settling = Some(Box::new((reference, timeout, settle)));
                    }
                    self.queues[priority.queue()].push_back((serial, self.now));
                    continue;
                }
                Outcome::Receive { reference, timeout } => {
                    self.end_turn(serial, reference, timeout);
                    continue;
                }
                // The turn goes on in another slice, unless it has had all
                // it may have.
                Outcome::Paused | Outcome::Yielded if turn_reductions >= ceiling => Exit::TurnLimit,
                Outcome::Paused | Outcome::Yielded => {
                    self.queues[priority.queue()].push_back((serial, self.now));
                    continue;
                }
                // A module its host may have: the actor waits in its
                // turn, in no run queue, and the host is told once for
                // a module. A turn that has had all it may have waits
                // for nothing.
                Outcome::Wants if turn_reductions >= ceiling => Exit::TurnLimit,
                Outcome::Wants => {
                    let wanted = self
                        .actors
                        .get(&serial)
                        .and_then(|actor| actor.process.wants());
                    if let Some(hash) = wanted.copied()
                        && !self.lacking.contains(&hash)
                    {
                        self.lacking.push(hash);
                        self.records.push(Record::Wanted { hash });
                    }
                    continue;
                }
                // What an actor or the shard is (contract 10 §4): the
                // actor is answered and goes on with what is left of its
                // slice, before the others of its queue. One that had
                // to be read and could not be ends first.
                Outcome::Asks if turn_reductions >= ceiling => Exit::TurnLimit,
                Outcome::Asks => {
                    // What the shard admits by is said with what the
                    // actor holds at its call, wherever its slices fell.
                    self.recount(serial);
                    let asks = self
                        .actors
                        .get(&serial)
                        .and_then(|actor| actor.process.asks());
                    let told = match asks {
                        Some(host::Ask::Actor(of)) => {
                            host::Told::Actor(self.seen(of, Some(serial)))
                        }
                        Some(host::Ask::Shard) => host::Told::Shard(self.whole()),
                        None => {
                            self.exit(serial, Exit::Fault("an actor asks nothing"));
                            continue;
                        }
                    };
                    if let Some(actor) = self.actors.get_mut(&serial) {
                        actor.process.tell(told);
                    }
                    // One that was read for the question need not stay
                    // until the slice of the shard ends (contract 06
                    // §8.1): an actor may ask about many.
                    if self.actors.len() > self.config.max_loaded || self.pressed() {
                        self.relieve();
                    }
                    match budget.left() {
                        0 => self.queues[priority.queue()].push_back((serial, self.now)),
                        rest => {
                            if let Some(actor) = self.actors.get_mut(&serial) {
                                actor.rest = Some(rest);
                            }
                            self.queues[priority.queue()].push_front((serial, joined));
                            // Its slice goes on: it is no further one
                            // of its priority.
                            self.high_run = high_run;
                        }
                    }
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
        if let Some(serial) = ran {
            self.recount(serial);
        }
        if self.is_runnable() {
            Progress::More
        } else {
            Progress::Idle
        }
    }

    /// The turn of `serial` has ended at a receive: it commits (contract 05
    /// §2.3), and the actor then goes on to look for its message.
    fn end_turn(&mut self, serial: NonZeroU64, reference: Option<Id>, timeout: Timeout) {
        let Some(actor) = self.actors.get_mut(&serial) else {
            return;
        };
        // The message the turn took is gone from the mailbox for good.
        if let Some(taken) = actor.taken.take() {
            actor.mailbox_bytes = actor.mailbox_bytes.saturating_sub(taken);
        }
        let effects = core::mem::take(&mut actor.effects);
        let unborn = core::mem::take(&mut actor.spawned);
        self.receivers(&effects);
        if let Some(refused) = self.refused(serial, &effects) {
            // Its row goes with the actor's others, at the exit.
            self.abort(effects);
            self.exit(serial, refused);
            return;
        }
        let consumed = self
            .actors
            .get_mut(&serial)
            .and_then(|actor| actor.consumed.take());
        // The turn commits. Of a durable actor the consumed message goes
        // and the continuation is recorded (contract 06 §6.2, steps 1 and
        // 2); with a store, the store is where it is kept.
        if self.storage.store.is_some()
            && let Some(actor) = self.actors.get_mut(&serial)
            && actor.durable
        {
            if let Some(arrival) = consumed {
                self.storage
                    .delete(rows::MAILBOX, &rows::mailbox(serial.get(), arrival));
            }
            if let Some(state) = actor.written.take() {
                actor.stored.pieces =
                    self.storage
                        .put_state(serial.get(), &state, actor.stored.pieces);
            }
            if let Some(time) = actor.stored.due.take() {
                self.storage
                    .delete(rows::DUE, &rows::due(time, serial.get()));
            }
        }
        self.carry(unborn);
        self.commit = Some(Commit {
            serial,
            effects: effects.into_iter(),
            open: true,
            after: After::Receive { reference, timeout },
            now: self.now,
            unborn,
        });
    }

    /// The turn of `serial` that ended at a receive has committed: the
    /// actor looks for its message, if a signal of its own turn has not
    /// ended it.
    fn receive(&mut self, serial: NonZeroU64, reference: Option<Id>, timeout: Timeout) {
        let Some(actor) = self.actors.get_mut(&serial) else {
            return;
        };
        actor.turn += 1;
        if let Some(state) = actor.written.take() {
            actor.state = state;
        }
        actor.turn_reductions = 0;
        actor.sent = (0, 0);
        actor.monitored = 0;
        actor.asking = (0, 0);
        actor.changes = Changes::default();
        // A timeout is measured from this commit (contract 05 §3.4).
        let until = match timeout {
            Timeout::After(0) => Until::Now,
            Timeout::After(wait) => Until::At(self.now.saturating_add(u64::from(wait))),
            Timeout::Infinity => Until::Never,
        };
        if actor.durable && self.storage.store.is_some() {
            // The commit is complete (contract 06 §6.2, step 4).
            let time = match until {
                Until::Now => Some(self.now),
                Until::At(time) => Some(time),
                Until::Never => None,
            };
            if time != actor.stored.until {
                actor.stored.until = time;
                self.storage.put_actor(
                    serial.get(),
                    actor.priority,
                    actor.trap_exit,
                    &actor.stored,
                    actor.process.bound(),
                );
            }
            if let Some(time) = time {
                actor.stored.due = Some(time);
                self.storage
                    .put(rows::DUE, &rows::due(time, serial.get()), &[]);
            }
        }
        actor.phase = Phase::Looking {
            reference,
            until,
            next: actor.first_candidate(reference, self.id, self.serials.next_reference()),
        };
        self.queues[actor.priority.queue()].push_back((serial, self.now));
        self.recount(serial);
    }

    /// The actors of this shard that `effects` send to or monitor are in
    /// memory: their mailboxes are what the messages must fit, and one
    /// that cannot be read is none, of which a `'DOWN'` comes at once
    /// (contract 05 §2.4).
    fn receivers(&mut self, effects: &[Effect]) {
        for effect in effects {
            if let Effect::Send { to: peer, .. } | Effect::Monitor { target: peer, .. } = effect
                && peer.shard == self.id
            {
                self.present(peer.serial);
            }
        }
    }

    /// What keeps `effects` from being applied, if anything (contract 05
    /// §2.4): the first of them that fails in the state the earlier ones
    /// leave.
    ///
    /// A message must fit its receiver's mailbox with the earlier messages
    /// of the same turn in it. A message to an actor that is not alive is
    /// dropped and fits.
    ///
    /// A name must be free and its actor alive and without a name (§6),
    /// whatever was so when the instruction ran.
    ///
    /// A monitor on nobody puts its `'DOWN'` into the mailbox of `serial`,
    /// the actor whose turn it is, where it counts for the messages that
    /// the turn sends to itself after it (§3.5). What the turn's exit
    /// signals will do is not foreseen (§2.4).
    fn refused(&self, serial: NonZeroU64, effects: &[Effect]) -> Option<Exit> {
        let mut added: BTreeMap<NonZeroU64, (usize, usize)> = BTreeMap::new();
        // What the turn sends to each other shard, in the same way.
        let mut posted: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
        let mut changes = Changes::default();
        for effect in effects {
            match effect {
                Effect::Spawn { serial: child, .. } => {
                    changes.born.insert(*child);
                }
                Effect::Send { to, bytes, .. } if to.shard == self.id => {
                    let (messages, held) = match self.actors.get(&to.serial) {
                        Some(actor) => (actor.messages(), actor.mailbox_bytes),
                        None if changes.born.contains(&to.serial) => (0, 0),
                        None => continue,
                    };
                    let (more, larger) = added.entry(to.serial).or_default();
                    *more += 1;
                    *larger = larger.saturating_add(size(bytes));
                    if messages.saturating_add(*more) > self.config.max_mailbox_messages
                        || held.saturating_add(*larger) > self.config.max_mailbox_bytes
                    {
                        return Some(Exit::MailboxFull);
                    }
                }
                Effect::Monitor { reference, target }
                    if target.shard == self.id
                        && !changes.born.contains(&target.serial)
                        && !self.alive(target.serial) =>
                {
                    let identities = [Term::Reference(*reference), Term::Pid(*target)];
                    let reason = Reason::atom("noproc");
                    let (more, larger) = added.entry(serial).or_default();
                    *more += 1;
                    *larger = larger
                        .saturating_add(size(&notice("DOWN", &identities)))
                        .saturating_add(reason.0.len());
                }
                Effect::Register {
                    name,
                    serial: target,
                } => {
                    let live = changes.born.contains(target) || self.alive(*target);
                    if !live
                        || changes.holder(&self.known(), *name).is_some()
                        || changes.is_named(&self.known(), *target)
                    {
                        return Some(Exit::NameConflict);
                    }
                    changes.give(*name, *target);
                }
                Effect::Unregister(name) => {
                    if let Some(holder) = changes.holder(&self.known(), *name) {
                        changes.take(*name, holder);
                    }
                }
                // A message or an exit signal for an actor of another
                // shard must fit the channel to that shard with those
                // the turn sent there before it (contract 08 §8). What
                // else the turn does to an actor of another shard is
                // never refused. Each is counted where it is asked.
                Effect::Send { to, bytes, .. }
                    if self.overfills(&mut posted, to.shard, size(bytes)) =>
                {
                    return Some(Exit::OutboxFull);
                }
                Effect::Signal { to, reason }
                    if to.shard != self.id
                        && self.overfills(&mut posted, to.shard, reason.0.len()) =>
                {
                    return Some(Exit::OutboxFull);
                }
                _ => {}
            }
        }
        None
    }

    /// The actor `serial` exits (contract 05 §4.1): its last turn commits
    /// or is given up, and then it is gone. Nobody is told here: that, and
    /// a commit, is work for [`Shard::step`].
    fn exit(&mut self, serial: NonZeroU64, exit: Exit) {
        // The last turn commits before the actor is gone, so what it sent
        // to itself is checked like the rest, with the message it took out
        // of its mailbox.
        let Some(actor) = self.actors.get_mut(&serial) else {
            return;
        };
        if let Some(taken) = actor.taken.take() {
            actor.mailbox_bytes = actor.mailbox_bytes.saturating_sub(taken);
        }
        if let Phase::Waiting { timer, since, .. } = actor.phase {
            if let Some(time) = timer {
                self.timers.remove(&(time, serial));
            }
            self.idle.remove(&(since, serial));
        }
        // One that ends in a turn ends that turn: one that looks for a
        // message or waits for one has committed its last.
        // One whose turn has committed and that has not come to its
        // receive is ended by a signal that was held: that turn is told.
        // A search that passed the ceiling of a turn is of the turn it
        // would have begun.
        let turn = match actor.phase {
            Phase::Running => self
                .commit
                .as_ref()
                .is_none_or(|commit| commit.serial != serial),
            // Also one that found nothing and waits, when the ceiling
            // is looked at after it.
            Phase::Looking { .. } | Phase::Waiting { .. } => matches!(exit, Exit::TurnLimit),
            _ => false,
        }
        .then_some((actor.turn, actor.turn_reductions));
        // From here on a signal finds nobody (§4.8).
        actor.phase = Phase::Ending;
        let effects = core::mem::take(&mut actor.effects);
        let unborn = core::mem::take(&mut actor.spawned);
        let refused = if exit.committed() {
            self.receivers(&effects);
            self.refused(serial, &effects)
        } else {
            None
        };
        let exit = refused.unwrap_or(exit);
        if let Some((turn, reductions)) = turn {
            self.note(
                trace::TURNS,
                serial,
                Traced::Turn {
                    serial,
                    turn,
                    outcome: if exit.committed() { 2 } else { 1 },
                    reductions,
                },
            );
        }
        // The record of the exit stands before those of what its last
        // turn did.
        let at = self.records.len();
        if exit.committed() {
            self.carry(unborn);
            self.commit = Some(Commit {
                serial,
                effects: effects.into_iter(),
                open: true,
                after: After::Exit { exit, at },
                now: self.now,
                unborn,
            });
        } else {
            self.abort(effects);
            self.bury(serial, exit, at);
        }
    }

    /// The actor `serial`, whose last turn is over, is gone (contract 05
    /// §4.1). Its links and monitors are told by [`Shard::step`], and not
    /// here: there can be any number of them.
    fn bury(&mut self, serial: NonZeroU64, exit: Exit, at: usize) {
        let Some(actor) = self.actors.remove(&serial) else {
            return;
        };
        self.note(
            trace::EXITS,
            serial,
            Traced::Exit {
                serial,
                how: exit.how(),
            },
        );
        self.uncount(actor.counted);
        // A module that nobody waits for any more is not asked for.
        if let Some(hash) = actor.process.wants()
            && !self.waited(hash)
        {
            self.lacking.retain(|lacking| lacking != hash);
        }
        let Actor {
            process,
            links,
            monitors,
            watchers,
            far,
            unlinks,
            durable,
            stored,
            mailbox,
            consumed,
            ..
        } = actor;
        self.live.remove(&serial);
        self.count = self.count.saturating_sub(1);
        if durable {
            self.storage.durable = self.storage.durable.saturating_sub(1);
        }
        let name = self.named.remove(&serial);
        if let Some(name) = name {
            self.names.remove(&name);
        }
        // What an exit writes (contract 06 §6.2). The rows on the other
        // side of its links and monitors go as their actors are told.
        if self.storage.store.is_some() {
            let related = !links.is_empty()
                || !monitors.is_empty()
                || !watchers.is_empty()
                || !far.is_empty()
                || !unlinks.is_empty();
            let own = serial.get();
            if durable {
                self.storage.delete(rows::ACTOR, &rows::actor(own));
                self.storage.delete_actor(rows::STATE, own);
                if !mailbox.is_empty() || consumed.is_some() {
                    self.storage.delete_actor(rows::MAILBOX, own);
                }
                if related || name.is_some() {
                    self.storage.delete_actor(rows::RELATION, own);
                }
                if let Some(name) = name.and_then(|name| self.atoms.name(name)) {
                    self.storage.delete(rows::NAME, name.as_bytes());
                }
                if let Some(time) = stored.due {
                    self.storage.delete(rows::DUE, &rows::due(time, own));
                }
            } else if stored.rows > 0 {
                self.storage.delete_actor(rows::VOLATILE, own);
            }
        }
        self.vacate();
        self.forget(serial);
        let pid = self.pid(serial);
        // The reason is worked out only if somebody is told.
        let told = !links.is_empty() || !watchers.is_empty() || !far.is_empty();
        if told || !monitors.is_empty() {
            let reason = if told {
                self.reason(&exit, &process)
            } else {
                Reason::atom("normal")
            };
            self.telling = Some(Telling {
                pid,
                durable,
                reason,
                links,
                watchers,
                far,
                monitors,
                abroad: None,
            });
        }
        let record = Record::Exited {
            pid,
            exit,
            remains: Box::new(process),
        };
        self.records.insert(at.min(self.records.len()), record);
    }

    /// The exit reason of an actor that ended with `exit`, as its links
    /// and monitors get it (contract 05 §1.3, §1.4, §4.1). `process` is
    /// what the actor left.
    fn reason(&self, exit: &Exit, process: &Process) -> Reason {
        let (class, word) = match exit {
            Exit::Normal => return Reason::atom("normal"),
            Exit::HeapLimit => return Reason::atom("heap_limit"),
            Exit::TurnLimit => return Reason::atom("turn_limit"),
            Exit::MailboxFull => return Reason::atom("mailbox_full"),
            Exit::OutboxFull => return Reason::atom("outbox_full"),
            Exit::NameConflict => return Reason::atom("name_conflict"),
            Exit::SystemLimit => return Reason::atom("system_limit"),
            Exit::Signal(reason) => return reason.clone(),
            // A defect of the runtime, which no contract names.
            Exit::Unsupported(_) | Exit::Fault(_) => return Reason::atom("system_limit"),
            Exit::Raised { class, reason } => (*class, *reason),
        };
        // The actor is gone and cannot pay for this. It is at most what
        // one message may be.
        let limit = self.config.max_message_bytes;
        let mut encode = Encode::term(word, Context::Storage, limit);
        match encode.run(process.arena(), &self.atoms, &mut Budget::new(u64::MAX)) {
            Ok(Step::Done(term)) if class == Class::Throw => {
                let reason = Reason::nocatch(&term);
                if reason.0.len() > limit {
                    Reason::atom("too_large")
                } else {
                    reason
                }
            }
            Ok(Step::Done(term)) => Reason::encoded(term),
            Err(EncodeError::TooLarge) => Reason::atom("too_large"),
            _ => Reason::atom("invalid_reason"),
        }
    }

    /// Does what an exit or a commit has begun, until the shard is
    /// settled or the next piece would cost more than nothing with `left`
    /// reductions spent. Returns what it spent.
    fn settle(&mut self, left: u64) -> u64 {
        let mut spent = 0u64;
        while !self.is_settled() && self.storage.stopped.get().is_none() {
            let costs =
                self.telling.is_some() || !self.broken.is_empty() || !self.signals.is_empty();
            if costs && spent >= left {
                break;
            }
            spent = spent.saturating_add(self.step());
            // What an exit tells need not all be in memory at once: one
            // that was told and waits may be dropped before the next is
            // loaded (contract 06 §8.1).
            if self.actors.len() > self.config.max_loaded || self.pressed() {
                self.relieve();
            }
        }
        spent
    }

    /// One piece of the work that is under way, and what it costs the
    /// shard slice. In this order: somebody is told of the exit that is
    /// being told; or a signal is handled; or the commit that is under way
    /// applies its next effect, and when it has none left, lets the
    /// signals for its own actor through and then ends.
    ///
    /// So an exit's signals are all in the queue before the next one is
    /// handled, and a signal and all that follows from it is handled where
    /// its effect stands among the others of its turn, before a later
    /// effect is applied.
    fn step(&mut self) -> u64 {
        if let Some(telling) = &mut self.telling {
            let pid = telling.pid;
            let reason = telling.reason.clone();
            // The row on the other side that goes with what is undone. An
            // actor that was dropped from memory is loaded to be told.
            let mut gone = None;
            // What a record with the reason costs more than the piece:
            // its bytes are copied for each, as those of a record that
            // is applied are decoded.
            let mut copied = 0;
            if let Some(peer) = telling.links.pop_first() {
                if peer.shard != self.id {
                    // An actor of another shard is told over the channel
                    // (contract 08 §4.1).
                    let document = self.abroad();
                    let body = Body::Exit {
                        from: pid.serial.get(),
                        to: peer.serial.get(),
                        reason: &document,
                    };
                    copied = document.len();
                    self.post(peer.shard, body.encode(), true);
                } else {
                    self.present(peer.serial);
                    if let Some(actor) = self.actors.get_mut(&peer.serial)
                        && actor.links.remove(&pid)
                    {
                        gone = Some((peer.serial, rows::link(peer.serial.get(), pid)));
                    }
                    self.signals.push_back(Signal::Exit {
                        to: peer.serial,
                        from: pid,
                        reason,
                        sent: false,
                    });
                }
            } else if let Some((reference, watcher)) = telling.watchers.pop_first() {
                self.present(watcher);
                if let Some(actor) = self.actors.get_mut(&watcher)
                    && actor.monitors.remove(&reference).is_some()
                {
                    gone = Some((watcher, rows::monitor(watcher.get(), reference)));
                }
                if let Some(serial) = NonZeroU64::new(reference) {
                    self.signals.push_back(Signal::Down {
                        to: watcher,
                        reference: Id {
                            shard: self.id,
                            serial,
                        },
                        pid,
                        reason,
                    });
                }
            } else if let Some((reference, holder)) = telling.far.pop_first() {
                let document = self.abroad();
                let body = Body::Down {
                    reference: reference.serial.get(),
                    from: pid.serial.get(),
                    to: holder.get(),
                    reason: &document,
                };
                copied = document.len();
                self.post(reference.shard, body.encode(), true);
            } else if let Some((reference, target)) = telling.monitors.pop_first() {
                if target.shard != self.id {
                    if reference != 0 {
                        let body = Body::Demonitor {
                            reference,
                            from: pid.serial.get(),
                            to: target.serial.get(),
                        };
                        self.post(target.shard, body.encode(), true);
                    }
                } else if self.present(target.serial)
                    && let Some(actor) = self.actors.get_mut(&target.serial)
                    && actor.watchers.remove(&reference).is_some()
                    && let Some(reference) = NonZeroU64::new(reference)
                {
                    let reference = Id {
                        shard: self.id,
                        serial: reference,
                    };
                    gone = Some((target.serial, rows::watcher(target.serial.get(), reference)));
                }
            }
            // While the exit is still being told, so that the row is found
            // where the actor that is gone was durable.
            if let Some((owner, key)) = gone {
                self.relate(owner, pid, &key, None);
            }
            if let Some(telling) = &self.telling
                && telling.links.is_empty()
                && telling.watchers.is_empty()
                && telling.far.is_empty()
                && telling.monitors.is_empty()
            {
                self.telling = None;
            }
            return TOLD_REDUCTIONS.saturating_add(
                u64::try_from(copied / RECORD_BYTES_PER_REDUCTION).unwrap_or(u64::MAX),
            );
        }
        if let Some((serial, reason, abroad)) = self.broken.pop_front() {
            // It exits before anything else is handled: to every signal
            // it is gone already.
            let mut relations = self.related(serial);
            // The actors of other shards are told from its own rows.
            relations.links.extend(abroad.links);
            relations.monitors.extend(abroad.monitors);
            relations.far = abroad.far;
            self.tell(serial, true, reason, relations);
            return SIGNAL_REDUCTIONS;
        }
        if let Some(signal) = self.signals.pop_front() {
            // A turn is never undone by what its own effects lead to: an
            // exit signal for the actor that commits waits for the end of
            // the commit (contract 05 §4.8).
            if let Signal::Exit { to, .. } = &signal
                && self
                    .commit
                    .as_ref()
                    .is_some_and(|commit| commit.open && commit.serial == *to)
            {
                self.held.push(signal);
                return 0;
            }
            match signal {
                Signal::Exit {
                    to,
                    from,
                    reason,
                    sent,
                } => self.signal(to, from, reason, sent),
                Signal::Down {
                    to,
                    reference,
                    pid,
                    reason,
                } => {
                    let identities = [Term::Reference(reference), Term::Pid(pid)];
                    let document = notice("DOWN", &identities);
                    self.arrive(to, document, Some(reason), Some(reference));
                }
            }
            return SIGNAL_REDUCTIONS;
        }
        let Some(commit) = &mut self.commit else {
            return 0;
        };
        let serial = commit.serial;
        if let Some(effect) = commit.effects.next() {
            self.apply(serial, effect);
        } else if commit.open {
            // The effects are all applied: now the actor's own signals.
            commit.open = false;
            let committed = matches!(commit.after, After::Receive { .. });
            self.signals.extend(self.held.drain(..));
            // The turn has committed, whatever a signal that was held
            // does to its actor before it looks for a message.
            if committed {
                self.turned(serial);
            }
        } else if let Some(commit) = self.commit.take() {
            match commit.after {
                After::Receive { reference, timeout } => self.receive(serial, reference, timeout),
                After::Exit { exit, at } => self.bury(serial, exit, at),
            }
        }
        0
    }

    /// An exit signal from `from` reaches the actor `to` (contract 05
    /// §4.2, §4.3, §4.7), with the value of `trap_exit` that its last
    /// commit left (§4.6).
    fn signal(&mut self, to: NonZeroU64, from: Id, reason: Reason, sent: bool) {
        self.present(to);
        let traps = match self.actors.get(&to) {
            Some(actor) if !matches!(actor.phase, Phase::Ending) => actor.trap_exit,
            _ => return,
        };
        if sent && reason.is("kill") {
            // Not `kill`: the actors linked with it see an ordinary
            // reason, and the kill goes no further.
            self.exit(to, Exit::Signal(Reason::atom("killed")));
        } else if traps {
            let document = notice("EXIT", &[Term::Pid(from)]);
            self.arrive(to, document, Some(reason), None);
        } else if !reason.is("normal") {
            // The turn it is in, if it is in one, is aborted.
            self.exit(to, Exit::Signal(reason));
        }
    }

    /// Applies one effect of a turn of `serial` (contract 05 §2.3). A
    /// commit is not inside another: an actor that a signal ends has no
    /// turn to commit.
    fn apply(&mut self, serial: NonZeroU64, effect: Effect) {
        let pid = self.pid(serial);
        match effect {
            Effect::Spawn {
                serial: child,
                pid,
                child: process,
                priority,
                durable,
                state,
                bond,
            } => {
                let born = process.born_bytes(&state);
                if let Some(commit) = &mut self.commit {
                    commit.unborn = commit.unborn.wrapping_sub(born);
                }
                self.uncount((born, born));
                self.admit(child, pid, *process, priority, durable, Some(serial));
                self.store_child(child, priority, durable, state);
                self.recount(child);
                self.bind(serial, child, bond);
            }
            // What `refused` could not foresee is an exit signal of
            // this turn that ended the actor: its name would be gone
            // with it.
            Effect::Register {
                name,
                serial: target,
            } => {
                if self.present(target)
                    && self.known().holder(name).is_none()
                    && !self.named.contains_key(&target)
                {
                    self.names.insert(name, target);
                    self.named.insert(target, name);
                    self.name(name, target, true);
                }
            }
            // The holder need not be in memory for its name to go.
            Effect::Unregister(name) => {
                if let Some(holder) = self.known().holder(name) {
                    self.names.remove(&name);
                    self.named.remove(&holder);
                    self.name(name, holder, false);
                }
            }
            Effect::Send { to, bytes, key } => {
                self.note(
                    trace::MESSAGES,
                    serial,
                    Traced::Sent {
                        from: serial,
                        shard: to.shard,
                        to: to.serial,
                        bytes: bytes.len(),
                    },
                );
                if to.shard == self.id {
                    self.arrive(to.serial, bytes, None, key);
                } else {
                    // What a volatile actor sends to another shard is
                    // kept in memory only (contract 08 §2.3).
                    let durable = self.actors.get(&serial).is_some_and(|actor| actor.durable);
                    self.post(to.shard, channel::message(to.serial.get(), &bytes), durable);
                }
            }
            Effect::Link(peer) => self.link(serial, pid, peer),
            Effect::Unlink(peer) => {
                let had = self
                    .actors
                    .get_mut(&serial)
                    .is_some_and(|actor| actor.links.remove(&peer));
                if had {
                    self.relate(serial, peer, &rows::link(serial.get(), peer), None);
                }
                if peer.shard != self.id {
                    // The other side is removed where it is, and until
                    // that shard has said so its links are passed over
                    // (contract 08 §4.2).
                    if had {
                        self.unanswered(serial, peer, true);
                        let body = Body::Unlink {
                            from: serial.get(),
                            to: peer.serial.get(),
                        };
                        self.post(peer.shard, body.encode(), true);
                    }
                } else if self.present(peer.serial)
                    && let Some(actor) = self.actors.get_mut(&peer.serial)
                    && actor.links.remove(&pid)
                {
                    let key = rows::link(peer.serial.get(), pid);
                    self.relate(peer.serial, pid, &key, None);
                }
            }
            Effect::Monitor { reference, target } => {
                self.monitor(serial, reference, target);
            }
            Effect::Demonitor(reference) => {
                if reference.shard == self.id
                    && let Some(actor) = self.actors.get_mut(&serial)
                    && let Some(target) = actor.monitors.remove(&reference.serial.get())
                {
                    let key = rows::monitor(serial.get(), reference.serial.get());
                    self.relate(serial, target, &key, None);
                    if target.shard != self.id {
                        let body = Body::Demonitor {
                            reference: reference.serial.get(),
                            from: serial.get(),
                            to: target.serial.get(),
                        };
                        self.post(target.shard, body.encode(), true);
                    } else if self.present(target.serial)
                        && let Some(actor) = self.actors.get_mut(&target.serial)
                        && actor.watchers.remove(&reference.serial.get()).is_some()
                    {
                        let key = rows::watcher(target.serial.get(), reference);
                        self.relate(target.serial, pid, &key, None);
                    }
                }
            }
            Effect::Signal { to, reason } => {
                if to.shard == self.id {
                    self.signals.push_back(Signal::Exit {
                        to: to.serial,
                        from: pid,
                        reason,
                        sent: true,
                    });
                } else {
                    // Like a message: in memory only if a volatile
                    // actor sent it (contract 08 §2.3).
                    let durable = self.actors.get(&serial).is_some_and(|actor| actor.durable);
                    let body = Body::Signal {
                        from: serial.get(),
                        to: to.serial.get(),
                        reason: &[&[VERSION][..], &reason.0].concat(),
                    };
                    self.post(to.shard, body.encode(), durable);
                }
            }
            Effect::Rebind => {
                if let Some(actor) = self.actors.get_mut(&serial) {
                    // The process is of the last release its turn
                    // said, which a turn that went there and back did
                    // not change.
                    let (before, now) = (actor.process.bound(), actor.process.binding());
                    actor.process.settle();
                    if actor.durable && before != now {
                        self.storage.put_actor(
                            serial.get(),
                            actor.priority,
                            actor.trap_exit,
                            &actor.stored,
                            now,
                        );
                    }
                }
            }
            Effect::TrapExit(traps) => {
                if let Some(actor) = self.actors.get_mut(&serial)
                    && actor.trap_exit != traps
                {
                    actor.trap_exit = traps;
                    if actor.durable {
                        self.storage.put_actor(
                            serial.get(),
                            actor.priority,
                            traps,
                            &actor.stored,
                            actor.process.bound(),
                        );
                    }
                }
            }
            Effect::Request {
                reference,
                function,
                checked,
                turn,
                index,
                name,
                arguments,
            } => {
                // The requests of an actor end with it (contract 09
                // §3.5): its last turn asks nothing.
                let durable = match self.actors.get(&serial) {
                    Some(actor) if !matches!(actor.phase, Phase::Ending) => actor.durable,
                    _ => return,
                };
                let request = Request {
                    reference,
                    actor: pid,
                    turn,
                    index,
                    function: function as u8,
                    class: checked.class,
                    begun: false,
                    // Its time is measured from this commit (09 §5.4).
                    until: self
                        .commit
                        .as_ref()
                        .map_or(self.now, |commit| commit.now)
                        .saturating_add(checked.timeout),
                    name,
                    arguments,
                };
                self.records
                    .push(Record::Requested(Box::new(request.clone())));
                self.hold(request, durable, true, true);
            }
        }
    }

    /// Holds `request` until its reply. One that is `stored` is that of
    /// a durable actor: it has its row, which is written here if `new`
    /// says it is not there yet, and does not count for the shard's
    /// budget (contract 09 §6, §7.2).
    fn hold(&mut self, request: Request, stored: bool, new: bool, given: bool) {
        let reference = request.reference.serial.get();
        let bytes = request.arguments.len();
        if stored && new && self.storage.store.is_some() {
            self.storage.format.0 = self.storage.format.0.max(rows::FORMAT_REQUESTS);
            self.storage
                .put(rows::HOST_CALL, &rows::actor(reference), &request.row());
        }
        self.weigh(if stored { 0 } else { bytes }, bytes, true);
        self.request_bytes = self.request_bytes.saturating_add(bytes);
        self.deadlines.insert((request.until, reference));
        self.asked
            .entry(request.actor.serial)
            .or_default()
            .insert(reference);
        self.requests.insert(
            reference,
            Held {
                request,
                stored,
                given,
            },
        );
    }

    /// The request under the Reference `reference` is held no longer:
    /// its row goes in the open transaction.
    fn unhold(&mut self, reference: u64) -> Option<Held> {
        let held = self.requests.remove(&reference)?;
        let (request, stored) = (&held.request, held.stored);
        let bytes = request.arguments.len();
        if stored && self.storage.store.is_some() {
            self.storage
                .delete(rows::HOST_CALL, &rows::actor(reference));
        }
        self.weigh(if stored { 0 } else { bytes }, bytes, false);
        self.request_bytes = self.request_bytes.saturating_sub(bytes);
        self.deadlines.remove(&(request.until, reference));
        // One that a recovery was to answer, and whose actor ended
        // between two of its pieces.
        if !self.interrupted.is_empty() {
            self.interrupted.retain(|waiting| *waiting != reference);
        }
        if let Entry::Occupied(mut asked) = self.asked.entry(request.actor.serial) {
            asked.get_mut().remove(&reference);
            if asked.get().is_empty() {
                asked.remove();
            }
        }
        Some(held)
    }

    /// The requests of the actor `serial`, which is gone, end with it
    /// (contract 09 §3.5): nothing arrives for them, and the host is
    /// told that they are no longer wanted. At most
    /// `max_actor_requests`, and what a turn of the actor asked beside
    /// them.
    fn forget(&mut self, serial: NonZeroU64) {
        let asked = self.asked.get(&serial).cloned().unwrap_or_default();
        for reference in asked {
            if let Some(held) = self.unhold(reference)
                && held.given
            {
                self.records.push(Record::Unwanted {
                    reference: held.request.reference,
                });
            }
        }
    }

    /// The one reply to the request under `reference` (contract 09
    /// §3.4): `{host_reply, Ref, Result}` in the mailbox of its actor,
    /// in the transaction that deletes its row. Like `'DOWN'` it is
    /// never refused by a full mailbox. The atoms of `result` are in the
    /// table. `false` if there is no such request.
    fn answer(&mut self, reference: u64, result: Term) -> bool {
        let Some(Held { request, .. }) = self.unhold(reference) else {
            return false;
        };
        self.note(
            trace::CALLS,
            request.actor.serial,
            Traced::Reply {
                serial: request.actor.serial,
                reference: request.reference.serial.get(),
                ok: matches!(&result, Term::Tuple(tuple)
                    if matches!(tuple.elements(), [tag, _] if *tag == word("ok"))),
            },
        );
        let reference = Term::Reference(request.reference);
        let message = Term::tuple(alloc::vec![word("host_reply"), reference, result]);
        let bytes = message
            .as_ref()
            .and_then(|message| encode_document(message, Context::Storage, usize::MAX).ok());
        if let Some(bytes) = bytes {
            self.arrive(request.actor.serial, bytes, None, Some(request.reference));
        }
        true
    }

    /// The host is about to make the request under `reference`
    /// (contract 09 §5.3): one of the class Once is marked begun, in its
    /// row too. An input: the host acts only when what this wrote is
    /// committed ([`Shard::persist`]). `false` if there is no such
    /// request any more, or the shard has stopped: the host then does
    /// not act.
    pub fn begun(&mut self, reference: Id) -> bool {
        if self.storage.stopped.get().is_some() || reference.shard != self.id {
            return false;
        }
        // One the host of this life was not given is not its to make.
        let held = self.requests.get_mut(&reference.serial.get());
        let Some(held) = held.filter(|held| held.given) else {
            return false;
        };
        if held.request.class == host::Class::Once && !held.request.begun {
            held.request.begun = true;
            if held.stored && self.storage.store.is_some() {
                let row = held.request.row();
                self.storage
                    .put(rows::HOST_CALL, &rows::actor(reference.serial.get()), &row);
            }
        }
        self.storage.stopped.get().is_none()
    }

    /// Takes the result of the request under `reference` from the host:
    /// `{ok, Value}` or `{error, Reason}` (contract 09 §3.4, §9.3). The
    /// actor that asked gets its one reply. A result that is larger than
    /// a message may be is given as `{error, too_large}`, and one whose
    /// atoms the shard's table has no room for as `{error, {failed,
    /// <<"atom_limit">>}}`.
    ///
    /// `Ok(false)` if there is no such request any more: it timed out,
    /// or its actor ended, and the result is dropped. So is one for a
    /// request the host of this life was not given.
    ///
    /// `result` is taken as it is: that it holds nothing a host may not
    /// give (a Pid, a Capability) is for whoever decodes it from
    /// outside to hold (contract 09 §9.3), as of [`Shard::send`].
    pub fn result(&mut self, reference: Id, result: &Term) -> Result<bool, ResultError> {
        if self.storage.stopped.get().is_some() {
            return Err(ResultError::Stopped);
        }
        let is_result = matches!(result, Term::Tuple(tuple)
            if matches!(tuple.elements(), [tag, _] if *tag == word("ok") || *tag == word("error")));
        if !is_result {
            return Err(ResultError::BadInput);
        }
        let serial = reference.serial.get();
        let Some(held) = self
            .requests
            .get(&serial)
            .filter(|held| reference.shard == self.id && held.given)
        else {
            return Ok(false);
        };
        // One that is made once has a result when the host said that it
        // makes it, but for the two that say it did not (contract 10 §8).
        if held.request.class == host::Class::Once && !held.request.begun && !unmade(result) {
            return Err(ResultError::BadInput);
        }
        let fits = encode_document(result, Context::Storage, self.config.max_message_bytes).is_ok();
        let result = if !fits {
            failure(word("too_large"))
        } else if new_atoms(result, &self.atoms) > self.atoms.free_slots()
            || Arena::new(self.id, usize::MAX)
                .import(result, &mut self.atoms)
                .is_err()
        {
            let text = Term::binary(b"atom_limit".to_vec()).unwrap_or(Term::Nil);
            failure(Term::tuple(alloc::vec![word("failed"), text]).unwrap_or(Term::Nil))
        } else {
            result.clone()
        };
        self.answer(serial, result);
        match self.storage.stopped.get() {
            Some(_) => Err(ResultError::Stopped),
            None => Ok(true),
        }
    }

    /// The requests the shard holds, in the order of their References.
    pub fn requests(&self) -> impl Iterator<Item = &Request> {
        self.requests.values().map(|held| &held.request)
    }

    /// Reads the rows of `host_call`, once in a life (contract 09
    /// §7.2): the unanswered requests of durable actors are held again.
    /// One of the class Once that was begun is to be answered
    /// `interrupted` and is not given to the host; every other is, as a
    /// new one. A row that is no request's, or of an actor that is not
    /// there, goes.
    fn ask_again(&mut self) {
        self.reasked = true;
        let mut from = Vec::new();
        while let Ok(Some((key, value))) = self.storage.next(rows::HOST_CALL, &from) {
            from.clone_from(&key);
            from.push(0);
            let request = <[u8; 8]>::try_from(key.as_slice())
                .ok()
                .and_then(|serial| Request::read(self.id, u64::from_be_bytes(serial), &value))
                .filter(|request| {
                    !self.requests.contains_key(&request.reference.serial.get())
                        && self.alive(request.actor.serial)
                });
            let Some(request) = request else {
                self.storage.delete(rows::HOST_CALL, &key);
                continue;
            };
            if request.class == host::Class::Once && request.begun {
                self.interrupted.push_back(request.reference.serial.get());
                self.hold(request, true, false, false);
                continue;
            }
            // One whose time has come is timed out before it would be
            // made again (09 §5.4): the shard was told the time first.
            let given = request.until > self.now;
            if given {
                self.records
                    .push(Record::Requested(Box::new(request.clone())));
            }
            self.hold(request, true, false, given);
        }
    }

    /// `LINK` at commit (contract 05 §4.4).
    fn link(&mut self, serial: NonZeroU64, pid: Id, peer: Id) {
        if peer == pid {
            return;
        }
        // Whether an actor of another shard is alive is known there, and
        // said by its answer (contract 08 §4.1).
        let alive = peer.shard != self.id
            || self.present(peer.serial)
                && match self.actors.get_mut(&peer.serial) {
                    Some(actor) if !matches!(actor.phase, Phase::Ending) => {
                        if actor.links.insert(pid) {
                            let key = rows::link(peer.serial.get(), pid);
                            self.relate(peer.serial, pid, &key, Some(&[]));
                        }
                        true
                    }
                    _ => false,
                };
        if !alive {
            self.signals.push_back(Signal::Exit {
                to: serial,
                from: peer,
                reason: Reason::atom("noproc"),
                sent: false,
            });
        } else if let Some(actor) = self.actors.get_mut(&serial)
            && actor.links.insert(peer)
        {
            self.relate(serial, peer, &rows::link(serial.get(), peer), Some(&[]));
            if peer.shard != self.id {
                let body = Body::Link {
                    from: serial.get(),
                    to: peer.serial.get(),
                };
                self.post(peer.shard, body.encode(), true);
            }
        }
    }

    /// The actor `serial` has one more unlink that the actor `peer` of
    /// another shard has not answered, or one fewer (contract 08 §4.2,
    /// §7.3). A durable actor's count has a row.
    fn unanswered(&mut self, serial: NonZeroU64, peer: Id, more: bool) {
        let Some(actor) = self.actors.get_mut(&serial) else {
            return;
        };
        let before = actor.unlinks.get(&peer).copied().unwrap_or(0);
        let count = if more {
            before.saturating_add(1)
        } else {
            before.saturating_sub(1)
        };
        if count == before {
            return;
        }
        if count == 0 {
            actor.unlinks.remove(&peer);
        } else {
            actor.unlinks.insert(peer, count);
        }
        if actor.durable {
            let key = rows::unlinks(serial.get(), peer);
            if count == 0 {
                self.storage.delete(rows::RELATION, &key);
            } else {
                self.storage
                    .put(rows::RELATION, &key, &rows::number(u64::from(count)));
            }
        }
    }

    /// The reason of the exit that is being told, as a document for
    /// another shard (contract 08 §3.1): the reason itself, or
    /// `invalid_reason` if it is not a term that may leave the shard.
    fn abroad(&mut self) -> Vec<u8> {
        let Some(telling) = &mut self.telling else {
            return Vec::new();
        };
        telling
            .abroad
            .get_or_insert_with(|| {
                let document = [&[VERSION][..], &telling.reason.0].concat();
                let options = DecodeOptions::new(Context::Channel, usize::MAX);
                match decode_document(&document, &options) {
                    Ok(_) => document,
                    Err(_) => [&[VERSION][..], &atom_bytes("invalid_reason")].concat(),
                }
            })
            .clone()
    }

    /// Writes the row `key` of the actor `owner` for a link or a monitor
    /// whose other actor is `other`, with `value`, or deletes it (contract
    /// 06 §5.6). A durable actor has a row for each; a volatile one only
    /// where the other actor is a durable actor of this shard, or an
    /// actor of another shard (contract 08 §7.3).
    fn relate(&mut self, owner: NonZeroU64, other: Id, key: &[u8], value: Option<&[u8]>) {
        if self.storage.store.is_none() {
            return;
        }
        let durable = |serial: NonZeroU64| match self.actors.get(&serial) {
            Some(actor) => actor.durable,
            // It has exited, and this is its exit being told; or it is
            // not in memory, as only a durable actor can be.
            None => match &self.telling {
                Some(telling) if telling.pid.serial == serial => telling.durable,
                _ => self.storage.holds(serial),
            },
        };
        let table = if durable(owner) {
            rows::RELATION
        } else if other.shard != self.id || durable(other.serial) {
            let Some(actor) = self.actors.get_mut(&owner) else {
                return;
            };
            actor.stored.rows = match value {
                Some(_) => actor.stored.rows + 1,
                None => actor.stored.rows.saturating_sub(1),
            };
            rows::VOLATILE
        } else {
            return;
        };
        match value {
            Some(value) => self.storage.put(table, key, value),
            None => self.storage.delete(table, key),
        }
    }

    /// Writes that the actor `serial` has the name `name`, or that it has
    /// it no more, if it is durable (contract 06 §5.6).
    fn name(&mut self, name: u32, serial: NonZeroU64, given: bool) {
        // An actor that is not in memory is durable.
        let durable = match self.actors.get(&serial) {
            Some(actor) => actor.durable,
            None => self.storage.holds(serial),
        };
        if !durable {
            return;
        }
        let Some(text) = self.atoms.name(name) else {
            return;
        };
        let key = rows::relation(serial.get(), rows::NAMED);
        if given {
            let mut holder = Vec::new();
            ravm_format::wire::write_uleb(&mut holder, serial.get());
            self.storage.put(rows::NAME, text.as_bytes(), &holder);
            self.storage.put(rows::RELATION, &key, text.as_bytes());
        } else {
            self.storage.delete(rows::NAME, text.as_bytes());
            self.storage.delete(rows::RELATION, &key);
        }
    }

    /// Joins the new actor `child` to its spawner `serial` (contract 05
    /// §5.3), in the step that made it.
    fn bind(&mut self, serial: NonZeroU64, child: NonZeroU64, bond: Bond) {
        let (parent, born) = (self.pid(serial), self.pid(child));
        match bond {
            Bond::None => {}
            Bond::Link => {
                if let Some(spawner) = self.actors.get_mut(&serial)
                    && spawner.links.insert(born)
                {
                    self.relate(serial, born, &rows::link(serial.get(), born), Some(&[]));
                }
                if let Some(actor) = self.actors.get_mut(&child)
                    && actor.links.insert(parent)
                {
                    self.relate(child, parent, &rows::link(child.get(), parent), Some(&[]));
                }
            }
            Bond::Monitor(reference) => {
                let number = reference.serial.get();
                if let Some(spawner) = self.actors.get_mut(&serial)
                    && spawner.monitors.insert(number, born).is_none()
                {
                    let key = rows::monitor(serial.get(), number);
                    self.relate(serial, born, &key, Some(&rows::id(born)));
                }
                if let Some(actor) = self.actors.get_mut(&child)
                    && actor.watchers.insert(number, serial).is_none()
                {
                    let key = rows::watcher(child.get(), reference);
                    self.relate(child, parent, &key, Some(&rows::id(parent)));
                }
            }
        }
    }

    /// `MONITOR` at commit (contract 05 §4.5).
    fn monitor(&mut self, serial: NonZeroU64, reference: Id, target: Id) {
        // Whether an actor of another shard is alive is known there, and
        // said by its answer (contract 08 §4.1).
        let alive = target.shard != self.id
            || self.present(target.serial)
                && match self.actors.get_mut(&target.serial) {
                    Some(actor)
                        if !matches!(actor.phase, Phase::Ending) || target.serial == serial =>
                    {
                        if actor
                            .watchers
                            .insert(reference.serial.get(), serial)
                            .is_none()
                        {
                            let holder = self.pid(serial);
                            let key = rows::watcher(target.serial.get(), reference);
                            self.relate(target.serial, holder, &key, Some(&rows::id(holder)));
                        }
                        true
                    }
                    _ => false,
                };
        if !alive {
            self.signals.push_back(Signal::Down {
                to: serial,
                reference,
                pid: target,
                reason: Reason::atom("noproc"),
            });
        } else if let Some(actor) = self.actors.get_mut(&serial)
            && actor
                .monitors
                .insert(reference.serial.get(), target)
                .is_none()
        {
            let key = rows::monitor(serial.get(), reference.serial.get());
            self.relate(serial, target, &key, Some(&rows::id(target)));
            if target.shard != self.id {
                let body = Body::Monitor {
                    reference: reference.serial.get(),
                    from: serial.get(),
                    to: target.serial.get(),
                };
                self.post(target.shard, body.encode(), true);
            }
        }
    }

    /// Puts a message in the mailbox of `serial`, if that actor is alive,
    /// and wakes it if it waits for such a message.
    /// `reason` ends the document of an `'EXIT'` or a `'DOWN'`.
    fn arrive(
        &mut self,
        serial: NonZeroU64,
        bytes: Vec<u8>,
        reason: Option<Reason>,
        key: Option<Id>,
    ) {
        let mut stamp = self.serials.next_reference();
        self.present(serial);
        let Some(actor) = self.actors.get_mut(&serial) else {
            return;
        };
        // A message from outside may hold a reference that names this shard
        // and that the shard has not made. It is stamped as if it had, and
        // stamps never go down, so that the search for it is not misled.
        if let Some(key) = key
            && key.shard == self.id
        {
            stamp = stamp.max(key.serial.get().saturating_add(1));
        }
        if let Some(last) = actor.mailbox.back() {
            stamp = stamp.max(last.stamp);
        }
        let mut message = Message {
            bytes,
            reason,
            key,
            stamp,
            arrival: 0,
        };
        if actor.durable {
            message.arrival = self.storage.arrivals;
            self.storage.arrivals += 1;
            if self.storage.store.is_some() {
                self.storage.put(
                    rows::MAILBOX,
                    &rows::mailbox(serial.get(), message.arrival),
                    &mailbox_value(&message),
                );
            }
        }
        actor.mailbox_bytes = actor.mailbox_bytes.saturating_add(message.size());
        actor.mailbox.push_back(message);
        // Only what arrives is looked at while an actor waits (contract 05
        // §3.3).
        if let Phase::Waiting {
            reference,
            timer,
            since,
        } = actor.phase
        {
            if takes(reference, key) {
                // The message came first: the timeout is cancelled.
                if let Some(time) = timer {
                    self.timers.remove(&(time, serial));
                }
                self.idle.remove(&(since, serial));
                actor.phase = Phase::Looking {
                    reference,
                    until: Until::Never,
                    next: actor.mailbox.len() - 1,
                };
                self.queues[actor.priority.queue()].push_back((serial, self.now));
            } else {
                actor.unpaid += 1;
            }
        }
        self.recount(serial);
    }

    /// Gives up the effects of a turn that does not commit (contract 05
    /// §2.6).
    fn abort(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Spawn { .. } = effect {
                self.free += 1;
            }
        }
    }

    /// The room in the mailbox of `serial` that is taken by what a commit
    /// under way still puts there: how many messages, and their sizes
    /// together. It was checked for them before the commit began
    /// (contract 05 §2.4, §4.10): the messages the turn sends to that
    /// actor, and for the turn's own actor the `'DOWN'` of each monitor
    /// on nobody, also the one that is next in the queue of signals.
    fn reserved(&self, serial: NonZeroU64) -> (usize, usize) {
        let Some(commit) = &self.commit else {
            return (0, 0);
        };
        let down = |reference: Id, target: Id| {
            let identities = [Term::Reference(reference), Term::Pid(target)];
            size(&notice("DOWN", &identities)).saturating_add(Reason::atom("noproc").0.len())
        };
        let mut room = match self.signals.front() {
            Some(Signal::Down {
                to, reference, pid, ..
            }) if *to == serial => (1, down(*reference, *pid)),
            _ => (0usize, 0usize),
        };
        let mut born = BTreeSet::new();
        for effect in commit.effects.as_slice() {
            let more = match effect {
                Effect::Spawn { serial: child, .. } => {
                    born.insert(*child);
                    continue;
                }
                Effect::Send { to, bytes, .. } if to.shard == self.id && to.serial == serial => {
                    size(bytes)
                }
                Effect::Monitor { reference, target }
                    if commit.serial == serial
                        && target.shard == self.id
                        && !born.contains(&target.serial)
                        && !self.alive(target.serial) =>
                {
                    down(*reference, *target)
                }
                _ => continue,
            };
            room = (room.0 + 1, room.1.saturating_add(more));
        }
        room
    }

    /// Sends `message` to the actor `to` of this shard from outside any
    /// actor, as a host or a test does. It arrives at once.
    pub fn send(&mut self, to: Id, message: &Term) -> Result<(), SendError> {
        if self.storage.stopped.get().is_some() {
            return Err(SendError::Stopped);
        }
        let bytes = encode_document(message, Context::Storage, self.config.max_message_bytes)
            .map_err(|_| SendError::SystemLimit)?;
        if to.shard == self.id {
            self.present(to.serial);
            if self.storage.stopped.get().is_some() {
                return Err(SendError::Stopped);
            }
        }
        if to.shard != self.id {
            return Err(SendError::NoActor);
        }
        self.accept(to.serial, message, bytes)
            .map_err(|refused| match refused {
                Refused::NoActor => SendError::NoActor,
                Refused::MailboxFull => SendError::MailboxFull,
                Refused::Budget | Refused::Atoms => SendError::SystemLimit,
                Refused::Stopped => SendError::Stopped,
            })
    }

    /// Puts `message`, whose document is `bytes`, in the mailbox of the
    /// actor `to`, which was loaded if it is there: if there is room for
    /// it in the mailbox (contract 05 §3.5), in the shard's budget and in
    /// the atom table.
    fn accept(&mut self, to: NonZeroU64, message: &Term, bytes: Vec<u8>) -> Result<(), Refused> {
        let Some(actor) = self.actors.get(&to) else {
            return Err(Refused::NoActor);
        };
        let (reserved, reserved_bytes) = self.reserved(to);
        // Asking whether an actor is there may have read the store.
        if self.storage.stopped.get().is_some() {
            return Err(Refused::Stopped);
        }
        if actor.messages().saturating_add(reserved) >= self.config.max_mailbox_messages
            || actor
                .mailbox_bytes
                .saturating_add(reserved_bytes)
                .saturating_add(size(&bytes))
                > self.config.max_mailbox_bytes
        {
            return Err(Refused::MailboxFull);
        }
        // There must be room for it in the shard's budget (specification
        // §7.6).
        if self
            .memory
            .0
            .saturating_add(u64::try_from(size(&bytes)).unwrap_or(u64::MAX))
            > self.budget()
        {
            return Err(Refused::Budget);
        }
        // The receiver reads the message with the shard's atoms: they must
        // all be in the table. Only a message that is delivered adds any,
        // so there must be room for all of them before the first is added.
        if new_atoms(message, &self.atoms) > self.atoms.free_slots() {
            return Err(Refused::Atoms);
        }
        Arena::new(self.id, usize::MAX)
            .import(message, &mut self.atoms)
            .map_err(|_| Refused::Atoms)?;
        self.arrive(to, bytes, None, key(message));
        // A message whose row was not written was not taken.
        match self.storage.stopped.get() {
            Some(_) => Err(Refused::Stopped),
            None => Ok(()),
        }
    }

    /// Whether one record more for the shard `peer`, whose term counts
    /// `bytes`, takes the channel to that shard past a limit (contract
    /// 08 §8), with what `posted` says a turn has sent there before it,
    /// which it is added to.
    fn overfills(
        &self,
        posted: &mut BTreeMap<u32, (usize, usize)>,
        peer: u32,
        bytes: usize,
    ) -> bool {
        let (records, held) = self
            .channels
            .get(&peer)
            .map_or((0, 0), |channel| (channel.records.len(), channel.bytes.1));
        let (more, larger) = posted.entry(peer).or_default();
        *more += 1;
        *larger = larger.saturating_add(bytes);
        records.saturating_add(*more) > self.config.max_outbox_messages
            || held.saturating_add(*larger) > self.config.max_outbox_bytes
    }

    /// Counts `loose` and `all` bytes more, or less, of what the
    /// channels hold ([`Shard::memory`]).
    fn weigh(&mut self, loose: usize, all: usize, more: bool) {
        let bytes = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
        if more {
            self.memory.0 = self.memory.0.wrapping_add(bytes(loose));
            self.memory.1 = self.memory.1.wrapping_add(bytes(all));
            self.channelled = self.channelled.wrapping_add(bytes(all));
        } else {
            self.uncount((bytes(loose), bytes(all)));
            self.channelled = self.channelled.wrapping_sub(bytes(all));
        }
    }

    /// Makes a record for the shard `peer` with the body `body`, at the
    /// next position (contract 08 §2.1). One that is `stored` has its
    /// row, and so have the records of its channel that were in memory
    /// only until now (§2.3). Without a store nothing is written.
    fn post(&mut self, peer: u32, body: Vec<u8>, stored: bool) {
        // A record that no batch can hold is not made: it would stand
        // at the head of its channel for ever. A message within what a
        // row holds (contract 06 §2.1) is never one (contract 08 §5.3).
        let most = channel::record_bytes((u64::MAX, u64::MAX), &body);
        if channel::MAX_HEAD_BYTES.saturating_add(most) > channel::MAX_BATCH_BYTES {
            return;
        }
        self.storage.made.0 += 1;
        let position = (self.storage.incarnation.max(1), self.storage.made.0);
        let bytes = channel::term_bytes(&body);
        let channel = self.channels.entry(peer).or_default();
        channel.records.push_back((position, body));
        channel.bytes.1 = channel.bytes.1.saturating_add(bytes);
        if stored {
            if self.storage.store.is_some() {
                self.storage.format.0 = self.storage.format.0.max(rows::FORMAT_CHANNELS);
                for (position, body) in channel.records.iter().skip(channel.stored) {
                    self.storage
                        .put(rows::OUTBOX, &rows::outbox(peer, *position), body);
                }
            }
            channel.stored = channel.records.len();
            // What was in memory only is so no longer.
            let loose = core::mem::take(&mut channel.bytes.0);
            self.weigh(loose, 0, false);
            self.weigh(0, bytes, true);
        } else {
            channel.bytes.0 = channel.bytes.0.saturating_add(bytes);
            self.weigh(bytes, bytes, true);
        }
    }

    /// Whether the record at `position` may leave the shard: the
    /// transaction it was made in is committed (contract 06 §6.1).
    fn is_released(&self, position: Position) -> bool {
        position.0 < self.storage.incarnation.max(1) || position.1 <= self.storage.made.1
    }

    /// The shards this shard holds a record for that may leave it
    /// (contract 08 §10.1), in ascending order: those [`Shard::batch`]
    /// gives a batch for. None while the shard recovers.
    #[must_use]
    pub fn channels(&self) -> Vec<u32> {
        if self.recovering || self.storage.stopped.get().is_some() {
            return Vec::new();
        }
        self.channels
            .iter()
            .filter(|(_, channel)| {
                channel
                    .records
                    .front()
                    .is_some_and(|(position, _)| self.is_released(*position))
            })
            .map(|(peer, _)| *peer)
            .collect()
    }

    /// The batch of the channel to the shard `peer` (contract 08 §5): the
    /// records the shard holds for it, from the oldest on and none left
    /// out, as many as a batch takes, of committed transactions only.
    /// `None` if there is none to give. It changes nothing: the same
    /// records are given again until [`Shard::acked`] has covered them.
    ///
    /// A record always fits a batch while `max_message_bytes` is at most
    /// 1 MiB, as it is with a store.
    #[must_use]
    pub fn batch(&self, peer: u32) -> Option<Vec<u8>> {
        if self.recovering || self.storage.stopped.get().is_some() {
            return None;
        }
        let channel = self.channels.get(&peer)?;
        let (mut count, mut bytes) = (0, channel::MAX_HEAD_BYTES);
        for (position, body) in &channel.records {
            if !self.is_released(*position) {
                break;
            }
            bytes = bytes.saturating_add(channel::record_bytes(*position, body));
            if count > 0 && bytes > channel::MAX_BATCH_BYTES {
                break;
            }
            count += 1;
        }
        if count == 0 {
            return None;
        }
        let mut batch = channel::head(self.id, peer, count);
        batch[0] = channel::version(self.config.level);
        for (position, body) in channel.records.iter().take(count) {
            channel::push(&mut batch, *position, body);
        }
        Some(batch)
    }

    /// Takes the answer of the shard `peer` to a batch (contract 08 §2.2,
    /// step 5): that shard has applied the channel up to `mark`, and
    /// every record at or below it is dropped, its row with it. An input
    /// like any other: it is part of the open transaction.
    pub fn acked(&mut self, peer: u32, mark: Position) -> Result<(), AckError> {
        if self.storage.stopped.get().is_some() {
            return Err(AckError::Stopped);
        }
        // Nothing is answered that has not left the shard.
        let made = self.storage.made.1;
        let own = self.storage.incarnation.max(1);
        if peer == self.id || mark.0 > own || (mark.0 == own && mark.1 > made) {
            return Err(AckError::BadInput);
        }
        // Until a recovery is finished the rows of a channel are not
        // held again: they are there, if any is.
        let mut stored = self.recovering;
        if let Some(channel) = self.channels.get_mut(&peer) {
            let covered = channel
                .records
                .partition_point(|(position, _)| *position <= mark);
            let removed = covered.min(channel.stored);
            // What the records that go counted: all of them, and those
            // of them that were in memory only.
            let (mut all, mut loose) = (0usize, 0usize);
            for (index, (_, body)) in channel.records.drain(..covered).enumerate() {
                let bytes = channel::term_bytes(&body);
                all = all.saturating_add(bytes);
                if index >= removed {
                    loose = loose.saturating_add(bytes);
                }
            }
            channel.bytes = (
                channel.bytes.0.saturating_sub(loose),
                channel.bytes.1.saturating_sub(all),
            );
            channel.stored -= removed;
            stored |= removed > 0;
            if channel.records.is_empty() {
                self.channels.remove(&peer);
            }
            self.weigh(loose, all, false);
        }
        if stored && self.storage.store.is_some() {
            let from = rows::peer(peer);
            // The row of the mark is among them.
            let mut to = rows::outbox(peer, mark);
            to.push(0);
            self.storage
                .write(|store| store.delete_range(rows::OUTBOX, &from, Some(&to)));
        }
        match self.storage.stopped.get() {
            Some(_) => Err(AckError::Stopped),
            None => Ok(()),
        }
    }

    /// Takes a batch of another shard (contract 08 §6.1), which the
    /// [`Shard::run`]s that follow apply, record by record, before any
    /// actor runs. When it is applied the shard records the answer
    /// ([`Record::Applied`]). A batch that is refused changes nothing.
    pub fn deliver(&mut self, batch: &[u8]) -> Result<(), DeliverError> {
        if self.storage.stopped.get().is_some() {
            return Err(DeliverError::Stopped);
        }
        let read = channel::read(batch).map_err(|error| match error {
            BatchError::Version => DeliverError::BadVersion,
            BatchError::Malformed => DeliverError::BadBatch,
        })?;
        if read.to != self.id {
            return Err(DeliverError::BadBatch);
        }
        if self.recovering || self.incoming.is_some() {
            return Err(DeliverError::Busy);
        }
        // The mark of that shard, if it was not read in this life.
        if self.storage.store.is_some() && !self.storage.marks.contains_key(&read.from) {
            let row = self
                .storage
                .read(|store| store.get(rows::INBOX, &rows::peer(read.from)))
                .map_err(|_| DeliverError::Stopped)?;
            match row.as_deref().map(rows::numbers::<2>) {
                Some(Some([incarnation, number])) => {
                    self.storage.marks.insert(read.from, (incarnation, number));
                }
                // A mark that cannot be read is not guessed: what was
                // applied would be applied again.
                Some(None) => {
                    self.storage.fail(StoreError::Failed);
                    return Err(DeliverError::Stopped);
                }
                None => {}
            }
        }
        self.incoming = Some(Incoming {
            from: read.from,
            bytes: batch.to_vec(),
            records: read.records.into(),
        });
        Ok(())
    }

    /// What the shard says of its load (contract 10 §3.1): how many
    /// actors are runnable, the time since which the one that has been
    /// so longest has had no slice, and the requests of host calls that
    /// are unanswered. It follows from what the shard was given and the
    /// times it was told, and not from what it has in memory.
    #[must_use]
    pub fn busy(&self) -> Busy {
        // One that a signal ended in its queue is there until its turn
        // comes: it is counted, and waits for no slice.
        let waits = |(serial, _): &&(NonZeroU64, u64)| {
            self.actors.contains_key(serial) || self.roused.0.contains(serial)
        };
        Busy {
            runnable: self.queues.iter().map(VecDeque::len).sum(),
            since: self
                .queues
                .iter()
                .filter_map(|queue| queue.iter().find(waits))
                .map(|(_, since)| *since)
                .min(),
            requests: self.requests.len(),
        }
    }

    /// What the shard says of its actor `serial` (contract 10 §4.2), or
    /// `None` if no such actor is alive. One that is in the store only
    /// is loaded for it, as for a message (contract 06 §8), so nothing of
    /// the answer depends on what is in memory; one that cannot be read
    /// is none from here on, and its exit is told by the
    /// [`Shard::run`]s that follow. Otherwise it changes nothing.
    pub fn inspect(&mut self, serial: NonZeroU64) -> Option<Seen> {
        self.seen(serial, None)
    }

    /// The same, for the actor `asker` in its slice, which is the one
    /// that is `running`.
    fn seen(&mut self, serial: NonZeroU64, asker: Option<NonZeroU64>) -> Option<Seen> {
        if !self.present(serial) || !self.alive(serial) {
            return None;
        }
        let actor = self.actors.get(&serial)?;
        let count = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
        let status = match actor.phase {
            // Its last turn is committing: it is gone already.
            Phase::Ending => return None,
            _ if asker == Some(serial) => Standing::Running,
            Phase::Waiting { .. } | Phase::Parked { .. } => Standing::Waiting,
            Phase::Running if actor.process.wants().is_some() => Standing::Waiting,
            Phase::Running | Phase::Looking { .. } => Standing::Runnable,
        };
        Some(Seen {
            status,
            priority: actor.priority,
            durable: actor.durable,
            release: actor.process.bound(),
            // The message its turn took is its own until that commits.
            mailbox: count(actor.mailbox.len() + usize::from(actor.taken.is_some())),
            mailbox_bytes: count(actor.mailbox_bytes),
            words: count(actor.process.held_words()),
            links: count(actor.links.len()),
            monitors: count(actor.monitors.len()),
            name: self.named.get(&serial).copied(),
            requests: count(self.asked.get(&serial).map_or(0, BTreeSet::len)),
            trap_exit: actor.trap_exit,
        })
    }

    /// What the shard says of itself (contract 10 §4.3). Nothing of it
    /// depends on what is in memory.
    #[must_use]
    pub fn whole(&self) -> Whole {
        let count = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
        Whole {
            shard: self.id,
            actors: count(self.count),
            max_actors: count(self.config.max_actors),
            admitted: self.memory.0,
            shard_bytes: self.budget(),
            runnable: count(self.queues.iter().map(VecDeque::len).sum()),
            requests: count(self.requests.len()),
            release: self.release.current(),
        }
    }

    /// How many messages of other shards were dropped since the shard
    /// was made: at a full mailbox or budget, and because they did not
    /// decode (contract 08 §6.3).
    #[must_use]
    pub fn dropped(&self) -> (u64, u64) {
        self.dropped
    }

    /// The next record of the batch that is being applied (contract 08
    /// §6.2), and what it costs the shard slice. One at or below the mark
    /// is passed over; another is applied and the mark moves to it. When
    /// none is left the batch is answered.
    fn absorb(&mut self) -> u64 {
        let Some(mut incoming) = self.incoming.take() else {
            return 0;
        };
        let from = incoming.from;
        let mark = self.storage.marks.get(&from).copied().unwrap_or((0, 0));
        let Some((position, range)) = incoming.records.pop_front() else {
            self.records.push(Record::Applied { peer: from, mark });
            return 0;
        };
        let body = incoming.bytes.get(range).unwrap_or_default();
        let cost = if position <= mark {
            PASSED_REDUCTIONS
        } else {
            self.storage.marks.insert(from, position);
            if self.storage.store.is_some() {
                self.storage.unwritten.insert(from);
                self.storage.format.0 = self.storage.format.0.max(rows::FORMAT_CHANNELS);
            }
            if let Some(body) = Body::read(body) {
                self.applied(from, body);
            }
            RECORD_REDUCTIONS.saturating_add(
                u64::try_from(body.len() / RECORD_BYTES_PER_REDUCTION).unwrap_or(u64::MAX),
            )
        };
        self.incoming = Some(incoming);
        cost
    }

    /// Does what a record of the shard `from` does at its receiver
    /// (contract 08 §4.2). What it makes in answer is a record for that
    /// shard, stored, in the same transaction; a signal it leads to is
    /// handled before the next record (§6.2).
    fn applied(&mut self, from: u32, body: Body) {
        // The Pid of an actor of the sender, and the actor of this
        // shard that is alive, loaded for the record.
        let far = |serial: u64| {
            NonZeroU64::new(serial).map(|serial| Id {
                shard: from,
                serial,
            })
        };
        let near = |shard: &mut Self, serial: u64| {
            let serial = NonZeroU64::new(serial)?;
            (shard.present(serial)
                && shard
                    .actors
                    .get(&serial)
                    .is_some_and(|actor| !matches!(actor.phase, Phase::Ending)))
            .then_some(serial)
        };
        let noproc = || [&[VERSION][..], &atom_bytes("noproc")].concat();
        match body {
            Body::Message { to, document } => {
                if let Some(to) = NonZeroU64::new(to) {
                    self.take_in(from, to, document);
                }
            }
            Body::Signal { from, to, reason } => {
                // Nobody's reason is not decoded: its atoms would stay.
                if let (Some(from), Some(to)) = (far(from), near(self, to)) {
                    let reason = self.reason_of(reason);
                    self.signals.push_back(Signal::Exit {
                        to,
                        from,
                        reason,
                        sent: true,
                    });
                }
            }
            Body::Exit { from, to, reason } => {
                // Only to an actor that has the link.
                if let Some(from) = far(from)
                    && let Some(to) = near(self, to)
                    && let Some(actor) = self.actors.get_mut(&to)
                    && actor.links.remove(&from)
                {
                    self.relate(to, from, &rows::link(to.get(), from), None);
                    let reason = self.reason_of(reason);
                    self.signals.push_back(Signal::Exit {
                        to,
                        from,
                        reason,
                        sent: false,
                    });
                }
            }
            Body::Down {
                reference,
                from,
                to,
                reason,
            } => {
                // Only for a monitor it still holds, on that actor.
                if let Some(from) = far(from)
                    && let Some(serial) = NonZeroU64::new(reference)
                    && let Some(to) = near(self, to)
                    && let Some(actor) = self.actors.get_mut(&to)
                    && actor.monitors.get(&reference) == Some(&from)
                {
                    actor.monitors.remove(&reference);
                    self.relate(to, from, &rows::monitor(to.get(), reference), None);
                    let reason = self.reason_of(reason);
                    self.signals.push_back(Signal::Down {
                        to,
                        reference: Id {
                            shard: self.id,
                            serial,
                        },
                        pid: from,
                        reason,
                    });
                }
            }
            Body::Link { from: sender, to } => {
                let Some(peer) = far(sender) else {
                    return;
                };
                match near(self, to) {
                    // A link that crossed an unlink of this actor is
                    // passed over: the other side goes with the unlink.
                    Some(to) => {
                        if let Some(actor) = self.actors.get_mut(&to)
                            && !actor.unlinks.contains_key(&peer)
                            && actor.links.insert(peer)
                        {
                            self.relate(to, peer, &rows::link(to.get(), peer), Some(&[]));
                        }
                    }
                    None => {
                        let body = Body::Exit {
                            from: to,
                            to: sender,
                            reason: &noproc(),
                        };
                        self.post(from, body.encode(), true);
                    }
                }
            }
            Body::Unlink { from: sender, to } => {
                if let Some(peer) = far(sender)
                    && let Some(to) = near(self, to)
                    && let Some(actor) = self.actors.get_mut(&to)
                    && actor.links.remove(&peer)
                {
                    self.relate(to, peer, &rows::link(to.get(), peer), None);
                }
                let body = Body::Unlinked {
                    from: to,
                    to: sender,
                };
                self.post(from, body.encode(), true);
            }
            Body::Unlinked { from, to } => {
                if let Some(peer) = far(from)
                    && let Some(to) = near(self, to)
                {
                    self.unanswered(to, peer, false);
                }
            }
            Body::Monitor {
                reference,
                from: sender,
                to,
            } => {
                let (Some(holder), Some(reference)) = (far(sender), far(reference)) else {
                    return;
                };
                match near(self, to) {
                    Some(to) => {
                        // A reference that holds a monitor already keeps
                        // its holder.
                        if let Some(actor) = self.actors.get_mut(&to)
                            && let Entry::Vacant(place) = actor.far.entry(reference)
                        {
                            place.insert(holder.serial);
                            let key = rows::watcher(to.get(), reference);
                            self.relate(to, holder, &key, Some(&rows::id(holder)));
                        }
                    }
                    None => {
                        let body = Body::Down {
                            reference: reference.serial.get(),
                            from: to,
                            to: sender,
                            reason: &noproc(),
                        };
                        self.post(from, body.encode(), true);
                    }
                }
            }
            Body::Demonitor {
                reference,
                from,
                to,
            } => {
                if let (Some(holder), Some(reference)) = (far(from), far(reference))
                    && let Some(to) = near(self, to)
                    && let Some(actor) = self.actors.get_mut(&to)
                    && actor.far.get(&reference) == Some(&holder.serial)
                {
                    actor.far.remove(&reference);
                    let key = rows::watcher(to.get(), reference);
                    self.relate(to, holder, &key, None);
                }
            }
        }
    }

    /// The reason a record of another shard brought, from its document
    /// (contract 08 §6.3): one that does not decode, or whose atoms the
    /// table has no room for, is `invalid_reason`. Its atoms are the
    /// shard's from here on.
    fn reason_of(&mut self, document: &[u8]) -> Reason {
        let options = DecodeOptions::new(Context::Channel, self.config.max_message_bytes);
        let read = decode_document(document, &options).ok().filter(|term| {
            new_atoms(term, &self.atoms) <= self.atoms.free_slots()
                && Arena::new(self.id, usize::MAX)
                    .import(term, &mut self.atoms)
                    .is_ok()
        });
        match (read, document.split_first()) {
            (Some(_), Some((_, term))) => Reason::encoded(term.to_vec()),
            _ => Reason::atom("invalid_reason"),
        }
    }

    /// A message of another shard for the actor `to` arrives (contract
    /// 08 §4.2, §6.3): one that does not decode is dropped and counted,
    /// as is one the mailbox or the budget has no room for; one for an
    /// actor that is not there is dropped.
    fn take_in(&mut self, from: u32, to: NonZeroU64, document: &[u8]) {
        let options = DecodeOptions::new(Context::Channel, self.config.max_message_bytes);
        let Ok(message) = decode_document(document, &options) else {
            self.dropped.1 += 1;
            self.arrived(from, to, document.len(), false);
            return;
        };
        self.present(to);
        let accepted = self.accept(to, &message, document.to_vec());
        match accepted {
            Ok(()) | Err(Refused::NoActor | Refused::Stopped) => {}
            Err(Refused::MailboxFull | Refused::Budget) => self.dropped.0 += 1,
            Err(Refused::Atoms) => self.dropped.1 += 1,
        }
        if !matches!(accepted, Err(Refused::Stopped)) {
            self.arrived(from, to, document.len(), accepted.is_ok());
        }
    }

    /// The record of a trace for a message of the shard `from` that a
    /// batch brought (contract 10 §5.2).
    fn arrived(&mut self, from: u32, to: NonZeroU64, bytes: usize, delivered: bool) {
        self.note(
            trace::MESSAGES,
            to,
            Traced::Arrived {
                shard: from,
                to,
                bytes,
                delivered,
            },
        );
    }

    /// The records that an earlier life stored for other shards are held
    /// again, in front of what this life has made (contract 08 §7.4). A
    /// row that is no record of an earlier life is nobody's, and goes.
    fn hold_again(&mut self) {
        let mut found: BTreeMap<u32, VecDeque<(Position, Vec<u8>)>> = BTreeMap::new();
        let mut from = Vec::new();
        while let Ok(Some((key, value))) = self.storage.next(rows::OUTBOX, &from) {
            from.clone_from(&key);
            from.push(0);
            match rows::read_outbox(&key) {
                Some((peer, position))
                    if peer != self.id
                        && position.0 != 0
                        && position.1 != 0
                        && position.0 <= self.storage.incarnation
                        && channel::is_body(&value) =>
                {
                    // What this life made is held already.
                    if position.0 < self.storage.incarnation {
                        found.entry(peer).or_default().push_back((position, value));
                    }
                }
                _ => self.storage.delete(rows::OUTBOX, &key),
            }
        }
        for (peer, mut records) in found {
            let bytes = records
                .iter()
                .map(|(_, body)| channel::term_bytes(body))
                .fold(0usize, usize::saturating_add);
            let channel = self.channels.entry(peer).or_default();
            channel.stored += records.len();
            channel.bytes.1 = channel.bytes.1.saturating_add(bytes);
            records.append(&mut channel.records);
            channel.records = records;
            self.weigh(0, bytes, true);
        }
    }

    /// Tells the shard the time, in milliseconds since a moment of the
    /// host's choosing. The timeouts that have expired by then fire, in the
    /// order of their times and, for one time, of their actors' Pids: each
    /// actor becomes runnable at the target of its receive (contract 05
    /// §3.3). Returns how many fired.
    ///
    /// The shard's time does not go back: an earlier time than the last
    /// changes nothing. By that time a timeout is never early, and it is
    /// as late as the call that tells the shard its time has come.
    ///
    /// A timeout is measured from the time the shard knows when the turn
    /// before it commits. So tell the shard the time before every
    /// [`Shard::run`] and every event given to it: one that runs on an old
    /// time sets its timeouts early by as much.
    ///
    /// Only an actor that waits has a timeout to fire. One that still
    /// looks through its mailbox takes a message that is there when it
    /// gets to it, also when its time has passed, and times out when it
    /// finds none.
    ///
    /// While the shard is not settled ([`Shard::is_settled`]) no timeout
    /// fires: those that have expired do when [`Shard::run`] has settled
    /// it, unless what was under way gave their actors a message first.
    pub fn advance(&mut self, now: u64) -> usize {
        if self.storage.stopped.get().is_some() {
            return 0;
        }
        self.now = self.now.max(now);
        // Nor while a recovery is under way (contract 06 §7.3).
        if self.is_settled() && !self.recovering {
            let fired = self.fire();
            self.relieve();
            fired
        } else {
            0
        }
    }

    /// Loads the actors that are not in memory and whose `due` time has
    /// come since the rows were last looked at (contract 06 §8.3): each
    /// waits then, with its timer among the others. A row that is no
    /// actor's goes.
    fn summon(&mut self) {
        if self.storage.store.is_none() || self.fired >= self.now {
            return;
        }
        let mut from = rows::due(self.fired + 1, 0);
        while let Ok(Some((key, value))) = self.storage.next(rows::DUE, &from) {
            let due = Self::read_due(&key, &value);
            if due.is_some_and(|(time, _)| time > self.now) {
                break;
            }
            from.clone_from(&key);
            from.push(0);
            // One in memory has its timer there if it waits, and one
            // that a recovery roused does not wait. The row is that of
            // an actor that is stored as due then.
            let known = due.is_some_and(|(time, serial)| {
                (self.roused.0.contains(&serial) || self.present(serial))
                    && self
                        .actors
                        .get(&serial)
                        .is_none_or(|actor| actor.stored.due == Some(time))
            });
            if self.storage.stopped.get().is_some() {
                return;
            }
            if !known {
                self.storage.delete(rows::DUE, &key);
            }
        }
        if self.storage.stopped.get().is_none() {
            self.fired = self.now;
        }
    }

    /// Fires the timeouts that have expired. Returns how many.
    fn fire(&mut self) -> usize {
        self.summon();
        let mut fired = 0;
        while self.storage.stopped.get().is_none()
            && let Some(&(time, serial)) = self.timers.first()
            && time <= self.now
        {
            self.timers.remove(&(time, serial));
            // Only an actor that waits until then is woken.
            if let Some(actor) = self.actors.get_mut(&serial)
                && let Phase::Waiting {
                    since,
                    timer: Some(timer),
                    ..
                } = actor.phase
                && timer == time
            {
                self.idle.remove(&(since, serial));
                actor.process.time_out();
                actor.clean = false;
                actor.phase = Phase::Running;
                self.queues[actor.priority.queue()].push_back((serial, self.now));
                self.recount(serial);
                fired += 1;
            }
        }
        // And the requests whose time has come (contract 09 §5.4):
        // each is answered `timeout`, and the host is told.
        while self.storage.stopped.get().is_none()
            && let Some(&(time, reference)) = self.deadlines.first()
            && time <= self.now
        {
            if let Some(held) = self.requests.get(&reference)
                && held.given
            {
                self.records.push(Record::Unwanted {
                    reference: held.request.reference,
                });
            }
            fired += 1;
            if !self.answer(reference, failure(word("timeout"))) {
                self.deadlines.remove(&(time, reference));
            }
        }
        fired
    }

    /// The time the shard was last told.
    #[must_use]
    pub fn now(&self) -> u64 {
        self.now
    }

    /// When the first timeout expires, if an actor waits with one, in
    /// memory or not.
    #[must_use]
    pub fn next_timer(&self) -> Option<u64> {
        let asked = self.deadlines.first().map(|&(time, _)| time);
        self.next_timeout().into_iter().chain(asked).min()
    }

    /// When the first timeout of an actor expires.
    fn next_timeout(&self) -> Option<u64> {
        let first = self.timers.first().map(|&(time, _)| time);
        if self.storage.store.is_none() || self.fired == u64::MAX {
            return first;
        }
        // The `due` rows of the actors that are not in memory, as far
        // as one of them could be earlier.
        let mut from = rows::due(self.fired + 1, 0);
        while let Ok(Some((key, value))) = self.storage.next(rows::DUE, &from) {
            match Self::read_due(&key, &value) {
                Some((time, _)) if first.is_some_and(|first| first <= time) => break,
                Some((time, serial))
                    if !self.actors.contains_key(&serial) && !self.roused.0.contains(&serial) =>
                {
                    return Some(time);
                }
                _ => {}
            }
            from = key;
            from.push(0);
        }
        first
    }

    /// Gives the live actor `pid` of this shard the name `name`, from
    /// outside any actor. `false`, and nothing changes, if the name is
    /// taken or is `undefined`, the actor has a name, or there is no such
    /// actor (contract 05 §6). Also `false` while a commit is under way
    /// ([`Shard::is_settled`]): the names its turn gave were checked
    /// against the registry as it was, and still have to be given.
    pub fn register(&mut self, name: &str, pid: Id) -> bool {
        // Only a name that is given is added to the atom table.
        let free = self.commit.is_none()
            && self.storage.stopped.get().is_none()
            && pid.shard == self.id
            && self.present(pid.serial)
            && !self.named.contains_key(&pid.serial);
        let taken = self
            .atoms
            .lookup(name)
            .is_some_and(|name| name == known::UNDEFINED || self.known().holder(name).is_some());
        if !free || taken {
            return false;
        }
        let Ok(name) = self.atoms.intern(name) else {
            return false;
        };
        self.names.insert(name, pid.serial);
        self.named.insert(pid.serial, name);
        self.name(name, pid.serial, true);
        self.storage.stopped.get().is_none()
    }

    /// The actor that has the name `name`, as of the last commit. That
    /// of an actor that is not in memory is read from the registry's
    /// rows, and a read that fails stops the shard (contract 06 §9.1).
    #[must_use]
    pub fn whereis(&self, name: &str) -> Option<Id> {
        let holder = self.known().holder(self.atoms.lookup(name)?)?;
        Some(self.pid(holder))
    }

    /// Whether this shard has an actor with the serial `serial`, for a
    /// host that was given one: an actor that is in the store only is
    /// loaded (contract 06 §8).
    pub fn lives(&mut self, serial: NonZeroU64) -> bool {
        self.present(serial);
        self.alive(serial)
    }

    /// The most actors the shard has ([`Config::max_actors`]) and the
    /// most bytes spawning and sending are held against
    /// ([`Config::shard_bytes`]): what the first part of
    /// [`Shard::memory`] and [`Shard::actors`] are a share of.
    #[must_use]
    pub fn caps(&self) -> (usize, u64) {
        (self.config.max_actors, self.budget())
    }

    /// Ends the actor `pid` of this shard from outside any actor: an exit
    /// signal with the reason `kill` (contract 05 §4.3), which cannot be
    /// trapped. The turn the actor is in, if it is in one, is aborted, and
    /// its links and monitors are told `killed`. `false` if there is no
    /// such actor.
    ///
    /// On a settled shard the actor is gone when this returns, and those
    /// that are told of it are told by the [`Shard::run`]s that follow
    /// (contract 05 §4.10). On one that is not settled the signal waits
    /// behind those that are there already.
    ///
    /// This is an input event of the shard.
    pub fn kill(&mut self, pid: Id) -> bool {
        if self.storage.stopped.get().is_some() || pid.shard != self.id || !self.alive(pid.serial) {
            return false;
        }
        let settled = self.is_settled();
        self.signals.push_back(Signal::Exit {
            to: pid.serial,
            from: pid,
            reason: Reason::atom("kill"),
            sent: true,
        });
        if settled {
            self.step();
        }
        self.storage.stopped.get().is_none()
    }

    /// Asks the actor `pid` to collect before its next instruction, as a
    /// host that is short of memory does. A collection changes nothing an
    /// actor can see but the `words` it is told of (contract 10 §4.2),
    /// so a host that replays asks for it again at the same place.
    /// `false` if there is no such actor.
    pub fn request_collection(&mut self, pid: Id) -> bool {
        if pid.shard == self.id {
            self.present(pid.serial);
        }
        match self.actors.get_mut(&pid.serial) {
            Some(actor) if pid.shard == self.id && self.storage.stopped.get().is_none() => {
                actor.process.request_collection();
                true
            }
            _ => false,
        }
    }

    /// Whether what the shard holds agrees with itself, between two calls,
    /// settled or not: names, links, monitors, timers, queues and counts.
    /// `Err` names the first thing that does not. It looks at everything,
    /// so it is for tests, the simulation and fuzzing, and not for a host.
    pub fn check(&self) -> Result<(), &'static str> {
        let holds =
            |condition: bool, what: &'static str| if condition { Ok(()) } else { Err(what) };
        // While the exit of an actor that could not be read is still to
        // be told, others hold what it does not.
        if !self.broken.is_empty() {
            return Ok(());
        }
        let open = self.commit.as_ref().filter(|commit| commit.open);
        holds(
            self.held.is_empty() || open.is_some(),
            "a signal is held and no commit applies effects",
        )?;
        // The channels (contract 08 §2): each holds a record, for another
        // shard, in the order of the positions; what has no row is the
        // end of its channel, and was made in this life.
        let own = self.storage.incarnation.max(1);
        for (&peer, channel) in &self.channels {
            holds(
                peer != self.id && !channel.records.is_empty(),
                "a channel is empty, or leads to its own shard",
            )?;
            holds(
                channel.stored <= channel.records.len(),
                "a channel has more rows than records",
            )?;
            let positions = || channel.records.iter().map(|(position, _)| *position);
            holds(
                positions().zip(positions().skip(1)).all(|(a, b)| a < b),
                "the records of a channel are not in the order of their positions",
            )?;
            holds(
                positions().all(|position| {
                    position.0 != 0
                        && position.1 != 0
                        && position.0 <= own
                        && (position.0 < own || position.1 <= self.storage.made.0)
                }),
                "a record has a position the shard has not made",
            )?;
            holds(
                positions()
                    .skip(channel.stored)
                    .all(|position| position.0 == own),
                "a record of an earlier life has no row",
            )?;
            holds(
                channel
                    .records
                    .iter()
                    .all(|(_, body)| channel::is_body(body)),
                "a channel holds what is no record",
            )?;
            let sizes = |skip: usize| {
                channel
                    .records
                    .iter()
                    .skip(skip)
                    .map(|(_, body)| channel::term_bytes(body))
                    .fold(0usize, usize::saturating_add)
            };
            holds(
                channel.bytes == (sizes(channel.stored), sizes(0)),
                "what a channel holds is counted wrong",
            )?;
        }
        holds(
            self.storage.made.1 <= self.storage.made.0,
            "more records count as committed than were made",
        )?;
        holds(
            !(self.recovering && self.incoming.is_some()),
            "a batch is applied while the shard recovers",
        )?;
        // The actor whose turn commits is in no queue, and the one that
        // has exited is still known to those that have not been told.
        let committing = self.commit.as_ref().map(|commit| commit.serial);
        let ending = self
            .commit
            .as_ref()
            .filter(|commit| matches!(commit.after, After::Exit { .. }))
            .map(|commit| commit.serial);
        let gone = self.telling.as_ref();
        holds(
            self.lacking.iter().all(|hash| self.waited(hash)),
            "a module is asked for that no actor waits for",
        )?;
        // Until a recovery has ended the lost volatile actors, durable
        // actors still have their links and monitors with them.
        let lost = self.recovering;
        // An actor that is not in memory is in the store (contract 06
        // §8): what it has of links and monitors is in its rows.
        holds(
            self.live.len() == self.actors.len()
                && self.actors.keys().all(|serial| self.live.contains(serial)),
            "the set of serials is not the actors in memory",
        )?;
        holds(
            self.queues.iter().all(|queue| {
                queue
                    .iter()
                    .zip(queue.iter().skip(1))
                    .all(|((_, one), (_, next))| one <= next)
                    && queue.back().is_none_or(|(_, since)| *since <= self.now)
            }),
            "an actor joined a queue before the one ahead of it, or at a time the shard was not told",
        )?;
        holds(
            self.roused.0.iter().all(|serial| {
                !self.actors.contains_key(serial)
                    && self
                        .queues
                        .iter()
                        .flatten()
                        .any(|(queued, _)| queued == serial)
            }),
            "an actor a recovery roused is in memory, or in no queue",
        )?;
        let stored = |serial: &NonZeroU64, key: Vec<u8>, value: Vec<u8>| {
            // Read past the shard's own reading, which a failure stops.
            !self.actors.contains_key(serial)
                && self.storage.store.as_ref().is_some_and(|store| {
                    store
                        .get(rows::RELATION, &key)
                        .is_ok_and(|row| row == Some(value))
                })
        };
        holds(
            self.names.len() == self.named.len()
                && self.names.iter().all(|(name, serial)| {
                    self.named.get(serial) == Some(name) && self.live.contains(serial)
                }),
            "the two maps of names differ, or a name has no actor",
        )?;
        let born = |effects: &[Effect]| {
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::Spawn { .. }))
                .count()
        };
        let mut unborn = self
            .commit
            .as_ref()
            .map_or(0, |commit| born(commit.effects.as_slice()));
        let mut timers = 0usize;
        for (serial, actor) in &self.actors {
            let pid = self.pid(*serial);
            unborn += born(&actor.effects);
            let local = |id: &Id| (id.shard == self.id).then(|| self.actors.get(&id.serial));
            holds(
                actor.links.iter().all(|peer| match local(peer) {
                    Some(Some(peer)) => peer.links.contains(&pid),
                    Some(None) => {
                        lost || gone
                            .is_some_and(|gone| gone.pid == *peer && gone.links.contains(&pid))
                            || stored(&peer.serial, rows::link(peer.serial.get(), pid), Vec::new())
                    }
                    None => true,
                }) && !actor.links.contains(&pid),
                "a link has one side",
            )?;
            holds(
                actor
                    .monitors
                    .iter()
                    .all(|(reference, target)| match local(target) {
                        Some(Some(target)) => target.watchers.get(reference) == Some(serial),
                        Some(None) => {
                            lost || gone.is_some_and(|gone| {
                                gone.pid == *target && gone.watchers.get(reference) == Some(serial)
                            }) || NonZeroU64::new(*reference).is_some_and(|reference| {
                                let key = rows::watcher(target.serial.get(), self.pid(reference));
                                stored(&target.serial, key, rows::id(pid))
                            })
                        }
                        None => true,
                    })
                    && actor.watchers.iter().all(|(reference, watcher)| {
                        match self.actors.get(watcher) {
                            Some(watcher) => watcher.monitors.get(reference) == Some(&pid),
                            None => {
                                lost || gone.is_some_and(|gone| {
                                    gone.pid.serial == *watcher
                                        && gone.monitors.get(reference) == Some(&pid)
                                }) || stored(
                                    watcher,
                                    rows::monitor(watcher.get(), *reference),
                                    rows::id(pid),
                                )
                            }
                        }
                    }),
                "a monitor has one side",
            )?;
            holds(
                actor.monitors.len() <= self.config.max_monitors,
                "an actor holds too many monitors",
            )?;
            holds(
                actor.far.keys().all(|reference| reference.shard != self.id)
                    && actor
                        .unlinks
                        .iter()
                        .all(|(peer, count)| peer.shard != self.id && *count > 0),
                "a monitor or an unlink of another shard names this one",
            )?;
            let bytes = actor
                .mailbox
                .iter()
                .map(Message::size)
                .fold(actor.taken.unwrap_or(0), usize::saturating_add);
            holds(
                actor.mailbox_bytes == bytes,
                "the size of a mailbox is not that of its messages",
            )?;
            let queued = |queue: &VecDeque<(NonZeroU64, u64)>| {
                queue.iter().filter(|(queued, _)| queued == serial).count()
            };
            holds(
                actor.process.wants().is_none_or(|hash| {
                    matches!(actor.phase, Phase::Running)
                        && committing != Some(*serial)
                        && self.lacking.contains(hash)
                }),
                "an actor waits for a module that was not asked for, or is not in a turn",
            )?;
            let (runnable, timer) = match actor.phase {
                Phase::Running if committing == Some(*serial) => (0, None),
                // In its turn, and waiting for a module.
                Phase::Running if actor.process.wants().is_some() => (0, None),
                Phase::Running => (1, None),
                Phase::Looking { next, .. } => {
                    holds(
                        next <= actor.mailbox.len(),
                        "a search is beyond the end of its mailbox",
                    )?;
                    (1, None)
                }
                Phase::Waiting {
                    reference, timer, ..
                } => {
                    holds(
                        !actor
                            .mailbox
                            .iter()
                            .any(|message| takes(reference, message.key)),
                        "an actor waits for a message that is in its mailbox",
                    )?;
                    (0, timer)
                }
                Phase::Parked { .. } => {
                    holds(self.recovering, "an actor is parked and nothing recovers")?;
                    (0, None)
                }
                Phase::Ending if ending == Some(*serial) => (0, None),
                Phase::Ending => {
                    return Err("an actor is ending and its last turn does not commit");
                }
            };
            holds(
                queued(&self.queues[actor.priority.queue()]) == runnable
                    && self.queues.iter().map(queued).sum::<usize>() == runnable,
                "an actor is in a queue when it waits, or not once in its own when it runs",
            )?;
            if let Some(time) = timer {
                timers += 1;
                holds(
                    self.timers.contains(&(time, *serial)),
                    "a waiting actor's timeout is not among the timers",
                )?;
            }
        }
        holds(self.timers.len() == timers, "a timer is nobody's timeout")?;
        holds(
            self.idle.iter().all(|(since, serial)| {
                self.actors.get(serial).is_some_and(|actor| {
                    actor.durable
                        && matches!(actor.phase, Phase::Waiting { since: began, .. } if began == *since)
                })
            }),
            "an actor that does not wait counts as one that does",
        )?;
        holds(
            self.free
                .checked_add(self.count)
                .and_then(|sum| sum.checked_add(unborn))
                == self.config.max_actors.checked_add(self.over)
                && (self.free == 0 || self.over == 0),
            "the count of free places is wrong",
        )?;
        let mut memory = (0u64, 0u64);
        for actor in self.actors.values() {
            holds(
                actor.counted == actor.figures(),
                "what an actor holds is counted wrong",
            )?;
            memory.0 = memory.0.wrapping_add(actor.counted.0);
            memory.1 = memory.1.wrapping_add(actor.counted.1);
        }
        if let Some(commit) = &self.commit {
            let unborn = commit
                .effects
                .as_slice()
                .iter()
                .filter_map(|effect| match effect {
                    Effect::Spawn { child, state, .. } => Some(child.born_bytes(state)),
                    _ => None,
                })
                .fold(0u64, u64::wrapping_add);
            holds(
                commit.unborn == unborn,
                "the children of a commit are counted wrong",
            )?;
            memory.0 = memory.0.wrapping_add(unborn);
            memory.1 = memory.1.wrapping_add(unborn);
        }
        // And what the channels hold: all of it, and the part that is
        // in memory only.
        let bytes = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
        let mut channelled = 0u64;
        for channel in self.channels.values() {
            memory.0 = memory.0.wrapping_add(bytes(channel.bytes.0));
            channelled = channelled.wrapping_add(bytes(channel.bytes.1));
        }
        // And the requests (contract 09 §6): each is of an actor that
        // is there, has its time among the times and its place among
        // its actor's, and one of a volatile actor is of one in memory.
        let mut asked = 0usize;
        for (&reference, held) in &self.requests {
            let request = &held.request;
            let actor = request.actor.serial;
            holds(
                request.reference.shard == self.id
                    && request.reference.serial.get() == reference
                    && request.actor.shard == self.id,
                "a request is under another Reference than its own",
            )?;
            holds(
                self.deadlines.contains(&(request.until, reference))
                    && self
                        .asked
                        .get(&actor)
                        .is_some_and(|asked| asked.contains(&reference)),
                "a request has no time, or is not among its actor's",
            )?;
            holds(
                match self.actors.get(&actor) {
                    Some(actor) => actor.durable == held.stored,
                    None => held.stored,
                },
                "a request of a volatile actor is of none in memory",
            )?;
            holds(
                !request.begun || request.class == host::Class::Once,
                "a request that is not of the class Once is begun",
            )?;
            let size = request.arguments.len();
            asked = asked.saturating_add(size);
            if !held.stored {
                memory.0 = memory.0.wrapping_add(bytes(size));
            }
            channelled = channelled.wrapping_add(bytes(size));
        }
        holds(
            self.deadlines.len() == self.requests.len()
                && self.asked.values().map(BTreeSet::len).sum::<usize>() == self.requests.len()
                && self.asked.values().all(|asked| !asked.is_empty()),
            "a time or a place is of a request that is not held",
        )?;
        holds(
            asked == self.request_bytes,
            "what the requests hold together is counted wrong",
        )?;
        holds(
            self.interrupted
                .iter()
                .all(|reference| self.requests.contains_key(reference)),
            "a request that is not held is to be answered",
        )?;
        memory.1 = memory.1.wrapping_add(channelled);
        holds(
            channelled == self.channelled,
            "what the channels hold together is counted wrong",
        )?;
        holds(
            memory == self.memory,
            "what the actors and the channels hold is counted wrong",
        )
    }

    /// Whether `store` holds the rows of the shard's requests (contract
    /// 09 §7.2): a row of `host_call` for each request of a durable
    /// actor and no other.
    fn check_requests(&self, store: &dyn Store) -> Result<(), String> {
        use alloc::format;
        let failed = |error: StoreError| format!("a read failed: {error}");
        // Until a recovery has read the rows they are not held again.
        if self.recovering && !self.reasked {
            return Ok(());
        }
        let mut expected = self
            .requests
            .iter()
            .filter(|(_, held)| held.stored)
            .map(|(&reference, held)| (rows::actor(reference), held.request.row()));
        let mut from = Vec::new();
        loop {
            let found = store.next(rows::HOST_CALL, &from).map_err(failed)?;
            let expected = expected.next();
            if found != expected {
                return Err(format!(
                    "host_call: the store has {found:02x?} where memory has {expected:02x?}"
                ));
            }
            let Some((key, _)) = found else {
                break;
            };
            from = key;
            from.push(0);
        }
        // A request with a row is that of an actor with one.
        for held in self.requests.values().filter(|held| held.stored) {
            let actor = held.request.actor.serial;
            if !self.actors.contains_key(&actor)
                && store
                    .get(rows::ACTOR, &rows::actor(actor.get()))
                    .map_err(failed)?
                    .is_none()
            {
                return Err(format!("host_call: a request of {actor}, which has no row"));
            }
        }
        let stored = self.requests.values().any(|held| held.stored);
        if stored && self.storage.format.0 < rows::FORMAT_REQUESTS {
            return Err(String::from(
                "a row of a request is written and the format is not that of requests",
            ));
        }
        Ok(())
    }

    /// Whether `store` holds the rows of the shard's channels (contract
    /// 08 §7): a row of `outbox` for each record that is stored and no
    /// other, and of `inbox` the marks that are not behind.
    fn check_channels(&self, store: &dyn Store) -> Result<(), String> {
        use alloc::format;
        let failed = |error: StoreError| format!("a read failed: {error}");
        let (format, stored) = self.storage.format;
        if stored > format {
            return Err(format!("the format is stored as {stored} and is {format}"));
        }
        for (&peer, mark) in &self.storage.marks {
            let row = store.get(rows::INBOX, &rows::peer(peer)).map_err(failed)?;
            let written = !self.storage.unwritten.contains(&peer);
            if written && row != Some(rows::mark(*mark)) {
                return Err(format!(
                    "the mark of shard {peer} is {mark:?} and is not stored"
                ));
            }
            // A mark only moves on.
            let before = row.as_deref().map(rows::numbers::<2>);
            if before.is_some_and(|before| before.is_none_or(|[i, n]| (i, n) > *mark)) {
                return Err(format!(
                    "the mark of shard {peer} is stored beyond {mark:?}"
                ));
            }
        }
        if self
            .storage
            .unwritten
            .iter()
            .any(|peer| !self.storage.marks.contains_key(peer))
        {
            return Err(String::from("a mark that is not there is to be written"));
        }
        // Until a recovery is finished the rows are not held again.
        if self.recovering {
            return Ok(());
        }
        let mut expected = self.channels.iter().flat_map(|(&peer, channel)| {
            channel
                .records
                .iter()
                .take(channel.stored)
                .map(move |(position, body)| (rows::outbox(peer, *position), body.clone()))
        });
        let mut from = Vec::new();
        loop {
            let found = store.next(rows::OUTBOX, &from).map_err(failed)?;
            let expected = expected.next();
            if found != expected {
                return Err(format!(
                    "outbox: the store has {found:02x?} where memory has {expected:02x?}"
                ));
            }
            let Some((key, _)) = found else {
                break;
            };
            from = key;
            from.push(0);
        }
        let outbox = self.channels.values().any(|channel| channel.stored > 0);
        if (outbox || !self.storage.marks.is_empty()) && format < rows::FORMAT_CHANNELS {
            return Err(String::from(
                "a row of a channel is written and the format is not that of channels",
            ));
        }
        Ok(())
    }

    /// Whether the store holds what the shard's memory says it must
    /// (contract 06 §3, §5), between two calls, settled or not, the open
    /// transaction included: row by row, for every actor. `Ok` also when
    /// there is no store. `Err` says what differs.
    ///
    /// What memory does not hold is not compared: the continuation of an
    /// actor that has run since it was written, and the message a turn in
    /// progress took. Every other continuation is encoded again and must
    /// be the stored bytes. It reads the whole store, so it is for tests,
    /// the simulation and fuzzing, and not for a host.
    pub fn check_stored(&self) -> Result<(), String> {
        use alloc::format;
        let Some(store) = &self.storage.store else {
            return Ok(());
        };
        if let Some(error) = self.storage.stopped.get() {
            return Err(format!("the shard has stopped: {error}"));
        }
        let failed = |error: StoreError| format!("a read failed: {error}");
        let durable = |id: Id| {
            id.shard == self.id
                && match self.actors.get(&id.serial) {
                    Some(actor) => actor.durable,
                    None => match &self.telling {
                        Some(telling) if telling.pid == id => telling.durable,
                        _ => store
                            .get(rows::ACTOR, &rows::actor(id.serial.get()))
                            .is_ok_and(|row| row.is_some()),
                    },
                }
        };
        // Whether a volatile actor has a row for its link or monitor with
        // this actor.
        let kept = |id: Id| id.shard != self.id || durable(id);
        let committing = self
            .commit
            .as_ref()
            .filter(|commit| matches!(commit.after, After::Receive { .. }))
            .map(|commit| commit.serial);
        // The shard's own rows. Its bounds are in a committed transaction
        // before a serial below them is issued, so they are never behind;
        // the atoms and the clock are written when a transaction ends.
        let number = |name: &str| -> Result<Option<u64>, String> {
            let value = store.get(rows::META, name.as_bytes()).map_err(failed)?;
            Ok(value.and_then(|value| rows::numbers::<1>(&value).map(|[number]| number)))
        };
        if number(rows::FORMAT)? != Some(self.storage.format.1)
            || number(rows::SHARD)? != Some(u64::from(self.id))
            || number(rows::INCARNATION)? != Some(self.storage.incarnation)
        {
            return Err(String::from(
                "the format, the shard or the incarnation is not stored",
            ));
        }
        let counters = [
            self.serials.pids,
            self.serials.references,
            self.serials.capabilities,
        ];
        for (counter, name) in counters.into_iter().zip(COUNTERS) {
            let stored = number(name)?;
            if counter.next > counter.bound || stored != Some(counter.bound) {
                return Err(format!(
                    "{name}: {stored:?} is stored, {} is reserved and {} is next",
                    counter.bound, counter.next
                ));
            }
        }
        let clock = store
            .get(rows::META, rows::CLOCK.as_bytes())
            .map_err(failed)?
            .and_then(|value| rows::numbers::<3>(&value));
        // The row is what was last written, and when nothing is to be
        // committed that is what memory has.
        let behind = self.storage.is_behind(&self.atoms, self.now);
        let memory = [self.now, self.storage.arrivals, self.storage.durable];
        let (now, arrivals, actors) = self.storage.clock;
        if clock != Some([now, arrivals, actors]) || (!behind && clock != Some(memory)) {
            return Err(format!(
                "the clock is stored as {clock:?} and is {memory:?}"
            ));
        }
        // While the exit of an actor that could not be read is still to
        // be told, others have rows that it does not.
        if !self.broken.is_empty() {
            return Ok(());
        }
        // Those that are not in memory are durable, and are what their
        // rows say: the shard keeps nothing of them.
        let passive = |serial: NonZeroU64| -> Result<Option<Vec<u8>>, String> {
            if self.actors.contains_key(&serial) {
                return Ok(None);
            }
            store
                .get(rows::ACTOR, &rows::actor(serial.get()))
                .map_err(failed)
        };
        let mut alive = self.actors.values().filter(|actor| actor.durable).count();
        // The atoms that were in the table at the last commit have their
        // rows, and when nothing is to be committed those are all.
        if self.storage.atoms > self.atoms.len()
            || (!behind && self.storage.atoms != self.atoms.len())
        {
            return Err(format!(
                "{} atoms count as stored and the table has {}",
                self.storage.atoms,
                self.atoms.len()
            ));
        }
        for index in self.storage.checked.get()..self.storage.atoms {
            let name = u32::try_from(index)
                .ok()
                .and_then(|index| self.atoms.name(index))
                .unwrap_or_default();
            let row = store.get(rows::ATOM, name.as_bytes()).map_err(failed)?;
            if row.is_none_or(|value| !value.is_empty()) {
                return Err(format!("the atom {name} is not stored, or has a value"));
            }
        }
        self.storage.checked.set(self.storage.atoms);
        type Rows = BTreeMap<Vec<u8>, Vec<u8>>;
        let mut expected: BTreeMap<&str, Rows> = BTreeMap::new();
        let mut expect = |table: &'static str, key: Vec<u8>, value: Vec<u8>| {
            expected.entry(table).or_default().insert(key, value);
        };
        for (&serial, actor) in &self.actors {
            let own = serial.get();
            let pid = self.pid(serial);
            let table = if actor.durable {
                rows::RELATION
            } else {
                rows::VOLATILE
            };
            let mut related = 0;
            for &peer in &actor.links {
                if actor.durable || kept(peer) {
                    related += 1;
                    expect(table, rows::link(own, peer), Vec::new());
                }
            }
            for (&reference, &target) in &actor.monitors {
                if actor.durable || kept(target) {
                    related += 1;
                    expect(table, rows::monitor(own, reference), rows::id(target));
                }
            }
            for (&reference, &holder) in &actor.watchers {
                let holder = self.pid(holder);
                if let Some(reference) = NonZeroU64::new(reference)
                    && (actor.durable || durable(holder))
                {
                    related += 1;
                    let reference = Id {
                        shard: self.id,
                        serial: reference,
                    };
                    expect(table, rows::watcher(own, reference), rows::id(holder));
                }
            }
            // Those of actors of other shards are rows of a volatile
            // actor too (contract 08 §7.3).
            for (&reference, &holder) in &actor.far {
                related += 1;
                let holder = Id {
                    shard: reference.shard,
                    serial: holder,
                };
                expect(table, rows::watcher(own, reference), rows::id(holder));
            }
            if !actor.durable {
                if related != actor.stored.rows {
                    return Err(format!(
                        "{pid:?} counts {} rows and has {related}",
                        actor.stored.rows
                    ));
                }
                continue;
            }
            expect(
                rows::ACTOR,
                rows::actor(own),
                rows::actor_value_bound(
                    actor.priority.stored(),
                    actor.trap_exit,
                    actor.stored.until,
                    actor.stored.wait,
                    actor.process.bound(),
                ),
            );
            if actor.process.bound() != BASE && self.storage.format.0 < rows::FORMAT_RELEASES {
                return Err(format!(
                    "{pid:?} is of a release and the format is not that of releases"
                ));
            }
            // Where the phase says until when the actor waits, the rows
            // must say the same. (A search that a message began has no
            // time, whatever the receive had.)
            let waits = match actor.phase {
                Phase::Waiting { timer, .. } => Some(timer),
                Phase::Looking {
                    until: Until::At(time),
                    ..
                } => Some(Some(time)),
                _ => None,
            };
            if let Some(until) = waits
                && (until != actor.stored.until || until != actor.stored.due)
            {
                return Err(format!(
                    "{pid:?} waits until {until:?} and is stored otherwise"
                ));
            }
            // A receive that does not wait is due at the time of its
            // commit, and an actor that has not committed a turn at 0.
            let now = matches!(
                actor.phase,
                Phase::Looking {
                    until: Until::Now,
                    ..
                }
            );
            if now && (actor.stored.until.is_none() || actor.stored.until != actor.stored.due) {
                return Err(format!("{pid:?} does not wait and is not due"));
            }
            if actor.turn == 0
                && committing != Some(serial)
                && (actor.stored.until.is_some() || actor.stored.due != Some(0))
            {
                return Err(format!("{pid:?} is at its start and is not due at 0"));
            }
            if let Some(time) = actor.stored.due {
                expect(rows::DUE, rows::due(time, own), Vec::new());
            }
            if let Some(name) = self
                .named
                .get(&serial)
                .and_then(|name| self.atoms.name(*name))
            {
                let mut holder = Vec::new();
                ravm_format::wire::write_uleb(&mut holder, own);
                expect(rows::NAME, name.as_bytes().to_vec(), holder);
                expect(
                    rows::RELATION,
                    rows::relation(own, rows::NAMED),
                    name.as_bytes().to_vec(),
                );
            }
            for (&peer, &count) in &actor.unlinks {
                expect(
                    rows::RELATION,
                    rows::unlinks(own, peer),
                    rows::number(u64::from(count)),
                );
            }
            for message in &actor.mailbox {
                expect(
                    rows::MAILBOX,
                    rows::mailbox(own, message.arrival),
                    mailbox_value(message),
                );
            }
            if let Some(arrival) = actor.consumed {
                let key = rows::mailbox(own, arrival);
                let Some(value) = store.get(rows::MAILBOX, &key).map_err(failed)? else {
                    return Err(format!("the message {pid:?} took is not stored"));
                };
                expect(rows::MAILBOX, key, value);
            }
            // The continuation: what the process encodes to, if nothing
            // has run since it was written; else the pieces as they are,
            // which must be of the sizes of contract 06 §5.4.
            if actor.stored.pieces == 0 {
                return Err(format!("{pid:?} has no continuation"));
            }
            if actor.clean {
                let turn = actor.turn + u64::from(committing == Some(serial));
                let mut persist = Persist::new(turn, usize::MAX);
                let mut budget = Budget::new(u64::MAX);
                let Ok(Step::Done(state)) =
                    persist.run(&actor.process, &self.release, &self.atoms, &mut budget)
                else {
                    return Err(format!("{pid:?} does not encode"));
                };
                if rows::pieces(state.len()) != actor.stored.pieces {
                    return Err(format!("{pid:?} counts other pieces than it has"));
                }
                for (chunk, piece) in (0..).zip(state.chunks(rows::PIECE_BYTES)) {
                    expect(rows::STATE, rows::state(own, chunk), piece.to_vec());
                }
            } else {
                for chunk in 0..actor.stored.pieces {
                    let key = rows::state(own, chunk);
                    let piece = store.get(rows::STATE, &key).map_err(failed)?;
                    let last = chunk + 1 == actor.stored.pieces;
                    match piece {
                        Some(piece)
                            if piece.len() == rows::PIECE_BYTES
                                || (last && (1..rows::PIECE_BYTES).contains(&piece.len())) =>
                        {
                            expect(rows::STATE, key, piece);
                        }
                        _ => {
                            return Err(format!("{pid:?} lacks piece {chunk}, or its size is off"));
                        }
                    }
                }
            }
        }
        // The `state` rows of an actor that was set aside stay (contract
        // 06 §9.3), and belong to nobody.
        let aside = |key: &[u8]| -> Result<bool, String> {
            Ok(match key.get(..8) {
                Some(serial) => store
                    .get(rows::QUARANTINE, serial)
                    .map_err(failed)?
                    .is_some(),
                None => false,
            })
        };
        // The actor a row is of.
        let owner = |table: &str, key: &[u8], value: &[u8]| {
            let serial = match table {
                rows::DUE => key.get(8..),
                rows::NAME => {
                    return rows::numbers(value).and_then(|[serial]| NonZeroU64::new(serial));
                }
                rows::VOLATILE => None,
                _ => key.get(..8),
            };
            <[u8; 8]>::try_from(serial?)
                .ok()
                .and_then(|serial| NonZeroU64::new(u64::from_be_bytes(serial)))
        };
        for table in rows::TABLES {
            // The rows of lost volatile actors are there until a
            // recovery has ended each of them (§7.2).
            if table == rows::VOLATILE && self.recovering {
                continue;
            }
            let mut expected = expected.remove(table).unwrap_or_default().into_iter();
            let mut from = Vec::new();
            loop {
                let stored = store.next(table, &from).map_err(failed)?;
                if let Some((key, _)) = &stored
                    && table == rows::STATE
                    && aside(key)?
                {
                    from.clone_from(key);
                    from.push(0);
                    continue;
                }
                // The rows of an actor that is not in memory are all
                // there is of it, and there is nothing to hold them
                // against but each other: its timeout is at the time
                // its own row says, and not at one that has been looked
                // at already unless a recovery put it in its queue; and
                // its name is the one its own rows give it.
                if let Some((key, value)) = &stored
                    && let Some(serial) = owner(table, key, value)
                    && let Some(row) = passive(serial)?
                {
                    let own = serial.get();
                    let roused = self.roused.0.contains(&serial);
                    let sound = match table {
                        rows::ACTOR => {
                            alive += 1;
                            rows::read_actor(&row).is_some()
                        }
                        rows::DUE => key.first_chunk::<8>().is_some_and(|time| {
                            let time = u64::from_be_bytes(*time);
                            let until = rows::read_actor(&row).and_then(|(_, _, until)| until);
                            self.recovering
                                || (roused && (time == 0 || until == Some(time)))
                                || (until == Some(time) && time > self.fired)
                        }),
                        rows::NAME => {
                            store
                                .get(rows::RELATION, &rows::relation(own, rows::NAMED))
                                .map_err(failed)?
                                .as_ref()
                                == Some(key)
                        }
                        _ => true,
                    };
                    if !sound {
                        return Err(format!(
                            "{table} has {key:?} of {serial}, which is not in memory"
                        ));
                    }
                    from.clone_from(key);
                    from.push(0);
                    continue;
                }
                let expected = expected.next();
                if stored != expected {
                    return Err(format!(
                        "{table}: the store has {stored:02x?} where memory has {expected:02x?}"
                    ));
                }
                let Some((key, _)) = stored else {
                    break;
                };
                from = key;
                from.push(0);
            }
        }
        self.check_channels(&**store)?;
        self.check_requests(&**store)?;
        if self.grants.granted().next().is_some() && self.storage.format.0 < rows::FORMAT_REQUESTS {
            return Err(String::from(
                "a capability has a row and the format is not that of requests",
            ));
        }
        // The capabilities (contract 09 §7.1): a row for each that was
        // granted, and no other.
        let mut expected = self.grants.granted();
        let mut from = Vec::new();
        loop {
            let found = store.next(rows::CAPABILITY, &from).map_err(failed)?;
            let expected = expected
                .next()
                .map(|(serial, name)| (rows::actor(serial), name.as_bytes().to_vec()));
            if found != expected {
                return Err(format!(
                    "capability: the store has {found:02x?} where memory has {expected:02x?}"
                ));
            }
            let Some((key, _)) = found else {
                break;
            };
            from = key;
            from.push(0);
        }
        if u64::try_from(alive) != Ok(self.storage.durable) {
            return Err(format!(
                "{alive} durable actors are counted as {}",
                self.storage.durable
            ));
        }
        let volatile = self.actors.values().filter(|actor| !actor.durable).count();
        if alive + volatile != self.count {
            return Err(format!(
                "{alive} durable actors and {volatile} volatile ones are counted as {}",
                self.count
            ));
        }
        Ok(())
    }

    /// The modules the shard's actors run.
    #[must_use]
    pub fn release(&self) -> &Release {
        &self.release
    }

    /// Adds `module` to the release of the shard that runs (contract 07
    /// §3.1), and gives its index there. What its actors run is not
    /// changed: a module is only added. Its atoms that the table does not
    /// hold are added to it, and written at the next commit like any
    /// other (contract 06 §5.2).
    ///
    /// # Errors
    ///
    /// [`LoadError::Duplicate`] if the release has a module of its name;
    /// the other errors of [`LoadedModule::load`]. A module that is
    /// refused changes nothing, its atoms among it: they are added to a
    /// copy of the table, which takes its place once the module is
    /// loaded.
    pub fn add_module(&mut self, module: &Module) -> Result<usize, LoadError> {
        let name = self.atoms.lookup(module.name());
        if name.is_some_and(|name| self.release.by_name(name).is_some()) {
            return Err(LoadError::Duplicate);
        }
        let mut atoms = self.atoms.clone();
        let loaded = LoadedModule::load(module, self.id, &mut atoms)?;
        let index = self.release.add(loaded)?;
        self.atoms = atoms;
        self.wake(module.hash());
        Ok(index)
    }

    /// Holds `module` under its identity, in no release (contract 07
    /// §3.1), and gives its index: a release that is declared names it.
    /// A module the shard holds already is that one.
    ///
    /// # Errors
    ///
    /// Those of [`LoadedModule::load`]. A module that is refused changes
    /// nothing.
    pub fn hold_module(&mut self, module: &Module) -> Result<usize, LoadError> {
        // One that was forgotten is loaded again, and is the one there
        // was.
        if let Some(index) = self.release.by_hash(module.hash()) {
            return Ok(index);
        }
        let mut atoms = self.atoms.clone();
        let loaded = LoadedModule::load(module, self.id, &mut atoms)?;
        let index = self.release.hold(loaded);
        self.atoms = atoms;
        self.wake(module.hash());
        Ok(index)
    }

    /// Declares the release `number` of the shard that runs, as the
    /// modules of the identities `hashes` (specification §11). The root
    /// actors that are started from now on are of it, if its number is
    /// the greatest; the actors there are stay as they are.
    ///
    /// # Errors
    ///
    /// See [`ReleaseError`].
    pub fn declare(
        &mut self,
        number: u32,
        hashes: &[[u8; HASH_BYTES]],
    ) -> Result<(), ReleaseError> {
        self.release.declare(number, hashes)
    }

    /// The continuation of the durable actor `pid` as its last commit left
    /// it (contract 06 §4); `None` if no such actor is alive or it is
    /// volatile.
    ///
    /// With a store it is read from there, as the open transaction has
    /// it: while a turn commits, that turn's already. It is `None` also
    /// when the shard has stopped, which it does if the store fails
    /// here.
    #[must_use]
    pub fn continuation(&mut self, pid: Id) -> Option<Vec<u8>> {
        if pid.shard == self.id {
            self.present(pid.serial);
        }
        let actor = match self.actors.get(&pid.serial) {
            Some(actor)
                if pid.shard == self.id
                    && actor.durable
                    && self.storage.stopped.get().is_none() =>
            {
                actor
            }
            _ => return None,
        };
        let Some(store) = &self.storage.store else {
            return Some(actor.state.clone());
        };
        let mut state = Vec::new();
        for chunk in 0..actor.stored.pieces {
            let key = rows::state(pid.serial.get(), chunk);
            match store.get(rows::STATE, &key) {
                Ok(piece) => state.extend_from_slice(&piece?),
                // A read that fails stops the shard as a write does.
                Err(error) => {
                    self.storage.stopped.set(Some(error));
                    return None;
                }
            }
        }
        Some(state)
    }

    /// How many messages the mailbox of `pid` holds; `None` if no such
    /// actor is alive.
    #[must_use]
    pub fn mailbox(&self, pid: Id) -> Option<usize> {
        match self.actors.get(&pid.serial) {
            Some(actor) if pid.shard == self.id => Some(actor.mailbox.len()),
            // One that is not in memory has its messages in its rows.
            None if pid.shard == self.id && self.alive(pid.serial) => self
                .storage
                .rows_of(rows::MAILBOX, pid.serial.get())
                .ok()
                .map(|rows| rows.len()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
    use ravm_format::rasm::assemble;

    use super::*;
    use crate::code::LoadedModule;
    use crate::store::MemoryStore;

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
        let mut serials = Serials::new();
        serials.pids = Counter::new(2, MAX_PAYLOAD);
        let mut storage = Storage::default();
        let mut effects = Vec::new();
        let mut free = 1;
        let mut turn = Turn {
            pid: Word::local_pid(1).expect("a Pid"),
            serials: Issuer {
                serials: &mut serials,
                storage: &mut storage,
                atoms,
                now: 0,
                records: 0,
                settled: true,
            },
            effects: &mut effects,
            free: &mut free,
            spawned: &mut 0,
            fetches: false,
            room: u64::MAX,
            base: 0,
            child_words: words,
            max_state_bytes: usize::MAX,
            names: &BTreeMap::new(),
            named: &BTreeMap::new(),
            live: &BTreeSet::new(),
            changes: &mut Changes::default(),
            max_message_bytes: 1 << 20,
            sent: &mut (0, 0),
            max_sent: (usize::MAX, usize::MAX),
            monitored: &mut 0,
            max_monitored: usize::MAX,
            grants: &mut Grants::default(),
            number: 0,
            asking: &mut (0, 0),
            asked: (0, 0, 0),
            max_asked: (usize::MAX, usize::MAX, usize::MAX),
            calls: None,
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

    /// A reservation that the store fails is not `system_limit`, which a
    /// handler could catch: the actor runs no further (contract 06 §9.1).
    #[test]
    fn a_failed_reservation_reaches_no_handler() {
        const CAREFUL: &str = "
module c abi 1
func careful/0 export locals 0 stack 3
try:
    MAKE_REF
    RETURN
caught:
    POP
    POP
    ATOM caught
    RETURN
    handler @try @caught @caught
end
";
        let mut atoms = AtomTable::default();
        let module = assemble(CAREFUL, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
        let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
        let mut release = Release::new();
        release.add(loaded).expect("a new name");
        let index = release
            .by_name(atoms.lookup("c").expect("atom"))
            .expect("module");
        let careful = release
            .module(index)
            .and_then(|module| module.exported(atoms.lookup("careful").expect("atom"), 0))
            .expect("exported");
        // What the actor gets when the store fails, and when the counter
        // is at its end.
        let run = |fails: bool| {
            let store = MemoryStore::new();
            if fails {
                store.fail_after(0);
            }
            let mut storage = Storage {
                store: Some(Box::new(store)),
                ..Storage::default()
            };
            let mut serials = Serials::new();
            if !fails {
                serials.references = Counter::new(7, 7);
            }
            let mut process = Process::new(SHARD, 1 << 12);
            process
                .start(&release, index, careful, &[])
                .expect("starts");
            let mut turn = Turn {
                pid: Word::local_pid(1).expect("a Pid"),
                serials: Issuer {
                    serials: &mut serials,
                    storage: &mut storage,
                    atoms: &atoms,
                    now: 0,
                    records: 0,
                    settled: true,
                },
                effects: &mut Vec::new(),
                free: &mut 0,
                spawned: &mut 0,
                fetches: false,
                room: u64::MAX,
                base: 0,
                child_words: 0,
                max_state_bytes: usize::MAX,
                names: &BTreeMap::new(),
                named: &BTreeMap::new(),
                live: &BTreeSet::new(),
                changes: &mut Changes::default(),
                max_message_bytes: 1 << 20,
                sent: &mut (0, 0),
                max_sent: (usize::MAX, usize::MAX),
                monitored: &mut 0,
                max_monitored: usize::MAX,
                grants: &mut Grants::default(),
                number: 0,
                asking: &mut (0, 0),
                asked: (0, 0, 0),
                max_asked: (usize::MAX, usize::MAX, usize::MAX),
                calls: None,
            };
            let outcome = process.run_in(&release, &atoms, &mut Budget::new(1 << 20), &mut turn);
            (outcome, storage.stopped.get())
        };
        assert!(matches!(run(false), (Outcome::Returned(_), None)));
        assert!(matches!(
            run(true),
            (Outcome::Paused, Some(StoreError::Failed))
        ));
    }

    /// `Shard::check` is what the tests, the simulation and the fuzzing
    /// hold a shard against, and no function of the shard brings one to
    /// a state it refuses: so what it refuses is put there by hand.
    #[test]
    fn check_finds_what_does_not_agree() {
        const WAITING: &str = "
module w abi 1
func wait/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RETURN
none:
    NIL
    RETURN
end
";
        // Two actors that wait, `a` and `b`, and no third.
        let two = || {
            let mut atoms = AtomTable::default();
            let module = assemble(WAITING, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
            let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
            let mut release = Release::new();
            release.add(loaded).expect("a new name");
            let (module, wait) = (
                atoms.lookup("w").expect("atom"),
                atoms.lookup("wait").expect("atom"),
            );
            let mut shard = Shard::new(SHARD, Config::default(), atoms, release);
            let mut spawn = || {
                shard
                    .spawn(module, wait, &[], Priority::Normal)
                    .expect("spawns")
                    .serial
            };
            let (a, b) = (spawn(), spawn());
            while shard.run() != Progress::Idle {}
            (shard, a, b)
        };
        type Damage = fn(&mut Shard, NonZeroU64, NonZeroU64);
        fn actor(shard: &mut Shard, serial: NonZeroU64) -> &mut Actor {
            shard.actors.get_mut(&serial).expect("an actor")
        }
        // An actor that is not there, and the exit of it that is being
        // told, to nobody.
        fn nobody() -> NonZeroU64 {
            NonZeroU64::new(9).expect("not zero")
        }
        fn telling(shard: &mut Shard) {
            shard.telling = Some(Telling {
                pid: shard.pid(nobody()),
                durable: false,
                reason: Reason::atom("gone"),
                links: BTreeSet::new(),
                watchers: BTreeMap::new(),
                far: BTreeMap::new(),
                monitors: BTreeMap::new(),
                abroad: None,
            });
        }
        let cases: [(&str, Damage); 32] = [
            ("a serial without an actor", |shard, _, _| {
                shard.live.insert(nobody());
            }),
            ("a module asked for that nobody waits for", |shard, _, _| {
                shard.lacking.push([7; HASH_BYTES]);
            }),
            ("one that waits for a module at a receive", |shard, a, _| {
                actor(shard, a).process.wanting([7; HASH_BYTES]);
                shard.lacking.push([7; HASH_BYTES]);
            }),
            ("one that was roused and is in no queue", |shard, _, _| {
                shard.roused.0.insert(nobody());
            }),
            ("one that was roused and is in memory", |shard, a, _| {
                shard.roused.0.insert(a);
                shard.queues[Priority::High.queue()].push_back((a, 0));
            }),
            ("a name in one map only", |shard, a, _| {
                shard.named.insert(a, 5);
            }),
            ("a name without an actor", |shard, _, _| {
                shard.names.insert(5, nobody());
                shard.named.insert(nobody(), 5);
            }),
            ("a name that its actor has otherwise", |shard, a, b| {
                shard.names.insert(5, a);
                shard.named.insert(b, 5);
            }),
            ("a link with one side", |shard, a, b| {
                let peer = shard.pid(b);
                actor(shard, a).links.insert(peer);
            }),
            ("a link with nobody", |shard, a, _| {
                let peer = shard.pid(nobody());
                actor(shard, a).links.insert(peer);
            }),
            ("a link with itself", |shard, a, _| {
                let own = shard.pid(a);
                actor(shard, a).links.insert(own);
            }),
            (
                "a link that the one that is gone did not have",
                |shard, a, _| {
                    telling(shard);
                    let peer = shard.pid(nobody());
                    actor(shard, a).links.insert(peer);
                },
            ),
            ("a monitor with one side", |shard, a, b| {
                let target = shard.pid(b);
                actor(shard, a).monitors.insert(7, target);
            }),
            (
                "a monitor on one that is gone, which had none",
                |shard, a, _| {
                    telling(shard);
                    let target = shard.pid(nobody());
                    actor(shard, a).monitors.insert(7, target);
                },
            ),
            ("a monitor that nobody holds", |shard, a, b| {
                actor(shard, a).watchers.insert(7, b);
            }),
            (
                "a monitor of one that is gone, which held none",
                |shard, a, _| {
                    telling(shard);
                    actor(shard, a).watchers.insert(7, nobody());
                },
            ),
            ("a mailbox of another size", |shard, a, _| {
                actor(shard, a).mailbox_bytes += 1;
            }),
            (
                "one that waits in a queue that is not its own",
                |shard, a, _| {
                    shard.queues[Priority::High.queue()].push_back((a, 0));
                },
            ),
            (
                "one that joined a queue at a time to come",
                |shard, a, _| {
                    let later = shard.now + 1;
                    shard.queues[Priority::Normal.queue()].push_back((a, later));
                    actor(shard, a).phase = Phase::Running;
                },
            ),
            ("one that waits in its own queue", |shard, a, _| {
                shard.queues[Priority::Normal.queue()].push_back((a, 0));
            }),
            ("a timer that is nobody's", |shard, a, _| {
                shard.timers.insert((5, a));
            }),
            (
                "a volatile actor among those that may be dropped",
                |shard, a, _| {
                    let now = shard.now;
                    shard.idle.insert((now, a));
                },
            ),
            ("a free place too many", |shard, _, _| {
                shard.free += 1;
            }),
            (
                "free places while the shard is over its limit",
                |shard, _, _| {
                    shard.free += 1;
                    shard.over = 1;
                },
            ),
            ("an actor that is counted wrong", |shard, a, _| {
                actor(shard, a).counted.0 += 8;
            }),
            ("a sum that is not that of its actors", |shard, _, _| {
                shard.memory.1 += 1;
            }),
            ("an actor that ends without a last turn", |shard, a, _| {
                actor(shard, a).phase = Phase::Ending;
            }),
            (
                "an actor that is parked while nothing recovers",
                |shard, a, _| {
                    actor(shard, a).phase = Phase::Parked {
                        place: Place::Receive,
                    };
                },
            ),
            (
                "a monitor of another shard under a reference of this one",
                |shard, a, _| {
                    let reference = shard.pid(nobody());
                    actor(shard, a).far.insert(reference, nobody());
                },
            ),
            ("an unlink of an actor of this shard", |shard, a, b| {
                let peer = shard.pid(b);
                actor(shard, a).unlinks.insert(peer, 1);
            }),
            ("no unlink that is counted as one", |shard, a, _| {
                let peer = Id {
                    shard: SHARD + 1,
                    serial: nobody(),
                };
                actor(shard, a).unlinks.insert(peer, 0);
            }),
            (
                "a signal that is held while nothing commits",
                |shard, a, b| {
                    let from = shard.pid(b);
                    shard.held.push(Signal::Exit {
                        to: a,
                        from,
                        reason: Reason::atom("held"),
                        sent: false,
                    });
                },
            ),
        ];
        for (what, damage) in cases {
            let (mut shard, a, b) = two();
            assert_eq!(shard.check(), Ok(()));
            damage(&mut shard, a, b);
            assert!(shard.check().is_err(), "{what}");
        }
        // While an actor that could not be read is still to be told of,
        // nothing is held against the shard.
        let (mut shard, a, _) = two();
        shard.live.insert(nobody());
        shard
            .broken
            .push_back((a, "state_corrupt", Relations::default()));
        assert_eq!(shard.check(), Ok(()));
    }

    #[test]
    fn check_stored_finds_what_the_rows_do_not_bear_out() {
        const WAITING: &str = "
module w abi 1
func wait/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RETURN
none:
    NIL
    RETURN
end
func nap/0 export locals 0 stack 1
    INT 1000
    RECEIVE @none
    RETURN
none:
    NIL
    RETURN
end
";
        // A durable actor that waits, for ever or until 1,000, over a
        // store that holds what the shard says.
        let waiting = |function: &str| {
            let mut atoms = AtomTable::default();
            let module = assemble(WAITING, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
            let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
            let mut release = Release::new();
            release.add(loaded).expect("a new name");
            let (module, function) = (
                atoms.lookup("w").expect("atom"),
                atoms.lookup(function).expect("atom"),
            );
            let store = Box::new(MemoryStore::new());
            let mut shard =
                Shard::open(SHARD, Config::default(), atoms, release, store).expect("activates");
            let serial = shard
                .spawn_durable(module, function, &[], Priority::Normal, true)
                .expect("spawns")
                .serial;
            while shard.run() != Progress::Idle {}
            assert!(shard.persist());
            assert_eq!(shard.check_stored(), Ok(()));
            (shard, serial)
        };
        let due_now = Phase::Looking {
            reference: None,
            until: Until::Now,
            next: 0,
        };
        // More atoms counted as stored than there are.
        let (mut shard, _) = waiting("wait");
        shard.storage.atoms += 1;
        assert!(shard.check_stored().is_err());
        // An actor that has run no turn, and is not due at its start.
        let (mut shard, serial) = waiting("wait");
        shard.actors.get_mut(&serial).expect("an actor").turn = 0;
        assert!(shard.check_stored().is_err());
        // One whose time has come, and that was to wait for ever.
        let (mut shard, serial) = waiting("wait");
        shard.actors.get_mut(&serial).expect("an actor").phase = due_now;
        assert!(shard.check_stored().is_err());
        // A monitor of another shard on it, and an unlink that another
        // shard has not answered, of which it has no row.
        let far = Id {
            shard: SHARD + 1,
            serial,
        };
        let (mut shard, serial) = waiting("wait");
        let actor = shard.actors.get_mut(&serial).expect("an actor");
        actor.far.insert(far, serial);
        assert!(shard.check_stored().is_err());
        let (mut shard, serial) = waiting("wait");
        let actor = shard.actors.get_mut(&serial).expect("an actor");
        actor.unlinks.insert(far, 1);
        assert!(shard.check_stored().is_err());
        // One whose time has come where its rows say: it is sound.
        let (mut shard, serial) = waiting("nap");
        shard.actors.get_mut(&serial).expect("an actor").phase = due_now;
        assert_eq!(shard.check_stored(), Ok(()));
        // One that waits, or searches, until another time than its rows
        // say.
        let (mut shard, serial) = waiting("nap");
        let actor = shard.actors.get_mut(&serial).expect("an actor");
        let Phase::Waiting {
            reference,
            timer: Some(1_000),
            since,
        } = actor.phase
        else {
            panic!("it waits until 1,000");
        };
        actor.phase = Phase::Waiting {
            reference,
            timer: Some(999),
            since,
        };
        assert!(shard.check_stored().is_err());
        shard.actors.get_mut(&serial).expect("an actor").phase = Phase::Looking {
            reference,
            until: Until::At(999),
            next: 0,
        };
        assert!(shard.check_stored().is_err());
        shard.actors.get_mut(&serial).expect("an actor").phase = Phase::Looking {
            reference,
            until: Until::At(1_000),
            next: 0,
        };
        assert_eq!(shard.check_stored(), Ok(()));
    }

    /// A shard over a store with two records for shard 2, the first with
    /// a row and the second in memory only, and a mark of shard 3.
    fn with_channels() -> Shard {
        channels_over(&MemoryStore::new())
    }

    fn channels_over(store: &MemoryStore) -> Shard {
        let mut shard = Shard::open(
            SHARD,
            Config::default(),
            AtomTable::default(),
            Release::new(),
            Box::new(store.clone()),
        )
        .expect("activates");
        shard.post(2, channel::message(1, &[1, 0]), true);
        shard.post(2, channel::message(1, &[1, 0]), false);
        let mut batch = channel::head(3, SHARD, 1);
        channel::push(&mut batch, (1, 1), &channel::message(9, &[1, 0]));
        shard.deliver(&batch).expect("is taken");
        while shard.run() != Progress::Idle {}
        assert_eq!((shard.check(), shard.check_stored()), (Ok(()), Ok(())));
        shard
    }

    /// A shard over `store` with two requests of a durable actor that
    /// is not in memory, the second a statement, and a capability.
    fn requests_over(store: &MemoryStore) -> Shard {
        let mut shard = Shard::open(
            SHARD,
            Config::default(),
            AtomTable::default(),
            Release::new(),
            Box::new(store.clone()),
        )
        .expect("activates");
        let (host, _) = host::Seeded::new(0);
        shard
            .resources(
                alloc::vec![Resource::plain("clock", host::Kind::Clock)],
                Box::new(host),
            )
            .expect("resources");
        shard.grants.grant("clock", 1);
        shard
            .storage
            .put(rows::CAPABILITY, &rows::actor(1), b"clock");
        // The row of the actor, which is the store's to hold while the
        // actor is not in memory.
        let row = rows::actor_value_with(Priority::Normal.stored(), false, None, (0, 0, 0));
        shard.storage.put(rows::ACTOR, &rows::actor(9), &row);
        // Counted, unless an earlier life left it.
        if shard.count == 0 {
            shard.storage.durable = 1;
            shard.count = 1;
            shard.free -= 1;
        }
        for (reference, class) in [(4, host::Class::Again), (5, host::Class::Once)] {
            let request = Request {
                reference: Id::new(SHARD, reference).expect("a serial"),
                actor: Id::new(SHARD, 9).expect("a serial"),
                turn: 1,
                index: 0,
                function: host::Function::R2Get as u8,
                class,
                begun: false,
                until: 30,
                name: String::from("bucket"),
                arguments: alloc::vec![1, 2, 3],
            };
            shard.hold(request, true, true, true);
        }
        assert!(shard.persist());
        assert_eq!((shard.check(), shard.check_stored()), (Ok(()), Ok(())));
        shard
    }

    #[test]
    fn check_stored_finds_an_actor_of_a_release_in_a_store_of_another_format() {
        let mut atoms = AtomTable::default();
        let module = assemble(
            "module w abi 1\nfunc wait/0 export locals 0 stack 1\n    ATOM infinity\n    RECEIVE @none\n    RETURN\nnone:\n    NIL\n    RETURN\nend\n",
            DEFAULT_MAX_MODULE_BYTES,
        )
        .expect("assembles");
        let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
        let mut release = Release::new();
        release.add(loaded).expect("a new name");
        release.declare(1, &[*module.hash()]).expect("declared");
        let (name, function) = (
            atoms.lookup("w").expect("atom"),
            atoms.lookup("wait").expect("atom"),
        );
        let store = Box::new(MemoryStore::new());
        let mut shard =
            Shard::open(SHARD, Config::default(), atoms, release, store).expect("activates");
        shard
            .spawn_durable(name, function, &[], Priority::Normal, true)
            .expect("spawns");
        while shard.run() == Progress::More {}
        assert_eq!(shard.storage.format.0, rows::FORMAT_RELEASES);
        assert_eq!(shard.check_stored(), Ok(()));
        shard.storage.format.0 = rows::FORMAT_REQUESTS;
        let found = shard.check_stored().expect_err("the format");
        assert!(found.contains("is of a release"), "{found}");
    }

    #[test]
    fn check_finds_a_request_that_does_not_agree() {
        type Damage = fn(&mut Shard);
        let damages: [(Damage, &str); 11] = [
            (
                |shard| {
                    let held = shard.requests.remove(&4).expect("a request");
                    shard.requests.insert(6, held);
                },
                "under another Reference",
            ),
            (
                |shard| {
                    shard.deadlines.remove(&(30, 4));
                },
                "has no time",
            ),
            (
                |shard| {
                    let serial = NonZeroU64::new(9).expect("a serial");
                    shard.asked.get_mut(&serial).expect("asked").remove(&4);
                },
                "is not among its actor's",
            ),
            (
                |shard| shard.requests.get_mut(&4).expect("a request").stored = false,
                "of none in memory",
            ),
            (
                |shard| shard.requests.get_mut(&4).expect("a request").request.begun = true,
                "not of the class Once is begun",
            ),
            (
                |shard| {
                    shard.deadlines.insert((31, 6));
                },
                "of a request that is not held",
            ),
            (
                |shard| {
                    let serial = NonZeroU64::new(8).expect("a serial");
                    shard.asked.insert(serial, BTreeSet::new());
                },
                "of a request that is not held",
            ),
            (
                |shard| shard.request_bytes += 1,
                "what the requests hold together is counted wrong",
            ),
            (|shard| shard.interrupted.push_back(6), "is to be answered"),
            (
                |shard| {
                    let request = &mut shard.requests.get_mut(&4).expect("a request").request;
                    request.reference.shard = SHARD + 1;
                },
                "under another Reference",
            ),
            (
                |shard| {
                    let request = &mut shard.requests.get_mut(&4).expect("a request").request;
                    request.actor.shard = SHARD + 1;
                },
                "under another Reference",
            ),
        ];
        for (damage, what) in damages {
            let mut shard = requests_over(&MemoryStore::new());
            damage(&mut shard);
            let found = shard.check().expect_err(what);
            assert!(found.contains(what), "{found}: {what}");
        }
        // What a request holds is counted with what the channels hold.
        let mut shard = requests_over(&MemoryStore::new());
        assert_eq!((shard.channelled, shard.memory), (6, (0, 6)));
        shard.channelled -= 1;
        assert!(shard.check().is_err());
    }

    #[test]
    fn check_stored_finds_what_the_rows_of_a_request_do_not_bear_out() {
        type Damage = fn(&mut MemoryStore);
        let damages: [(Damage, &str); 8] = [
            (
                |store| store.delete("host_call", &rows::actor(4)).expect("delete"),
                "host_call",
            ),
            (
                |store| store.delete("actor", &rows::actor(9)).expect("delete"),
                "which has no row",
            ),
            (
                |store| store.put("host_call", &rows::actor(5), &[1]).expect("put"),
                "host_call",
            ),
            (
                |store| store.put("host_call", &rows::actor(7), &[1]).expect("put"),
                "host_call",
            ),
            (
                |store| store.delete("capability", &rows::actor(1)).expect("delete"),
                "capability",
            ),
            (
                |store| {
                    store
                        .put("capability", &rows::actor(1), b"log")
                        .expect("put")
                },
                "capability",
            ),
            (
                |store| {
                    store
                        .put("capability", &rows::actor(2), b"log")
                        .expect("put")
                },
                "capability",
            ),
            (
                |store| {
                    store
                        .put("meta", b"format", &rows::number(rows::FORMAT_CHANNELS))
                        .expect("put");
                },
                "format",
            ),
        ];
        for (damage, what) in damages {
            let store = MemoryStore::new();
            let shard = requests_over(&store);
            let mut handle = store.clone();
            damage(&mut handle);
            handle.commit().expect("commit");
            let found = shard.check_stored().expect_err(what);
            assert!(found.contains(what), "{found}: {what}");
        }
        // A statement that is begun has that in its row.
        let store = MemoryStore::new();
        let mut shard = requests_over(&store);
        assert!(shard.begun(Id::new(SHARD, 5).expect("a serial")));
        assert!(shard.persist());
        assert_eq!(shard.check_stored(), Ok(()));
        shard.requests.get_mut(&5).expect("a request").request.begun = false;
        assert!(shard.check_stored().is_err());
        // And the format says that there are such rows.
        let mut shard = requests_over(&store);
        shard.storage.format.0 = rows::FORMAT_CHANNELS;
        assert!(shard.check_stored().is_err());
    }

    #[test]
    fn check_finds_a_channel_that_does_not_agree() {
        type Damage = fn(&mut Shard);
        fn channel(shard: &mut Shard) -> &mut Channel {
            shard.channels.get_mut(&2).expect("a channel")
        }
        let damages: [(Damage, &str); 15] = [
            (|shard| channel(shard).records[0].0 = (0, 1), "has not made"),
            (|shard| channel(shard).records.clear(), "a channel is empty"),
            (
                |shard| {
                    let channel = shard.channels.remove(&2).expect("a channel");
                    shard.channels.insert(SHARD, channel);
                },
                "a channel is empty, or leads to its own shard",
            ),
            (|shard| channel(shard).stored = 3, "more rows than records"),
            (
                |shard| channel(shard).records.swap(0, 1),
                "the order of their positions",
            ),
            (|shard| channel(shard).records[0].0 = (1, 0), "has not made"),
            (|shard| channel(shard).records[1].0 = (2, 1), "has not made"),
            (|shard| channel(shard).records[1].0 = (1, 3), "has not made"),
            (
                |shard| {
                    // As if the shard were in its second life.
                    shard.storage.incarnation = 2;
                    channel(shard).stored = 0;
                },
                "an earlier life has no row",
            ),
            (
                |shard| channel(shard).records[0].1 = vec![0x0A],
                "no record",
            ),
            (
                |shard| shard.storage.made.1 = 3,
                "more records count as committed",
            ),
            (
                |shard| channel(shard).bytes.1 += 1,
                "what a channel holds is counted wrong",
            ),
            (
                // The record with a row, counted as one without.
                |shard| channel(shard).bytes.0 += 1,
                "what a channel holds is counted wrong",
            ),
            (
                |shard| shard.memory.1 += 1,
                "the channels hold is counted wrong",
            ),
            (
                |shard| shard.channelled += 1,
                "the channels hold together is counted wrong",
            ),
        ];
        for (damage, what) in damages {
            let mut shard = with_channels();
            damage(&mut shard);
            let found = shard.check().expect_err(what);
            assert!(found.contains(what), "{found}: {what}");
        }
        let mut shard = with_channels();
        shard.recovering = true;
        shard.incoming = Some(Incoming {
            from: 3,
            bytes: Vec::new(),
            records: VecDeque::new(),
        });
        assert!(shard.check().is_err());
    }

    #[test]
    fn check_stored_finds_what_the_rows_of_a_channel_do_not_bear_out() {
        type Damage = fn(&mut Shard);
        let damages: [(Damage, &str); 9] = [
            // A record that counts as stored and has no row, and a row
            // of none.
            (
                |shard| shard.channels.get_mut(&2).expect("a channel").stored = 2,
                "outbox",
            ),
            (
                |shard| shard.channels.get_mut(&2).expect("a channel").stored = 0,
                "outbox",
            ),
            (|shard| drop(shard.channels.remove(&2)), "outbox"),
            (
                |shard| {
                    shard.channels.get_mut(&2).expect("a channel").records[0].1 =
                        channel::message(2, &[1, 0])
                },
                "outbox",
            ),
            // A mark that is not the one that is stored.
            (
                |shard| {
                    shard.storage.marks.insert(3, (1, 2));
                },
                "the mark of shard 3",
            ),
            (
                |shard| {
                    shard.storage.marks.insert(3, (0, 9));
                },
                "the mark of shard 3",
            ),
            (
                |shard| {
                    shard.storage.marks.insert(4, (1, 1));
                },
                "the mark of shard 4",
            ),
            (
                |shard| {
                    shard.storage.unwritten.insert(5);
                },
                "is to be written",
            ),
            // The format that is stored is another.
            (|shard| shard.storage.format = (1, 1), "the format"),
        ];
        for (damage, what) in damages {
            let mut shard = with_channels();
            damage(&mut shard);
            let found = shard.check_stored().expect_err(what);
            assert!(found.contains(what), "{found}: {what}");
        }
        // A mark that is behind its row is fine until the commit, and
        // one that is beyond what memory has is not.
        let mut shard = with_channels();
        shard.storage.marks.insert(3, (1, 5));
        shard.storage.unwritten.insert(3);
        assert_eq!(shard.check_stored(), Ok(()));
        shard.storage.marks.insert(3, (0, 5));
        let found = shard.check_stored().expect_err("a mark that went back");
        assert!(found.contains("stored beyond"), "{found}");
        // Rows of a channel under the format of a store without one:
        // in memory and in the row alike.
        let mut store = MemoryStore::new();
        let mut shard = channels_over(&store);
        shard.storage.format = (1, 1);
        store
            .put(rows::META, rows::FORMAT.as_bytes(), &rows::number(1))
            .expect("put");
        store.commit().expect("commit");
        let found = shard.check_stored().expect_err("the format of no channel");
        assert!(found.contains("not that of channels"), "{found}");
        // The format may be behind while a transaction is open, never
        // ahead.
        let mut shard = with_channels();
        shard.storage.format = (1, 2);
        assert!(shard.check_stored().is_err());
    }
}
