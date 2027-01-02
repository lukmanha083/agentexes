//! The interpreter (contract 04, contract 05 §1).
//!
//! A [`Process`] is one actor's sequential state: its arena, its frames and
//! their operand stacks. [`Process::run`] executes instructions until the
//! starting function returns, an exception is not caught, memory runs out,
//! or the budget of reductions is spent. In the last case calling `run`
//! again continues exactly where it stopped: a run can be cut anywhere,
//! even inside an instruction that walks a large term, and gives the same
//! result.
//!
//! The code is trusted to be validated (contract 04 §3). Operand types and
//! values are checked as each instruction runs and produce the errors the
//! contract names.
//!
//! When the terms of the current turn have grown enough, or an instruction
//! finds no room, the process collects them (module `gc`); the roots are
//! the slots and operand stacks of all frames. A collection is charged and
//! can be cut like everything else.
//!
//! The actor instructions of contract 04 §2.8 need a shard. A process run
//! by one ([`crate::shard::Shard`]) has `SELF`, `MAKE_REF`, `YIELD` and
//! `SPAWN`; the others, and all of them in a process run on its own with
//! [`Process::run`], give [`Outcome::Unsupported`].

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cmp::Ordering;

use ravm_format::instr::Opcode;
use ravm_format::rtf::Context;
use ravm_format::term::{Float, HASH_BYTES, Id};

use crate::arena::{Arena, BuildError, View};
use crate::atoms::{AtomTable, known};
use crate::budget::{Budget, Step};
use crate::code::{BASE, Function, LoadedModule, Op, Operands, Release};
use crate::gc::Collection;
use crate::host;
use crate::ops::{Compare, Copy};
use crate::rtf::{Decode, DecodeFailure, Encode, EncodeError};
use crate::shard::{Bond, Effect, Priority, Reason, Turn};
use crate::walk::{
    Bytes, CELLS_PER_REDUCTION, FromList, Length, MakeMap, MapEdit, MapFromList, MapToList, Search,
    WalkError,
};
use crate::word::Word;

mod persist;

pub use persist::{Persist, PersistError, Place, Restore, RestoreError, Restored};
pub(crate) use persist::{Settle, SettleError, named};

/// Words a frame is counted as, besides its slots and operand stack.
const FRAME_WORDS: usize = 4;
/// The least the young region grows to before it is collected unasked.
const MIN_YOUNG_WORDS: usize = 4096;
/// Words allocated for one reduction, beyond an instruction's own.
const WORDS_PER_REDUCTION: usize = 16;
/// What a host call costs besides its instruction (specification §9.3).
const HOST_REDUCTIONS: u64 = 4;
/// What an asynchronous host call costs besides its checks and the
/// encoding of its arguments: keeping the request until the turn
/// commits, and holding it until its reply.
const REQUEST_REDUCTIONS: u64 = 16;
/// Bytes a host call gives or takes for one reduction.
const HOST_BYTES_PER_REDUCTION: usize = 64;
/// What making an actor costs besides its arguments and its first frame:
/// its memory, its place in the shard, and taking both away when it ends
/// (specification §9.3).
const SPAWN_REDUCTIONS: u64 = 64;
/// What a message or an exit signal costs its sender besides encoding it:
/// keeping it until the turn commits and bringing it to its mailbox.
const SEND_REDUCTIONS: u64 = 10;
/// Words `SPAWN_MONITOR` leaves with the spawner: a reference, and the
/// pair of the child's Pid and it.
const MONITOR_PAIR_WORDS: usize = 6;
/// The most arguments a function takes, and so a spawn passes.
const MAX_ARGUMENTS: usize = 255;

/// The class of an exception (contract 05 §1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Something went wrong.
    Error,
    /// The actor is ending itself.
    Exit,
    /// A value thrown to a handler further out.
    Throw,
}

impl Class {
    /// The atom that names the class.
    #[must_use]
    pub fn atom(self) -> u32 {
        match self {
            Self::Error => known::ERROR,
            Self::Exit => known::EXIT,
            Self::Throw => known::THROW,
        }
    }

    fn from_atom(atom: u32) -> Option<Self> {
        match atom {
            known::ERROR => Some(Self::Error),
            known::EXIT => Some(Self::Exit),
            known::THROW => Some(Self::Throw),
            _ => None,
        }
    }
}

/// How long a receive waits (contract 05 §3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timeout {
    /// For ever.
    Infinity,
    /// This many milliseconds. With 0, not at all.
    After(u32),
}

/// What a process in front of a receive is given to go on with.
#[derive(Debug)]
enum Incoming {
    /// A message, as its RTF document.
    Message(Vec<u8>),
    Timeout,
}

/// Why [`Process::run`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The budget is spent. Run again to continue.
    Paused,
    /// The process ran `YIELD`: it gives up the rest of its slice. Run
    /// again to continue. Only from a process run by a shard.
    Yielded,
    /// The starting function returned this term.
    Returned(Word),
    /// An exception was not caught.
    Raised {
        /// Its class.
        class: Class,
        /// Its reason, a term of the process's arena.
        reason: Word,
    },
    /// The process reached `RECEIVE` or `RECEIVE_REF`, which ends its turn
    /// (contract 05 §2.1). It stays in front of the instruction until it is
    /// given a message or told that the timeout has passed. Only from a
    /// process run by a shard.
    Receive {
        /// For `RECEIVE_REF`, the reference a message must contain.
        reference: Option<Id>,
        /// How long the process waits.
        timeout: Timeout,
    },
    /// The memory limit was reached. Not an exception: no handler runs
    /// (contract 05 §1.4).
    HeapLimit,
    /// The process is in front of the call of a closure whose module the
    /// shard does not hold (contract 05 §10), which the process
    /// names. It stays in front of the instruction, in its turn. Run it
    /// again when the module is held or is said to be absent. Only from
    /// a process run by a shard.
    Wants,
    /// The process is in front of a call of introspection (contract 10
    /// §4), and says what it asks (`Process::asks`). It stays in
    /// front of the instruction, in its turn. Run it again when it was
    /// answered. Only from a process run by a shard.
    Asks,
    /// The next instruction is one this interpreter does not run yet. The
    /// process stays in front of it.
    Unsupported(Opcode),
    /// The process is not in a state that validated code can produce. A
    /// defect in the runtime or in how it was used, never in bytecode.
    Fault(&'static str),
}

/// Why a process could not be started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    /// The process has already been started.
    #[error("already started")]
    Started,
    /// The release has no such module or the module no such function.
    #[error("undef")]
    Undefined,
    /// The number of arguments is not the function's arity, or an argument
    /// is not a term of the process's arena.
    #[error("badarg")]
    BadArg,
    /// The first frame does not fit the memory limit.
    #[error("heap_limit")]
    HeapLimit,
}

/// Why an instruction did not complete.
enum Stop {
    Raise(Class, Word),
    HeapLimit,
    Unsupported(Opcode),
    Fault(&'static str),
    /// The budget ran out inside the instruction; its progress is kept.
    Paused,
    /// A module is not held ([`Process::wants`]): the instruction has
    /// done nothing, and runs again.
    Wants,
    /// The shard is asked what an actor or itself is
    /// (`Process::asks`): the instruction runs again with the answer.
    Asks,
}

/// Where to go after an instruction.
enum Next {
    Advance,
    Goto(u32),
    /// The instruction has set the position itself.
    Stay,
    /// To the next instruction, and out of the slice.
    Yield,
    /// The turn ends at a receive; the process stays in front of it.
    Receive(Option<Id>, Timeout),
}

/// Why there is no serial: the counter is at its end, which the actor is
/// told; or the store failed, and then the actor runs no further.
fn refused(turn: &Turn) -> Stop {
    if turn.serials.has_stopped() {
        Stop::Paused
    } else {
        error(known::SYSTEM_LIMIT)
    }
}

fn error(reason: u32) -> Stop {
    Stop::Raise(Class::Error, Word::atom(reason))
}

fn built(error: BuildError) -> Stop {
    match error {
        BuildError::HeapLimit => Stop::HeapLimit,
        BuildError::SystemLimit => self::error(known::SYSTEM_LIMIT),
        BuildError::BadArg => self::error(known::BADARG),
        BuildError::AtomLimit => Stop::Fault("an instruction added an atom"),
    }
}

fn walked(error: WalkError) -> Stop {
    match error {
        WalkError::BadArg => self::error(known::BADARG),
        WalkError::SystemLimit => self::error(known::SYSTEM_LIMIT),
        WalkError::HeapLimit => Stop::HeapLimit,
        WalkError::Corrupt => Stop::Fault("an operand is not a term"),
    }
}

const OPERANDS: Stop = Stop::Fault("an instruction has the wrong operands");
const UNDERFLOW: Stop = Stop::Fault("the operand stack is too short");

fn boolean(value: bool) -> Word {
    Word::atom(if value { known::TRUE } else { known::FALSE })
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    module: usize,
    function: u32,
    /// Position of the instruction being run or, in a frame that has made
    /// a call, of that call.
    pc: usize,
    /// Where this frame's slots begin in the stack. Its operand stack
    /// follows its slots.
    base: usize,
    /// Words reserved for this frame and all frames under it: for each its
    /// slots and its `max_stack`. A frame that has made a call keeps its
    /// whole reservation, because it will use it again after the return.
    extent: usize,
}

/// An instruction that walks a term and has not finished.
#[derive(Debug)]
enum Walk {
    Compare(Compare),
    Copy(Copy),
    Length(Length),
    Search(Search),
    MapEdit(MapEdit),
    MakeMap(MakeMap),
    MapFromList(Box<MapFromList>),
    MapToList(MapToList),
    Bytes(Bytes),
    FromList(FromList),
    Spawn(Box<Spawning>),
    Send(Box<Sending>),
    Take(Box<Decode>),
    Request(Box<Requesting>),
}

/// An asynchronous `HOST_CALL` whose arguments are being encoded, one
/// after the other.
#[derive(Debug)]
struct Requesting {
    /// The argument that is being encoded, after those before it.
    encode: Option<Encode>,
    /// The arguments that are encoded, while none is under way.
    encoded: Vec<u8>,
    /// How many arguments after the capability are encoded or under way.
    begun: usize,
    checked: host::Checked,
    /// The name of the resource, as it was when the instruction began.
    name: alloc::string::String,
}

/// A `SEND` whose message is being encoded.
#[derive(Debug)]
struct Sending {
    encode: Encode,
    /// The destination, as it was when the instruction began.
    to: Id,
    /// The reference a `RECEIVE_REF` finds the message by, if it has one.
    key: Option<Id>,
    /// Whether it is the reason of an `EXIT_SIGNAL` and not a message.
    signal: bool,
}

/// A `SPAWN` whose arguments are being copied to the child, one by one.
#[derive(Debug)]
struct Spawning {
    child: Process,
    /// What is left of the argument list, in the spawner's memory.
    rest: Word,
    /// The argument being copied, if a copy was cut.
    copy: Option<Copy>,
    /// The arguments copied so far, in the child's memory.
    copied: Vec<Word>,
    module: usize,
    function: u32,
    priority: Priority,
    durable: bool,
    /// The child's first frame has been entered and paid for.
    started: bool,
    /// The storing of a durable child that has begun (contract 06 §4.5).
    settle: Option<Settle>,
}

/// The operation an instruction was cut in, or a new one.
macro_rules! resume {
    ($self:ident, $variant:ident, $new:expr) => {
        match $self.walk.take() {
            Some(Walk::$variant(walk)) => walk,
            _ => $new,
        }
    };
}

/// The result of an operation, or out of the instruction with the
/// operation kept for the next slice.
macro_rules! done {
    ($self:ident, $variant:ident, $walk:ident, $step:expr) => {
        match $step.map_err(walked)? {
            Step::Done(result) => result,
            Step::Paused => {
                $self.walk = Some(Walk::$variant($walk));
                return Err(Stop::Paused);
            }
        }
    };
}

/// One actor's sequential state.
///
/// Not `Clone`: a frame's stack space is reserved when the frame is
/// entered, and a copy would not have it.
#[derive(Debug)]
pub struct Process {
    arena: Arena,
    /// Words the arena and the frames may hold together.
    limit: usize,
    /// Slots and operand stacks of all frames, oldest first.
    stack: Vec<Word>,
    frames: Vec<Frame>,
    /// An exception looking for its handler.
    raising: Option<(Class, Word)>,
    walk: Option<Walk>,
    incoming: Option<Incoming>,
    /// What the receive the process stands in front of waits for, from the
    /// run that reached it until it is given what it takes.
    waiting: Option<(Option<Id>, Timeout)>,
    scratch: Vec<Word>,
    finished: Option<Outcome>,
    /// The identity of the module it waits for ([`Outcome::Wants`]).
    wants: Option<Box<[u8; HASH_BYTES]>>,
    /// What it asks of its shard ([`Outcome::Asks`]), and what it was
    /// answered, until the instruction has made its result of it.
    asks: Option<host::Ask>,
    told: Option<host::Told>,
    /// Where the current turn's terms begin. A collection leaves the words
    /// below it as they are.
    floor: usize,
    collection: Option<Collection>,
    /// The arena size at which a collection begins unasked.
    collect_at: usize,
    collect_requested: bool,
    /// A collection has finished and no instruction has completed since:
    /// collecting again would free nothing.
    collected: bool,
    collections: u64,
    /// The release its external calls and its spawns are resolved
    /// through (specification §11).
    binding: u32,
    /// The release it was bound to at its last commit: `REBIND` goes to
    /// none below it (contract 05 §10.1).
    bound: u32,
}

impl Process {
    /// A process of shard `shard` whose terms and frames may hold `limit`
    /// words together.
    #[must_use]
    pub fn new(shard: u32, limit: usize) -> Self {
        Self {
            arena: Arena::new(shard, limit),
            limit,
            stack: Vec::new(),
            frames: Vec::new(),
            raising: None,
            walk: None,
            incoming: None,
            waiting: None,
            scratch: Vec::new(),
            finished: None,
            wants: None,
            asks: None,
            told: None,
            floor: 0,
            collection: None,
            collect_at: MIN_YOUNG_WORDS,
            collect_requested: false,
            collected: false,
            collections: 0,
            binding: BASE,
            bound: BASE,
        }
    }

    /// The release the process is bound to.
    #[must_use]
    pub fn binding(&self) -> u32 {
        self.binding
    }

    /// Binds the process to `release`: its external calls and its spawns
    /// are resolved through it from now on.
    pub fn bind(&mut self, release: u32) {
        self.binding = release;
        self.bound = release;
    }

    /// The release it was bound to at its last commit.
    #[must_use]
    pub fn bound(&self) -> u32 {
        self.bound
    }

    /// Its turn is committed: the release it is bound to is the one it
    /// goes below no more.
    pub(crate) fn settle(&mut self) {
        self.bound = self.binding;
    }

    /// The process's terms.
    #[must_use]
    pub fn arena(&self) -> &Arena {
        &self.arena
    }

    /// The process's terms, for building the arguments before
    /// [`Process::start`]. Nothing may be built here while the process is
    /// running.
    pub fn arena_mut(&mut self) -> &mut Arena {
        &mut self.arena
    }

    /// Begins a turn: the terms the process has now become the region that
    /// collections leave untouched until the next call (specification
    /// §7.4). `false`, and nothing changes, while a collection is cut or an
    /// instruction is: it may have an object half built, which must not be
    /// divided between two regions.
    pub fn begin_turn(&mut self) -> bool {
        if self.collection.is_some() || self.walk.is_some() {
            return false;
        }
        self.floor = self.arena.used();
        self.collect_at = self.floor.saturating_add(MIN_YOUNG_WORDS);
        true
    }

    /// Gives a process that is in front of a receive the message it takes,
    /// as its RTF document. The next run decodes it.
    pub(crate) fn deliver(&mut self, message: Vec<u8>) {
        self.incoming = Some(Incoming::Message(message));
    }

    /// Tells a process that is in front of a receive that its timeout has
    /// passed. The next run continues at the timeout target.
    pub(crate) fn time_out(&mut self) {
        self.incoming = Some(Incoming::Timeout);
    }

    /// Where the current turn's terms begin in the arena.
    #[must_use]
    pub fn floor(&self) -> usize {
        self.floor
    }

    /// Asks for a collection before the next instruction begins. Without
    /// being asked, the process collects when the terms of the turn have
    /// grown to twice what the last collection left (and at least 4,096
    /// words), and when an instruction finds no room.
    pub fn request_collection(&mut self) {
        self.collect_requested = true;
    }

    /// Whether a collection was asked for and has not been done.
    #[must_use]
    pub fn collection_requested(&self) -> bool {
        self.collect_requested
    }

    /// The words the process holds: its terms and their marks, its
    /// frames as they are reserved, and the room a collection in
    /// progress took. A count of words in use and not of what was
    /// allocated, so it is the same on every platform.
    #[must_use]
    pub fn held_words(&self) -> usize {
        let used = self.arena.used();
        let frames = self.frames.last().map_or(0, |frame| {
            frame
                .extent
                .saturating_add(self.frames.len().saturating_mul(FRAME_WORDS))
        });
        used.saturating_add(used.div_ceil(64))
            .saturating_add(frames)
            .saturating_add(self.collection.as_ref().map_or(0, Collection::reserved))
    }

    /// The words of a child that a `SPAWN` cut short is still making, at
    /// eight bytes: they count for the shard's budget with the spawner
    /// (specification §7.6).
    pub(crate) fn spawning_bytes(&self) -> u64 {
        match &self.walk {
            Some(Walk::Spawn(spawning)) => u64::try_from(spawning.child.held_words())
                .unwrap_or(u64::MAX)
                .saturating_mul(8),
            _ => 0,
        }
    }

    /// What a child that is not yet born counts for the shard's budget
    /// (specification §7.6): its words, at eight bytes, and its stored
    /// state.
    pub(crate) fn born_bytes(&self, state: &[u8]) -> u64 {
        u64::try_from(self.held_words())
            .unwrap_or(u64::MAX)
            .saturating_mul(8)
            .saturating_add(u64::try_from(state.len()).unwrap_or(u64::MAX))
    }

    /// How many collections have finished.
    #[must_use]
    pub fn collections(&self) -> u64 {
        self.collections
    }

    /// How many frames there are.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    /// Words held by the slots and operand stacks of all frames.
    #[must_use]
    pub fn stack_words(&self) -> usize {
        self.stack.len()
    }

    /// Makes the process ready to run function `function` of module
    /// `module` of `release` with `arguments`, which are terms of this
    /// process's arena.
    pub fn start(
        &mut self,
        release: &Release,
        module: usize,
        function: u32,
        arguments: &[Word],
    ) -> Result<(), StartError> {
        if !self.frames.is_empty() || self.finished.is_some() {
            return Err(StartError::Started);
        }
        let code = release
            .module(module)
            .and_then(|m| m.code(function))
            .ok_or(StartError::Undefined)?;
        let valid = |word: &Word| !matches!(self.arena.view(*word), View::Invalid);
        if code.arity != arguments.len() || !arguments.iter().all(valid) {
            return Err(StartError::BadArg);
        }
        self.stack
            .try_reserve(arguments.len())
            .map_err(|_| StartError::HeapLimit)?;
        self.stack.extend_from_slice(arguments);
        match self.enter(release, module, function, arguments.len(), false) {
            Ok(_) => Ok(()),
            Err(_) => {
                self.stack.clear();
                Err(StartError::HeapLimit)
            }
        }
    }

    /// The identity of the module it waits for, in front of the call
    /// of a closure of it (contract 05 §10).
    pub(crate) fn wants(&self) -> Option<&[u8; HASH_BYTES]> {
        self.wants.as_deref()
    }

    /// What it asks of its shard, in front of a call of introspection
    /// (contract 10 §4).
    pub(crate) fn asks(&self) -> Option<host::Ask> {
        self.asks
    }

    /// The answer to what it asks: its instruction runs again with it.
    pub(crate) fn tell(&mut self, told: host::Told) {
        self.asks = None;
        self.told = Some(told);
    }

    /// For a test: it waits for the module of `hash`.
    #[cfg(test)]
    pub(crate) fn wanting(&mut self, hash: [u8; HASH_BYTES]) {
        self.wants = Some(Box::new(hash));
    }

    /// It waits for no module any more.
    pub(crate) fn roused(&mut self) {
        self.wants = None;
    }

    /// The modules its frames stand in, as the release has them.
    pub(crate) fn standing(&self) -> impl Iterator<Item = usize> + '_ {
        self.frames.iter().map(|frame| frame.module)
    }

    /// Runs until the process finishes or `budget` is spent. `release` and
    /// `atoms` must be the same on every call.
    pub fn run(&mut self, release: &Release, atoms: &AtomTable, budget: &mut Budget) -> Outcome {
        self.run_with(release, atoms, budget, None)
    }

    /// [`Process::run`] for an actor of a shard: `turn` is what the actor
    /// instructions act on.
    pub(crate) fn run_in(
        &mut self,
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
        turn: &mut Turn<'_>,
    ) -> Outcome {
        self.run_with(release, atoms, budget, Some(turn))
    }

    fn run_with(
        &mut self,
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
        mut turn: Option<&mut Turn<'_>>,
    ) -> Outcome {
        loop {
            if let Some(outcome) = self.finished {
                return outcome;
            }
            if let Some(collection) = &mut self.collection {
                match collection.run(&mut self.arena, &mut self.stack, budget) {
                    Ok(Step::Paused) => return Outcome::Paused,
                    Ok(Step::Done(live)) => {
                        self.collection = None;
                        self.collections += 1;
                        self.collected = true;
                        let young = live.saturating_mul(2).max(MIN_YOUNG_WORDS);
                        self.collect_at = self.floor.saturating_add(young);
                    }
                    Err(_) => {
                        return self.finish(Outcome::Fault("a root or a live word is not a term"));
                    }
                }
                continue;
            }
            if budget.is_spent() {
                return Outcome::Paused;
            }
            // Collections begin between instructions only, and not while an
            // exception looks for its handler: then the stack holds every
            // term the process can still reach.
            // A request made when nothing has run since the last collection
            // is met already.
            if self.collected {
                self.collect_requested = false;
            }
            if (self.collect_requested || self.arena.used() >= self.collect_at)
                && self.walk.is_none()
                && self.raising.is_none()
            {
                self.collect_requested = false;
                match Collection::new(&self.arena, self.floor) {
                    Ok(collection) => {
                        self.collection = Some(collection);
                        continue;
                    }
                    // No memory for the copies now: go on until an
                    // instruction needs the room.
                    Err(_) => self.collect_at = usize::MAX,
                }
            }
            // An instruction that was cut while walking a term has paid for
            // itself already; what is left to pay is the walk, which charges
            // as it goes. Charging again here would leave a walk nothing in
            // a budget of one reduction, and it would never end.
            // Nor is one that runs again with the answer of its shard.
            if self.walk.is_none() && self.told.is_none() {
                budget.charge(1);
            }
            if let Some((class, reason)) = self.raising {
                self.unwind(release, class, reason);
                continue;
            }
            let Some(frame) = self.frames.last().copied() else {
                return Outcome::Fault("the process was not started");
            };
            let fetched = release.module(frame.module).and_then(|module| {
                let op = module.code(frame.function)?.ops.get(frame.pc)?;
                Some((module, op))
            });
            let Some((module, op)) = fetched else {
                return self.finish(Outcome::Fault("no instruction at the current position"));
            };
            let next = self.exec(release, atoms, budget, module, op, turn.as_deref_mut());
            if next.is_ok() {
                self.collected = false;
            }
            // A call is class A: it also pays for the frame it made.
            if next.is_ok()
                && matches!(
                    op.opcode,
                    Opcode::Call | Opcode::CallExt | Opcode::CallClosure
                )
            {
                let words = self
                    .frames
                    .last()
                    .map_or(0, |frame| frame.extent - self.under(true));
                budget.charge(u64::try_from(words / WORDS_PER_REDUCTION).unwrap_or(u64::MAX));
            }
            match next {
                Ok(Next::Advance) => {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pc += 1;
                    }
                }
                Ok(Next::Goto(target)) => {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pc = usize::try_from(target).unwrap_or(usize::MAX);
                    }
                }
                Ok(Next::Stay) => {}
                Ok(Next::Receive(reference, timeout)) => {
                    self.waiting = Some((reference, timeout));
                    return Outcome::Receive { reference, timeout };
                }
                Ok(Next::Yield) => {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pc += 1;
                    }
                    return Outcome::Yielded;
                }
                Err(Stop::Paused) => return Outcome::Paused,
                Err(Stop::Wants) => return Outcome::Wants,
                Err(Stop::Asks) => return Outcome::Asks,
                Err(Stop::Raise(class, reason)) => {
                    self.walk = None;
                    // An answer of the shard is of the instruction that
                    // asked, and of no other.
                    self.told = None;
                    self.raising = Some((class, reason));
                }
                Err(Stop::Unsupported(opcode)) => return Outcome::Unsupported(opcode),
                Err(Stop::HeapLimit) => {
                    // An instruction that finds no room has changed nothing
                    // a term can see, and runs again from its beginning
                    // after a collection. If that was just done, there is
                    // no room to be had.
                    let collection = if self.collected {
                        None
                    } else {
                        Collection::new(&self.arena, self.floor).ok()
                    };
                    let Some(collection) = collection else {
                        return self.finish(Outcome::HeapLimit);
                    };
                    self.walk = None;
                    self.collection = Some(collection);
                }
                Err(Stop::Fault(what)) => return self.finish(Outcome::Fault(what)),
            }
        }
    }

    fn finish(&mut self, outcome: Outcome) -> Outcome {
        self.walk = None;
        self.finished = Some(outcome);
        outcome
    }

    /// One step of looking for a handler (contract 05 §1.2): the current
    /// frame either has one, or is removed.
    fn unwind(&mut self, release: &Release, class: Class, reason: Word) {
        // Operands and frames are about to go, and what only they referred
        // to with them: a collection may free something again.
        self.collected = false;
        let Some(frame) = self.frames.last_mut() else {
            self.raising = None;
            self.finished = Some(Outcome::Raised { class, reason });
            return;
        };
        let Some(code) = release
            .module(frame.module)
            .and_then(|m| m.code(frame.function))
        else {
            self.finish(Outcome::Fault("a frame has no function"));
            return;
        };
        // In table order the first handler that covers the position is the
        // innermost.
        let handler = code
            .handlers
            .iter()
            .find(|handler| (handler.start..handler.end).contains(&frame.pc));
        match handler {
            Some(handler) => {
                frame.pc = handler.target;
                // The operand stack is emptied; the slots keep their values.
                self.stack.truncate(frame.base + code.arity + code.locals);
                self.stack
                    .extend_from_slice(&[Word::atom(class.atom()), reason]);
                self.raising = None;
            }
            None => {
                let base = frame.base;
                self.frames.pop();
                self.stack.truncate(base);
                self.fit();
                if self.frames.is_empty() {
                    self.raising = None;
                    self.finished = Some(Outcome::Raised { class, reason });
                }
            }
        }
    }

    /// Words reserved by the frames under a frame about to be entered: under
    /// the current frame for a tail call, which replaces it, and including
    /// the current frame otherwise.
    fn under(&self, tail: bool) -> usize {
        let under = self.frames.len().checked_sub(usize::from(tail));
        under
            .and_then(|count| count.checked_sub(1))
            .map_or(0, |index| self.frames[index].extent)
    }

    /// Gives the arena what the frames leave of the limit.
    fn fit(&mut self) {
        let reserved = self.frames.last().map_or(0, |frame| {
            frame
                .extent
                .saturating_add(self.frames.len().saturating_mul(FRAME_WORDS))
        });
        self.arena.set_limit(self.limit.saturating_sub(reserved));
    }

    /// The reservation through a frame for `code` entered above `under`
    /// words, if it fits the limit with `frames` frames in all.
    fn room(&self, under: usize, code: &Function, frames: usize) -> Result<usize, Stop> {
        let extent = under
            .checked_add(code.arity)
            .and_then(|extent| extent.checked_add(code.locals))
            .and_then(|extent| extent.checked_add(code.max_stack));
        let total = extent
            .and_then(|extent| extent.checked_add(frames.checked_mul(FRAME_WORDS)?))
            .and_then(|total| total.checked_add(self.arena.used()));
        match (extent, total) {
            (Some(extent), Some(total)) if total <= self.limit => Ok(extent),
            _ => Err(Stop::HeapLimit),
        }
    }

    /// Begins running a function whose `arguments` arguments are on top of
    /// the stack: in a new frame, or for a tail call in place of the
    /// current one.
    fn enter(
        &mut self,
        release: &Release,
        module: usize,
        function: u32,
        arguments: usize,
        tail: bool,
    ) -> Result<Next, Stop> {
        let code = release
            .module(module)
            .and_then(|m| m.code(function))
            .ok_or(Stop::Fault("a call names no function"))?;
        if code.arity != arguments {
            return Err(Stop::Fault("a call has the wrong number of arguments"));
        }
        let top = self.stack.len().checked_sub(arguments).ok_or(UNDERFLOW)?;
        let replaced = if tail {
            self.frames.last().copied()
        } else {
            None
        };
        let base = replaced.map_or(top, |frame| frame.base);
        let frames = self.frames.len() + usize::from(replaced.is_none());
        let extent = self.room(self.under(replaced.is_some()), code, frames)?;
        self.stack
            .try_reserve(code.locals + code.max_stack)
            .map_err(|_| Stop::HeapLimit)?;
        self.frames.try_reserve(1).map_err(|_| Stop::HeapLimit)?;
        if replaced.is_some() {
            // The arguments move down over the frame they replace, so a
            // loop written as a tail call does not grow the stack.
            self.stack.copy_within(top.., base);
            self.stack.truncate(base + arguments);
            self.frames.pop();
        }
        self.stack.resize(base + arguments + code.locals, Word::NIL);
        self.frames.push(Frame {
            module,
            function,
            pc: 0,
            base,
            extent,
        });
        self.fit();
        Ok(Next::Stay)
    }

    /// The `count` topmost terms of the operand stack, the top one last.
    fn top(&self, count: usize) -> Result<&[Word], Stop> {
        self.stack
            .len()
            .checked_sub(count)
            .and_then(|start| self.stack.get(start..))
            .ok_or(UNDERFLOW)
    }

    fn one(&self) -> Result<Word, Stop> {
        self.stack.last().copied().ok_or(UNDERFLOW)
    }

    fn two(&self) -> Result<(Word, Word), Stop> {
        match self.top(2)? {
            [a, b] => Ok((*a, *b)),
            _ => Err(UNDERFLOW),
        }
    }

    fn three(&self) -> Result<(Word, Word, Word), Stop> {
        match self.top(3)? {
            [a, b, c] => Ok((*a, *b, *c)),
            _ => Err(UNDERFLOW),
        }
    }

    /// Replaces the `count` topmost terms with `word`. Operands stay on the
    /// stack until the result exists, so that an instruction can be run
    /// again from the beginning.
    fn replace(&mut self, count: usize, word: Word) -> Result<Next, Stop> {
        let start = self.stack.len().checked_sub(count).ok_or(UNDERFLOW)?;
        self.stack.truncate(start);
        self.stack.push(word);
        Ok(Next::Advance)
    }

    fn push(&mut self, word: Word) -> Result<Next, Stop> {
        self.stack.push(word);
        Ok(Next::Advance)
    }

    fn pop(&mut self) -> Result<Word, Stop> {
        self.stack.pop().ok_or(UNDERFLOW)
    }

    fn integer(&self, word: Word) -> Option<i64> {
        match self.arena.view(word) {
            View::Integer(value) => Some(value),
            _ => None,
        }
    }

    /// A float result: NaN and infinity raise, −0.0 becomes +0.0
    /// (contract 01 §1.1).
    fn float(&mut self, value: f64) -> Result<Word, Stop> {
        let value = if value == 0.0 { 0.0 } else { value };
        let float = Float::new(value).ok_or(error(known::BADARITH))?;
        self.arena.float(float).map_err(built)
    }

    /// The slot `slot` of the current frame, as a position in the stack.
    fn slot(&self, slot: u32) -> Result<usize, Stop> {
        let frame = self.frames.last().ok_or(Stop::Fault("no frame"))?;
        usize::try_from(slot)
            .ok()
            .and_then(|slot| frame.base.checked_add(slot))
            .filter(|index| *index < self.stack.len())
            .ok_or(Stop::Fault("a slot outside the frame"))
    }

    fn exec(
        &mut self,
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
        module: &LoadedModule,
        op: &Op,
        turn: Option<&mut Turn<'_>>,
    ) -> Result<Next, Stop> {
        use Opcode as O;
        let opcode = op.opcode;
        let one = || match op.operands {
            Operands::One(value) => Ok(value),
            _ => Err(OPERANDS),
        };
        let two = || match op.operands {
            Operands::Two(first, second) => Ok((first, second)),
            _ => Err(OPERANDS),
        };
        let count = |value: u32| usize::try_from(value).map_err(|_| OPERANDS);
        let allocated = |budget: &mut Budget, words: usize| {
            budget.charge(u64::try_from(words / WORDS_PER_REDUCTION).unwrap_or(u64::MAX));
        };
        match opcode {
            // Stack and locals.
            O::Nil => self.push(Word::NIL),
            O::Int => {
                let Operands::Int(value) = op.operands else {
                    return Err(OPERANDS);
                };
                let word = self.arena.integer(value).map_err(built)?;
                self.push(word)
            }
            O::Atom => self.push(Word::atom(one()?)),
            O::Const => self.exec_walking(atoms, budget, op, module),
            O::Dup => self.push(self.one()?),
            O::Pop => self.pop().map(|_| Next::Advance),
            O::Swap => {
                let length = self.stack.len();
                if length < 2 {
                    return Err(UNDERFLOW);
                }
                self.stack.swap(length - 1, length - 2);
                Ok(Next::Advance)
            }
            O::LoadLocal => {
                let index = self.slot(one()?)?;
                self.push(self.stack[index])
            }
            O::StoreLocal => {
                let index = self.slot(one()?)?;
                self.stack[index] = self.pop()?;
                Ok(Next::Advance)
            }

            // Arithmetic.
            O::Add | O::Sub | O::Mul | O::Div => {
                let (a, b) = self.two()?;
                let result = match (self.arena.view(a), self.arena.view(b)) {
                    (View::Integer(x), View::Integer(y)) => {
                        let value = match opcode {
                            O::Add => x.checked_add(y),
                            O::Sub => x.checked_sub(y),
                            O::Mul => x.checked_mul(y),
                            // None for a zero divisor and for −2⁶³ ÷ −1.
                            _ => x.checked_div(y),
                        };
                        let value = value.ok_or(error(known::BADARITH))?;
                        self.arena.integer(value).map_err(built)?
                    }
                    (View::Float(x), View::Float(y)) => {
                        let (x, y) = (x.get(), y.get());
                        let value = match opcode {
                            O::Add => x + y,
                            O::Sub => x - y,
                            O::Mul => x * y,
                            _ if y == 0.0 => return Err(error(known::BADARITH)),
                            _ => x / y,
                        };
                        self.float(value)?
                    }
                    // Including an Integer with a Float: no conversion.
                    _ => return Err(error(known::BADARITH)),
                };
                self.replace(2, result)
            }
            O::Rem | O::Band | O::Bor | O::Bxor | O::Bsl | O::Bsr => {
                let (a, b) = self.two()?;
                let (Some(x), Some(y)) = (self.integer(a), self.integer(b)) else {
                    return Err(error(known::BADARITH));
                };
                let shift = u32::try_from(y).ok().filter(|shift| *shift < 64);
                let value = match opcode {
                    // The sign of the dividend; −2⁶³ rem −1 is 0.
                    O::Rem if y == 0 => None,
                    O::Rem => Some(x.wrapping_rem(y)),
                    O::Band => Some(x & y),
                    O::Bor => Some(x | y),
                    O::Bxor => Some(x ^ y),
                    O::Bsl => shift.and_then(|shift| i64::try_from(i128::from(x) << shift).ok()),
                    _ => shift.map(|shift| x >> shift),
                };
                let value = value.ok_or(error(known::BADARITH))?;
                let word = self.arena.integer(value).map_err(built)?;
                self.replace(2, word)
            }
            O::Neg => {
                let result = match self.arena.view(self.one()?) {
                    View::Integer(x) => {
                        let value = x.checked_neg().ok_or(error(known::BADARITH))?;
                        self.arena.integer(value).map_err(built)?
                    }
                    View::Float(x) => self.float(-x.get())?,
                    _ => return Err(error(known::BADARITH)),
                };
                self.replace(1, result)
            }
            O::Bnot => {
                let x = self.integer(self.one()?).ok_or(error(known::BADARITH))?;
                let word = self.arena.integer(!x).map_err(built)?;
                self.replace(1, word)
            }
            O::IntToFloat => {
                let x = self.integer(self.one()?).ok_or(error(known::BADARITH))?;
                // Rounds to the nearest float, ties to even.
                let word = self.float(x as f64)?;
                self.replace(1, word)
            }
            O::FloatToInt => {
                const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
                let View::Float(x) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARITH));
                };
                // Near ±2⁶³ floats are whole numbers, so testing the value
                // itself tests its truncation.
                let x = x.get();
                if !(-TWO_POW_63..TWO_POW_63).contains(&x) {
                    return Err(error(known::BADARITH));
                }
                // In range, so the conversion rounds toward zero exactly.
                let word = self.arena.integer(x as i64).map_err(built)?;
                self.replace(1, word)
            }

            // Comparison.
            O::Eq | O::Ne | O::Lt | O::Le | O::Gt | O::Ge => {
                let (a, b) = self.two()?;
                // Two integers, the common case, need no walk. The charge
                // is the one step the walk would have made.
                let quick = match (self.walk.is_none(), a.small(), b.small()) {
                    (true, Some(x), Some(y)) => Some(x.cmp(&y)),
                    _ => None,
                };
                let order = if let Some(order) = quick {
                    budget.charge(1);
                    order
                } else {
                    self.compare(a, b, atoms, budget)?
                };
                let holds = match opcode {
                    O::Eq => order == Ordering::Equal,
                    O::Ne => order != Ordering::Equal,
                    O::Lt => order == Ordering::Less,
                    O::Le => order != Ordering::Greater,
                    O::Gt => order == Ordering::Greater,
                    _ => order != Ordering::Less,
                };
                self.replace(2, boolean(holds))
            }
            O::Not => match self.arena.view(self.one()?) {
                View::Atom(known::TRUE) => self.replace(1, boolean(false)),
                View::Atom(known::FALSE) => self.replace(1, boolean(true)),
                _ => Err(error(known::BADARG)),
            },

            // Construction.
            O::MakeTuple => {
                let size = count(one()?)?;
                let start = self.stack.len().checked_sub(size).ok_or(UNDERFLOW)?;
                let tuple = self.arena.tuple(&self.stack[start..]).map_err(built)?;
                allocated(budget, size);
                self.replace(size, tuple)
            }
            O::Cons => {
                let (head, tail) = self.two()?;
                let list = self.arena.cons(head, tail).map_err(built)?;
                self.replace(2, list)
            }
            O::SetElement => {
                let index = count(one()?)?;
                let (tuple, value) = self.two()?;
                let View::Tuple(elements) = self.arena.view(tuple) else {
                    return Err(error(known::BADARG));
                };
                if index >= elements.len() {
                    return Err(error(known::BADARG));
                }
                self.scratch.clear();
                self.scratch
                    .try_reserve(elements.len())
                    .map_err(|_| Stop::HeapLimit)?;
                self.scratch.extend_from_slice(elements);
                self.scratch[index] = value;
                let tuple = self.arena.tuple(&self.scratch).map_err(built)?;
                allocated(budget, self.scratch.len());
                self.replace(2, tuple)
            }
            O::MakeClosure => {
                let (function, captured) = two()?;
                let captured = count(captured)?;
                let start = self.stack.len().checked_sub(captured).ok_or(UNDERFLOW)?;
                let closure = self
                    .arena
                    .closure(module.hash(), function, &self.stack[start..])
                    .map_err(built)?;
                allocated(budget, captured);
                self.replace(captured, closure)
            }
            O::AtomToBinary => {
                let View::Atom(atom) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARG));
                };
                let name = atoms.name(atom).ok_or(Stop::Fault("an atom has no name"))?;
                let binary = self.arena.binary(name.as_bytes()).map_err(built)?;
                allocated(budget, name.len() / 8);
                self.replace(1, binary)
            }

            // Access.
            O::Size => {
                let size = match self.arena.view(self.one()?) {
                    View::Tuple(elements) => elements.len(),
                    View::Map(map) => map.keys.len(),
                    View::Binary(binary) => binary.len(),
                    _ => return Err(error(known::BADARG)),
                };
                let size = i64::try_from(size).map_err(|_| Stop::Fault("a size beyond i64"))?;
                let word = self.arena.integer(size).map_err(built)?;
                self.replace(1, word)
            }
            O::GetElement => {
                let index = count(one()?)?;
                let View::Tuple(elements) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARG));
                };
                let element = *elements.get(index).ok_or(error(known::BADARG))?;
                self.replace(1, element)
            }
            O::Element => {
                let (tuple, index) = self.two()?;
                let View::Tuple(elements) = self.arena.view(tuple) else {
                    return Err(error(known::BADARG));
                };
                let element = self
                    .integer(index)
                    .and_then(|index| elements.get(usize::try_from(index).ok()?))
                    .ok_or(error(known::BADARG))?;
                self.replace(2, *element)
            }
            O::Head | O::Tail => {
                // Nil is not a List.
                let View::List { head, tail } = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARG));
                };
                self.replace(1, if opcode == O::Head { head } else { tail })
            }
            O::BinaryAt => {
                let (binary, index) = self.two()?;
                let View::Binary(bytes) = self.arena.view(binary) else {
                    return Err(error(known::BADARG));
                };
                let byte = self
                    .integer(index)
                    .and_then(|index| bytes.get(usize::try_from(index).ok()?))
                    .ok_or(error(known::BADARG))?;
                let word = self.arena.integer(i64::from(byte)).map_err(built)?;
                self.replace(2, word)
            }

            // Type tests: pop one term; continue if the test holds, go to
            // the label if not.
            O::IsInt
            | O::IsFloat
            | O::IsAtom
            | O::IsNil
            | O::IsList
            | O::IsTuple
            | O::IsMap
            | O::IsBinary
            | O::IsPid
            | O::IsRef
            | O::IsClosure
            | O::IsCap => {
                let label = one()?;
                let term = self.pop()?;
                let view = self.arena.view(term);
                let holds = match opcode {
                    O::IsInt => matches!(view, View::Integer(_)),
                    O::IsFloat => matches!(view, View::Float(_)),
                    O::IsAtom => matches!(view, View::Atom(_)),
                    O::IsNil => matches!(view, View::Nil),
                    O::IsList => matches!(view, View::List { .. }),
                    O::IsTuple => matches!(view, View::Tuple(_)),
                    O::IsMap => matches!(view, View::Map(_)),
                    O::IsBinary => matches!(view, View::Binary(_)),
                    O::IsPid => matches!(view, View::Pid(_)),
                    O::IsRef => matches!(view, View::Reference(_)),
                    O::IsClosure => matches!(view, View::Closure(_)),
                    _ => matches!(view, View::Capability(_)),
                };
                Ok(if holds {
                    Next::Advance
                } else {
                    Next::Goto(label)
                })
            }
            O::TestArity => {
                let (size, label) = two()?;
                let size = count(size)?;
                let term = self.pop()?;
                let holds = matches!(self.arena.view(term), View::Tuple(e) if e.len() == size);
                Ok(if holds {
                    Next::Advance
                } else {
                    Next::Goto(label)
                })
            }
            O::SwitchAtom => {
                let Operands::SwitchAtom(entries, default) = &op.operands else {
                    return Err(OPERANDS);
                };
                // The search is charged by its depth: at most 16 probes.
                budget.charge(u64::from(entries.len().max(1).ilog2()) / 4);
                let term = self.pop()?;
                let target = match self.arena.view(term) {
                    View::Atom(atom) => entries
                        .binary_search_by_key(&atom, |entry| entry.0)
                        .map_or(*default, |found| entries[found].1),
                    _ => *default,
                };
                Ok(Next::Goto(target))
            }
            O::SwitchInt => {
                let Operands::SwitchInt(entries, default) = &op.operands else {
                    return Err(OPERANDS);
                };
                // The search is charged by its depth: at most 16 probes.
                budget.charge(u64::from(entries.len().max(1).ilog2()) / 4);
                let term = self.pop()?;
                let target = match self.arena.view(term) {
                    View::Integer(value) => entries
                        .binary_search_by_key(&value, |entry| entry.0)
                        .map_or(*default, |found| entries[found].1),
                    _ => *default,
                };
                Ok(Next::Goto(target))
            }

            // Control flow.
            O::Jump => Ok(Next::Goto(one()?)),
            O::JumpIfTrue | O::JumpIfFalse => {
                let label = one()?;
                let term = self.pop()?;
                let value = match self.arena.view(term) {
                    View::Atom(known::TRUE) => true,
                    View::Atom(known::FALSE) => false,
                    _ => return Err(error(known::BADARG)),
                };
                Ok(if value == (opcode == O::JumpIfTrue) {
                    Next::Goto(label)
                } else {
                    Next::Advance
                })
            }
            O::Call | O::TailCall => {
                let function = one()?;
                let frame = self.frames.last().ok_or(Stop::Fault("no frame"))?;
                let arity = module.code(function).ok_or(OPERANDS)?.arity;
                self.enter(
                    release,
                    frame.module,
                    function,
                    arity,
                    opcode == O::TailCall,
                )
            }
            O::CallExt | O::TailCallExt => {
                let import = module.import(one()?).ok_or(OPERANDS)?;
                // Resolved through the release each time it runs
                // (contract 05 §10).
                let target = release
                    .resolve(self.binding, import.module)
                    .and_then(|index| {
                        let function = release
                            .module(index)?
                            .exported(import.function, import.arity)?;
                        Some((index, function))
                    });
                let (target, function) = target.ok_or(error(known::UNDEF))?;
                let tail = opcode == O::TailCallExt;
                self.enter(release, target, function, usize::from(import.arity), tail)
            }
            O::CallClosure | O::TailCallClosure => {
                let arguments = count(one()?)?;
                let View::Closure(closure) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADFUN));
                };
                let target = match release.by_hash(&closure.module()) {
                    Some(target) => target,
                    // An actor of a shard waits for a module its host
                    // may have (contract 05 §10); one the host has not
                    // is `undef`.
                    None if turn.as_ref().is_some_and(|turn| turn.fetches)
                        && !release.is_absent(&closure.module()) =>
                    {
                        self.wants = Some(Box::new(closure.module()));
                        return Err(Stop::Wants);
                    }
                    None => return Err(error(known::UNDEF)),
                };
                let code = release
                    .module(target)
                    .and_then(|m| m.code(closure.function))
                    .filter(|code| closure.captured.len() <= code.arity)
                    .ok_or(error(known::BADFUN))?;
                let function = closure.function;
                let captured = closure.captured.len();
                if arguments + captured != code.arity {
                    return Err(error(known::BADARITY));
                }
                // Refuse before the stack is rearranged, so that the
                // instruction can still be run again.
                let tail = opcode == O::TailCallClosure;
                let first = self
                    .stack
                    .len()
                    .checked_sub(arguments + 1)
                    .ok_or(UNDERFLOW)?;
                let replaces = tail && !self.frames.is_empty();
                let frames = self.frames.len() + usize::from(!replaces);
                self.room(self.under(replaces), code, frames)?;
                self.scratch
                    .try_reserve(captured)
                    .map_err(|_| Stop::HeapLimit)?;
                self.stack
                    .try_reserve(captured + code.locals + code.max_stack)
                    .map_err(|_| Stop::HeapLimit)?;
                self.frames.try_reserve(1).map_err(|_| Stop::HeapLimit)?;
                // The callee receives the captured terms first, then the
                // arguments.
                self.scratch.clear();
                self.scratch.extend_from_slice(closure.captured);
                self.stack.pop();
                self.stack
                    .splice(first..first, self.scratch.iter().copied());
                self.enter(release, target, function, arguments + captured, tail)
            }
            O::Return => {
                let result = self.one()?;
                let frame = self.frames.pop().ok_or(Stop::Fault("no frame"))?;
                self.stack.truncate(frame.base);
                self.fit();
                match self.frames.last_mut() {
                    Some(caller) => {
                        caller.pc += 1;
                        self.stack.push(result);
                    }
                    None => self.finished = Some(Outcome::Returned(result)),
                }
                Ok(Next::Stay)
            }
            O::Raise => {
                let class = match one()? {
                    0 => Class::Error,
                    1 => Class::Exit,
                    2 => Class::Throw,
                    _ => return Err(OPERANDS),
                };
                Err(Stop::Raise(class, self.one()?))
            }
            O::Reraise => {
                let (class, reason) = self.two()?;
                let class = match self.arena.view(class) {
                    View::Atom(atom) => Class::from_atom(atom),
                    _ => None,
                };
                Err(Stop::Raise(class.ok_or(error(known::BADARG))?, reason))
            }

            // Walking instructions (class W), kept out of this function so
            // that their large states do not widen its frame.
            O::Length
            | O::MapGet
            | O::MapPut
            | O::MapRemove
            | O::MakeMap
            | O::MapFromList
            | O::MapToList
            | O::BinaryConcat
            | O::BinarySlice
            | O::BinaryFromList => self.exec_walking(atoms, budget, op, module),

            // Actor instructions a shard gives a process.
            O::SelfPid
            | O::MakeRef
            | O::Spawn
            | O::Yield
            | O::Send
            | O::Receive
            | O::ReceiveRef
            | O::Link
            | O::Unlink
            | O::Monitor
            | O::Demonitor
            | O::SetTrapExit
            | O::ExitSignal
            | O::SpawnLink
            | O::SpawnMonitor
            | O::Register
            | O::Unregister
            | O::Whereis
            | O::Rebind => match turn {
                Some(turn) => self.exec_actor(release, atoms, budget, op, turn),
                None => Err(Stop::Unsupported(opcode)),
            },

            // A host call needs a shard too: its resources and its host.
            O::HostCall => match turn {
                Some(turn) => self.host_call(atoms, budget, module, op, turn),
                None => Err(Stop::Unsupported(opcode)),
            },
        }
    }

    /// `HOST_CALL` (contract 09 §3): the checks in their order, and then
    /// the function. The operands stay on the stack until the result
    /// exists, so the instruction runs again after a collection; the host
    /// is then asked again, which an immediate call allows (contract 05
    /// §9).
    #[inline(never)]
    fn host_call(
        &mut self,
        atoms: &AtomTable,
        budget: &mut Budget,
        module: &LoadedModule,
        op: &Op,
        turn: &mut Turn<'_>,
    ) -> Result<Next, Stop> {
        let Operands::Two(index, _) = op.operands else {
            return Err(Stop::Fault("HOST_CALL without its operands"));
        };
        let function = module
            .host(index)
            .ok_or(Stop::Fault("HOST_CALL of a function the module has not"))?;
        if !function.is_immediate() {
            return self.request(atoms, budget, function, turn);
        }
        // A call that was answered by the shard has paid already.
        if self.told.is_none() {
            budget.charge(HOST_REDUCTIONS);
        }
        let allowed = |process: &Self, turn: &Turn<'_>, capability: Word| {
            let View::Capability(id) = process.arena.view(capability) else {
                return Err(error(known::BADARG));
            };
            Ok(id.shard == process.arena.shard()
                && turn.grants.allows(id.serial.get(), function.kind()))
        };
        let denied = error(known::DENIED);
        let done = match function {
            host::Function::ClockNow => {
                if !allowed(self, turn, self.one()?)? {
                    return Err(denied);
                }
                let now = i64::try_from(turn.serials.now()).unwrap_or(i64::MAX);
                let word = self.arena.integer(now).map_err(built)?;
                self.replace(1, word)
            }
            host::Function::RandomBytes => {
                let (capability, count) = self.two()?;
                let allowed = allowed(self, turn, capability)?;
                let count = self
                    .integer(count)
                    .and_then(|count| usize::try_from(count).ok())
                    .filter(|count| *count <= host::MAX_RANDOM_BYTES)
                    .ok_or(error(known::BADARG))?;
                budget.charge(u64::try_from(count / HOST_BYTES_PER_REDUCTION).unwrap_or(u64::MAX));
                if !allowed {
                    return Err(denied);
                }
                let mut bytes = [0u8; host::MAX_RANDOM_BYTES];
                let bytes = bytes.get_mut(..count).ok_or(error(known::BADARG))?;
                turn.grants
                    .host()
                    .ok_or(Stop::Fault("a capability without a host"))?
                    .random(bytes);
                let word = self.arena.binary(bytes).map_err(built)?;
                self.replace(2, word)
            }
            host::Function::LogWrite => {
                let (capability, level, text) = self.three()?;
                let allowed = allowed(self, turn, capability)?;
                let level = match self.arena.view(level) {
                    View::Atom(known::DEBUG) => host::Level::Debug,
                    View::Atom(known::INFO) => host::Level::Info,
                    View::Atom(known::WARN) => host::Level::Warn,
                    View::Atom(known::ERROR) => host::Level::Error,
                    _ => return Err(error(known::BADARG)),
                };
                let View::Binary(text) = self.arena.view(text) else {
                    return Err(error(known::BADARG));
                };
                if text.len() > host::MAX_LOG_BYTES {
                    return Err(error(known::BADARG));
                }
                budget.charge(
                    u64::try_from(text.len() / HOST_BYTES_PER_REDUCTION).unwrap_or(u64::MAX),
                );
                let mut line = [0u8; host::MAX_LOG_BYTES];
                let line = line.get_mut(..text.len()).ok_or(error(known::BADARG))?;
                for (byte, from) in line.iter_mut().zip(text.iter()) {
                    *byte = from;
                }
                let line = core::str::from_utf8(line).map_err(|_| error(known::BADARG))?;
                if !allowed {
                    return Err(denied);
                }
                turn.grants
                    .host()
                    .ok_or(Stop::Fault("a capability without a host"))?
                    .log(level, line);
                self.replace(3, Word::atom(known::OK))
            }
            host::Function::InspectActor => {
                let (capability, pid) = self.two()?;
                let allowed = allowed(self, turn, capability)?;
                let serial = match self.arena.view(pid) {
                    View::Pid(id) if id.shard == self.arena.shard() => id.serial,
                    _ => return Err(error(known::BADARG)),
                };
                if !allowed {
                    return Err(denied);
                }
                self.inspected(atoms, host::Ask::Actor(serial), 2)
            }
            host::Function::InspectShard => {
                if !allowed(self, turn, self.one()?)? {
                    return Err(denied);
                }
                self.inspected(atoms, host::Ask::Shard, 1)
            }
            _ => Err(Stop::Fault("an asynchronous function among the immediate")),
        };
        if done.is_ok()
            && let Some(calls) = turn.calls.as_deref_mut()
        {
            calls.push((function as u8, 0));
        }
        done
    }

    /// The result of a call of introspection (contract 10 §4) of `count`
    /// operands, once the shard has answered: until then the process asks
    /// it, and the instruction runs again. The answer is kept until the
    /// result exists, for a run after a collection.
    fn inspected(&mut self, atoms: &AtomTable, ask: host::Ask, count: usize) -> Result<Next, Stop> {
        let Some(told) = self.told else {
            self.asks = Some(ask);
            return Err(Stop::Asks);
        };
        let word = match (told, ask) {
            (host::Told::Actor(None), host::Ask::Actor(_)) => Word::atom(known::UNDEFINED),
            (host::Told::Actor(Some(seen)), host::Ask::Actor(_)) => self.seen(atoms, &seen)?,
            (host::Told::Shard(whole), host::Ask::Shard) => self.whole(atoms, &whole)?,
            _ => return Err(Stop::Fault("an answer to another question")),
        };
        self.told = None;
        self.replace(count, word)
    }

    /// The Map of contract 10 §4.2.
    fn seen(&mut self, atoms: &AtomTable, seen: &host::Seen) -> Result<Word, Stop> {
        let flag = |flag: bool| Word::atom(if flag { known::TRUE } else { known::FALSE });
        let status = match seen.status {
            host::Standing::Running => known::RUNNING,
            host::Standing::Runnable => known::RUNNABLE,
            host::Standing::Waiting => known::WAITING,
        };
        let priority = match seen.priority {
            Priority::Max => known::MAX,
            Priority::High => known::HIGH,
            Priority::Normal => known::NORMAL,
        };
        let entries = [
            (known::STATUS, Word::atom(status)),
            (known::PRIORITY, Word::atom(priority)),
            (known::DURABLE, flag(seen.durable)),
            (known::RELEASE, self.count(u64::from(seen.release))?),
            (known::MAILBOX, self.count(seen.mailbox)?),
            (known::MAILBOX_BYTES, self.count(seen.mailbox_bytes)?),
            (known::WORDS, self.count(seen.words)?),
            (known::LINKS, self.count(seen.links)?),
            (known::MONITORS, self.count(seen.monitors)?),
            (
                known::NAME,
                Word::atom(seen.name.unwrap_or(known::UNDEFINED)),
            ),
            (known::REQUESTS, self.count(seen.requests)?),
            (known::TRAP_EXIT, flag(seen.trap_exit)),
        ];
        self.entries(atoms, entries)
    }

    /// The Map of contract 10 §4.3.
    fn whole(&mut self, atoms: &AtomTable, whole: &host::Whole) -> Result<Word, Stop> {
        let entries = [
            (known::SHARD, self.count(u64::from(whole.shard))?),
            (known::ACTORS, self.count(whole.actors)?),
            (known::MAX_ACTORS, self.count(whole.max_actors)?),
            (known::ADMITTED, self.count(whole.admitted)?),
            (known::SHARD_BYTES, self.count(whole.shard_bytes)?),
            (known::RUNNABLE, self.count(whole.runnable)?),
            (known::REQUESTS, self.count(whole.requests)?),
            (known::RELEASE, self.count(u64::from(whole.release))?),
        ];
        self.entries(atoms, entries)
    }

    fn count(&mut self, count: u64) -> Result<Word, Stop> {
        self.arena
            .integer(i64::try_from(count).unwrap_or(i64::MAX))
            .map_err(built)
    }

    /// A Map of entries whose keys are atoms that differ, in the order of
    /// terms.
    fn entries<const N: usize>(
        &mut self,
        atoms: &AtomTable,
        mut entries: [(u32, Word); N],
    ) -> Result<Word, Stop> {
        entries.sort_unstable_by_key(|(key, _)| atoms.name(*key).map(str::as_bytes));
        let keys = entries.map(|(key, _)| Word::atom(key));
        let values = entries.map(|(_, value)| value);
        self.arena.map_from_sorted(&keys, &values).map_err(built)
    }

    /// `HOST_CALL` of an asynchronous function (contract 09 §3.4): the
    /// checks of §3.2 in their order, then the arguments after the
    /// capability are encoded as for outside, and the request is an
    /// effect of the turn. Gives a new Reference.
    fn request(
        &mut self,
        atoms: &AtomTable,
        budget: &mut Budget,
        function: host::Function,
        turn: &mut Turn<'_>,
    ) -> Result<Next, Stop> {
        let arity = usize::try_from(function.arity()).unwrap_or(usize::MAX);
        // No function takes more.
        let mut operands = [Word::NIL; 5];
        for (operand, word) in operands.iter_mut().zip(self.top(arity)?) {
            *operand = *word;
        }
        let (Some(capability), Some(arguments)) =
            (operands.first().copied(), operands.get(1..arity))
        else {
            return Err(Stop::Fault("a host function of too many arguments"));
        };
        // A turn holds what it asks until it commits, as what it sends
        // (contract 05 §3.5).
        let room = turn.max_sent.1.saturating_sub(turn.sent.1);
        let limit = turn.max_message_bytes.min(room);
        let mut requesting = match self.walk.take() {
            Some(Walk::Request(requesting)) => requesting,
            _ => {
                budget.charge(HOST_REDUCTIONS);
                let View::Capability(id) = self.arena.view(capability) else {
                    return Err(error(known::BADARG));
                };
                let resource = Some(id)
                    .filter(|id| id.shard == self.arena.shard())
                    .and_then(|id| turn.grants.resource(id.serial.get(), function.kind()));
                let (checked, scanned) = host::check(&self.arena, function, resource, arguments);
                budget
                    .charge(u64::try_from(scanned / HOST_BYTES_PER_REDUCTION).unwrap_or(u64::MAX));
                let checked = checked.map_err(|flaw| match flaw {
                    host::Flaw::BadArg => error(known::BADARG),
                    host::Flaw::Denied => error(known::DENIED),
                })?;
                let name = resource
                    .map(|resource| resource.name.clone())
                    .ok_or(Stop::Fault("a call that is allowed without a resource"))?;
                // The limits, with what the turn has asked already
                // (09 §3.2).
                let (asking, _) = *turn.asking;
                if turn.sent.0 >= turn.max_sent.0
                    || turn.asked.0.saturating_add(asking) >= turn.max_asked.0
                    || turn.asked.1.saturating_add(asking) >= turn.max_asked.1
                {
                    return Err(error(known::SYSTEM_LIMIT));
                }
                Box::new(Requesting {
                    encode: None,
                    encoded: Vec::new(),
                    begun: 0,
                    checked,
                    name,
                })
            }
        };
        loop {
            if let Some(encode) = &mut requesting.encode {
                match encode.run(&self.arena, atoms, budget) {
                    Ok(Step::Done(bytes)) => {
                        requesting.encoded = bytes;
                        requesting.encode = None;
                    }
                    Ok(Step::Paused) => {
                        self.walk = Some(Walk::Request(requesting));
                        return Err(Stop::Paused);
                    }
                    Err(EncodeError::ForbiddenType) => return Err(error(known::BADARG)),
                    Err(EncodeError::TooLarge) => return Err(error(known::SYSTEM_LIMIT)),
                    Err(EncodeError::NotATerm) => {
                        return Err(Stop::Fault("an operand is not a term"));
                    }
                }
            }
            // The next argument, after the bytes of those before it.
            let Some(next) = arguments.get(requesting.begun).copied() else {
                break;
            };
            let before = core::mem::take(&mut requesting.encoded);
            requesting.encode = Some(Encode::onto(before, next, Context::External, limit));
            requesting.begun += 1;
        }
        let bytes = requesting.encoded;
        let size = bytes.len();
        let (asking, asking_bytes) = *turn.asking;
        // Nor more than the shard's budget leaves, nor than a shard
        // holds of requests (09 §6).
        if u64::try_from(size).unwrap_or(u64::MAX) > turn.left()
            || turn
                .asked
                .2
                .saturating_add(asking_bytes)
                .saturating_add(size)
                > turn.max_asked.2
        {
            return Err(error(known::SYSTEM_LIMIT));
        }
        turn.effects
            .try_reserve(1)
            .map_err(|_| error(known::SYSTEM_LIMIT))?;
        let reference = Id {
            shard: self.arena.shard(),
            serial: turn.serials.reference().ok_or_else(|| refused(turn))?,
        };
        let word = self.arena.reference(reference).map_err(built)?;
        turn.sent.0 += 1;
        turn.sent.1 = turn.sent.1.saturating_add(size);
        *turn.asking = (asking + 1, asking_bytes.saturating_add(size));
        if let Some(calls) = turn.calls.as_deref_mut() {
            calls.push((function as u8, reference.serial.get()));
        }
        turn.effects.push(Effect::Request {
            reference,
            function,
            checked: requesting.checked,
            turn: turn.number,
            index: u32::try_from(asking).unwrap_or(u32::MAX),
            name: requesting.name,
            arguments: bytes,
        });
        budget.charge(REQUEST_REDUCTIONS);
        self.replace(arity, word)
    }

    /// The actor instructions (contract 04 §2.8, contract 05).
    #[inline(never)]
    fn exec_actor(
        &mut self,
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
        op: &Op,
        turn: &mut Turn<'_>,
    ) -> Result<Next, Stop> {
        let opcode = op.opcode;
        match opcode {
            Opcode::SelfPid => self.push(turn.pid),
            Opcode::Yield => Ok(Next::Yield),
            Opcode::MakeRef => {
                // If there is no room the instruction runs again after a
                // collection and takes another serial: one is wasted, which
                // contract 05 §7 allows.
                let id = Id {
                    shard: self.arena.shard(),
                    serial: turn.serials.reference().ok_or_else(|| refused(turn))?,
                };
                let reference = self.arena.reference(id).map_err(built)?;
                self.push(reference)
            }
            Opcode::Spawn | Opcode::SpawnLink | Opcode::SpawnMonitor => {
                self.spawn(release, atoms, budget, turn, opcode)
            }
            Opcode::Register => {
                let (name, pid) = self.two()?;
                let (View::Atom(name), View::Pid(id)) =
                    (self.arena.view(name), self.arena.view(pid))
                else {
                    return Err(error(known::BADARG));
                };
                // Actors of other shards are named there.
                if name == known::UNDEFINED || id.shard != self.arena.shard() {
                    return Err(error(known::BADARG));
                }
                turn.effects
                    .try_reserve(1)
                    .map_err(|_| error(known::SYSTEM_LIMIT))?;
                if !turn.register(name, id.serial) {
                    return Err(error(known::BADARG));
                }
                turn.effects.push(Effect::Register {
                    name,
                    serial: id.serial,
                });
                self.pop()?;
                self.pop()?;
                Ok(Next::Advance)
            }
            Opcode::Unregister => {
                let View::Atom(name) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARG));
                };
                turn.effects
                    .try_reserve(1)
                    .map_err(|_| error(known::SYSTEM_LIMIT))?;
                if !turn.unregister(name) {
                    return Err(error(known::BADARG));
                }
                turn.effects.push(Effect::Unregister(name));
                self.pop()?;
                Ok(Next::Advance)
            }
            Opcode::Whereis => {
                let View::Atom(name) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARG));
                };
                let word = match turn.whereis(name) {
                    Some(serial) => {
                        Word::local_pid(serial.get()).ok_or(error(known::SYSTEM_LIMIT))?
                    }
                    None => Word::atom(known::UNDEFINED),
                };
                self.replace(1, word)
            }
            Opcode::Send | Opcode::ExitSignal => {
                self.send(atoms, budget, turn, opcode == Opcode::ExitSignal)
            }
            Opcode::Link | Opcode::Unlink => {
                let View::Pid(peer) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARG));
                };
                let effect = if opcode == Opcode::Link {
                    Effect::Link(peer)
                } else {
                    Effect::Unlink(peer)
                };
                self.effect(turn, effect)
            }
            Opcode::Monitor => {
                let View::Pid(target) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARG));
                };
                // An actor holds only so many monitors (contract 05 §4.5).
                if *turn.monitored >= turn.max_monitored {
                    return Err(error(known::SYSTEM_LIMIT));
                }
                turn.effects
                    .try_reserve(1)
                    .map_err(|_| error(known::SYSTEM_LIMIT))?;
                // As for `MAKE_REF`, a serial is wasted if there is no
                // room for the reference.
                let reference = Id {
                    shard: self.arena.shard(),
                    serial: turn.serials.reference().ok_or_else(|| refused(turn))?,
                };
                let word = self.arena.reference(reference).map_err(built)?;
                turn.effects.push(Effect::Monitor { reference, target });
                *turn.monitored += 1;
                self.replace(1, word)
            }
            Opcode::Demonitor => {
                let View::Reference(reference) = self.arena.view(self.one()?) else {
                    return Err(error(known::BADARG));
                };
                self.effect(turn, Effect::Demonitor(reference))
            }
            Opcode::SetTrapExit => {
                let traps = match self.arena.view(self.one()?) {
                    View::Atom(known::TRUE) => true,
                    View::Atom(known::FALSE) => false,
                    _ => return Err(error(known::BADARG)),
                };
                self.effect(turn, Effect::TrapExit(traps))
            }
            // `REBIND` (contract 05 §10.1): at once for what the turn calls
            // and spawns after it, and the actor's from the commit on.
            Opcode::Rebind => {
                let to = match self.arena.view(self.one()?) {
                    View::Integer(number) => u32::try_from(number)
                        .ok()
                        .filter(|number| *number >= self.bound && release.has(*number))
                        .ok_or(error(known::BADARG))?,
                    _ => return Err(error(known::BADARG)),
                };
                // Before anything is done: after a collection the
                // instruction runs again.
                let from = self.arena.integer(i64::from(self.binding)).map_err(built)?;
                turn.effects
                    .try_reserve(1)
                    .map_err(|_| error(known::SYSTEM_LIMIT))?;
                turn.effects.push(Effect::Rebind);
                self.binding = to;
                self.replace(1, from)
            }
            Opcode::Receive | Opcode::ReceiveRef => {
                let Operands::One(label) = op.operands else {
                    return Err(OPERANDS);
                };
                self.receive(atoms, budget, label, opcode == Opcode::ReceiveRef)
            }
            _ => Err(Stop::Unsupported(opcode)),
        }
    }

    /// Buffers `effect` and drops the instruction's one operand.
    fn effect(&mut self, turn: &mut Turn<'_>, effect: Effect) -> Result<Next, Stop> {
        turn.effects
            .try_reserve(1)
            .map_err(|_| error(known::SYSTEM_LIMIT))?;
        turn.effects.push(effect);
        self.pop()?;
        Ok(Next::Advance)
    }

    /// `SEND` (contract 05 §3) and, with `signal`, `EXIT_SIGNAL` (§4.3).
    /// The message or the reason is encoded here, at the sender's cost;
    /// it is delivered when the turn commits.
    fn send(
        &mut self,
        atoms: &AtomTable,
        budget: &mut Budget,
        turn: &mut Turn<'_>,
        signal: bool,
    ) -> Result<Next, Stop> {
        let (destination, message) = self.two()?;
        let mut sending = match self.walk.take() {
            Some(Walk::Send(sending)) => sending,
            _ => {
                let shard = self.arena.shard();
                let to = match self.arena.view(destination) {
                    View::Pid(id) => id,
                    // A name is resolved here and now (contract 05 §3.6).
                    View::Atom(name) if !signal => match turn.whereis(name) {
                        Some(serial) => Id { shard, serial },
                        None => return Err(error(known::BADARG)),
                    },
                    _ => return Err(error(known::BADARG)),
                };
                let key = match self.arena.view(message) {
                    View::Tuple([_, second, ..]) => match self.arena.view(*second) {
                        View::Reference(id) => Some(id),
                        _ => None,
                    },
                    _ => None,
                };
                // Inside the shard any term may be sent; what leaves it
                // follows the rules of the channel (contract 02 §5.1).
                let context = if to.shard == shard {
                    Context::Storage
                } else {
                    Context::Channel
                };
                // A turn holds what it sends until it commits, so there is
                // a most it may send (contract 05 §3.5).
                let (sent, bytes) = *turn.sent;
                let (most, most_bytes) = turn.max_sent;
                if sent >= most {
                    return Err(error(known::SYSTEM_LIMIT));
                }
                let room = most_bytes.saturating_sub(bytes);
                let limit = turn.max_message_bytes.min(room);
                // A reason travels without a version byte: it becomes a
                // part of the message that tells of it.
                let encode = if signal {
                    Encode::term(message, context, limit)
                } else {
                    Encode::document(message, context, limit)
                };
                Box::new(Sending {
                    encode,
                    to,
                    key,
                    signal,
                })
            }
        };
        match sending.encode.run(&self.arena, atoms, budget) {
            Ok(Step::Done(bytes)) => {
                // A size is of the term, without a document's version byte.
                let size = bytes.len() - usize::from(!sending.signal && !bytes.is_empty());
                // Nor more than the shard's budget leaves (specification
                // §7.6), as it is when the message is whole: an encoding
                // that was cut short may find more room or less.
                if u64::try_from(size).unwrap_or(u64::MAX) > turn.left() {
                    return Err(error(known::SYSTEM_LIMIT));
                }
                turn.effects
                    .try_reserve(1)
                    .map_err(|_| error(known::SYSTEM_LIMIT))?;
                turn.sent.0 += 1;
                turn.sent.1 = turn.sent.1.saturating_add(size);
                turn.effects.push(if sending.signal {
                    Effect::Signal {
                        to: sending.to,
                        reason: Reason::encoded(bytes),
                    }
                } else {
                    Effect::Send {
                        to: sending.to,
                        bytes,
                        key: sending.key,
                    }
                });
                budget.charge(SEND_REDUCTIONS);
                let rest = self.stack.len().checked_sub(2).ok_or(UNDERFLOW)?;
                self.stack.truncate(rest);
                Ok(Next::Advance)
            }
            Ok(Step::Paused) => {
                self.walk = Some(Walk::Send(sending));
                Err(Stop::Paused)
            }
            Err(EncodeError::ForbiddenType) => Err(error(known::BADARG)),
            Err(EncodeError::TooLarge) => Err(error(known::SYSTEM_LIMIT)),
            Err(EncodeError::NotATerm) => Err(Stop::Fault("an operand is not a term")),
        }
    }

    /// `RECEIVE` and `RECEIVE_REF` (contract 05 §3.3). Reached, the
    /// instruction ends the turn and the process stays in front of it; run
    /// again with a message or a timeout, it takes that and goes on.
    fn receive(
        &mut self,
        atoms: &AtomTable,
        budget: &mut Budget,
        label: u32,
        by_reference: bool,
    ) -> Result<Next, Stop> {
        let operands = if by_reference { 2 } else { 1 };
        match self.incoming.take() {
            Some(Incoming::Timeout) => {
                let rest = self.stack.len().checked_sub(operands).ok_or(UNDERFLOW)?;
                self.stack.truncate(rest);
                self.waiting = None;
                Ok(Next::Goto(label))
            }
            Some(Incoming::Message(bytes)) => {
                let mut decode = resume!(
                    self,
                    Take,
                    Box::new(Decode::document(Context::Storage, usize::MAX))
                );
                match decode.run_known(&bytes, &mut self.arena, atoms, budget) {
                    Ok(Step::Done(message)) => {
                        self.waiting = None;
                        self.replace(operands, message)
                    }
                    Ok(Step::Paused) => {
                        self.incoming = Some(Incoming::Message(bytes));
                        self.walk = Some(Walk::Take(decode));
                        Err(Stop::Paused)
                    }
                    // The instruction runs again after a collection, with
                    // the message still to take.
                    Err(DecodeFailure::HeapLimit) => {
                        self.incoming = Some(Incoming::Message(bytes));
                        Err(Stop::HeapLimit)
                    }
                    Err(_) => Err(Stop::Fault("a message of this shard does not decode")),
                }
            }
            None => {
                // Run again with nothing to take, it waits as before. A
                // process built from its continuation has no operands to
                // read that from.
                if let Some((reference, timeout)) = self.waiting {
                    return Ok(Next::Receive(reference, timeout));
                }
                let timeout = match self.arena.view(self.one()?) {
                    View::Atom(known::INFINITY) => Timeout::Infinity,
                    View::Integer(milliseconds) => match u32::try_from(milliseconds) {
                        Ok(milliseconds) => Timeout::After(milliseconds),
                        Err(_) => return Err(error(known::BADARG)),
                    },
                    _ => return Err(error(known::BADARG)),
                };
                let reference = if by_reference {
                    match self.arena.view(self.two()?.0) {
                        View::Reference(id) => Some(id),
                        _ => return Err(error(known::BADARG)),
                    }
                } else {
                    None
                };
                Ok(Next::Receive(reference, timeout))
            }
        }
    }

    /// `SPAWN`, `SPAWN_LINK` and `SPAWN_MONITOR` (contract 05 §5.2). The
    /// child is made here, with its arguments copied into its own memory
    /// and its first frame entered; it joins the shard when the turn
    /// commits, linked or monitored from that moment if `opcode` says so.
    fn spawn(
        &mut self,
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
        turn: &mut Turn<'_>,
        opcode: Opcode,
    ) -> Result<Next, Stop> {
        // A monitor on the child is one of those the actor may hold
        // (contract 05 §4.5). Checked again at the end: an instruction that
        // was cut finds what the others left.
        let monitors = opcode == Opcode::SpawnMonitor;
        let full = |turn: &Turn<'_>| {
            *turn.free == 0 || turn.left() == 0 || monitors && *turn.monitored >= turn.max_monitored
        };
        let badarg = || error(known::BADARG);
        let [module, function, arguments, options] = *self.top(4)? else {
            return Err(UNDERFLOW);
        };
        let mut spawning = match self.walk.take() {
            Some(Walk::Spawn(spawning)) => spawning,
            _ => {
                let (View::Atom(module), View::Atom(function)) =
                    (self.arena.view(module), self.arena.view(function))
                else {
                    return Err(badarg());
                };
                // At most 255 arguments: the walk is short whatever the
                // list, so it is not cut. It is charged as a list walk,
                // also when the list turns out not to be one.
                let mut count = 0;
                let mut rest = arguments;
                let proper = loop {
                    match self.arena.view(rest) {
                        View::Nil => break true,
                        View::List { tail, .. } if count < MAX_ARGUMENTS => {
                            count += 1;
                            rest = tail;
                        }
                        _ => break false,
                    }
                };
                budget.charge(u64::try_from(count / CELLS_PER_REDUCTION).unwrap_or(u64::MAX));
                if !proper {
                    return Err(badarg());
                }
                let View::Map(map) = self.arena.view(options) else {
                    return Err(badarg());
                };
                // Two keys exist, so a longer map has one that does not.
                if map.keys.len() > 2 {
                    return Err(badarg());
                }
                let mut priority = Priority::Normal;
                let mut durable = false;
                for (key, value) in map.keys.iter().zip(map.values) {
                    match (self.arena.view(*key), self.arena.view(*value)) {
                        (View::Atom(known::DURABLE), View::Atom(known::TRUE)) => durable = true,
                        (View::Atom(known::DURABLE), View::Atom(known::FALSE)) => durable = false,
                        (View::Atom(known::PRIORITY), View::Atom(known::NORMAL)) => {
                            priority = Priority::Normal;
                        }
                        (View::Atom(known::PRIORITY), View::Atom(known::HIGH)) => {
                            priority = Priority::High;
                        }
                        _ => return Err(badarg()),
                    }
                }
                let arity = u8::try_from(count).map_err(|_| badarg())?;
                let index = release
                    .resolve(self.binding, module)
                    .ok_or(error(known::UNDEF))?;
                let function = release
                    .module(index)
                    .and_then(|module| module.exported(function, arity))
                    .ok_or(error(known::UNDEF))?;
                if full(turn) {
                    return Err(error(known::SYSTEM_LIMIT));
                }
                // Room for the result is found before anything is copied:
                // found missing at the end, the instruction would run
                // again from its beginning and pay for the copies twice.
                // They go to the child's memory, so the room is still
                // there at the end.
                if monitors
                    && self.arena.limit().saturating_sub(self.arena.used()) < MONITOR_PAIR_WORDS
                {
                    return Err(Stop::HeapLimit);
                }
                let mut copied = Vec::new();
                copied.try_reserve(count).map_err(|_| Stop::HeapLimit)?;
                // A child is of its parent's release.
                let mut child = Process::new(self.arena.shard(), turn.child_words);
                child.bind(self.binding);
                Box::new(Spawning {
                    child,
                    rest: arguments,
                    copy: None,
                    copied,
                    module: index,
                    function,
                    priority,
                    durable,
                    started: false,
                    settle: None,
                })
            }
        };
        // Each argument is copied on its own: the cells of the list stay
        // with the spawner, and the child's memory holds only what it
        // will use. What does not fit there is too large to be sent to it.
        loop {
            let mut copy = match spawning.copy.take() {
                Some(copy) => copy,
                None => match self.arena.view(spawning.rest) {
                    View::List { head, tail } => {
                        spawning.rest = tail;
                        Copy::new(head)
                    }
                    _ => break,
                },
            };
            match copy.run(&self.arena, &mut spawning.child.arena, atoms, budget) {
                Ok(Step::Done(word)) => spawning.copied.push(word),
                Ok(Step::Paused) => {
                    spawning.copy = Some(copy);
                    self.walk = Some(Walk::Spawn(spawning));
                    return Err(Stop::Paused);
                }
                Err(BuildError::HeapLimit | BuildError::SystemLimit) => {
                    return Err(error(known::SYSTEM_LIMIT));
                }
                Err(BuildError::BadArg | BuildError::AtomLimit) => {
                    return Err(Stop::Fault("an operand is not a term"));
                }
            }
        }
        if !spawning.started {
            match spawning.child.start(
                release,
                spawning.module,
                spawning.function,
                &spawning.copied,
            ) {
                Ok(()) => {}
                Err(StartError::HeapLimit) => return Err(error(known::SYSTEM_LIMIT)),
                Err(_) => return Err(Stop::Fault("a child could not be started")),
            }
            // The first frame is part of what the spawn costs, as for a
            // call.
            let child = &spawning.child;
            let words = child
                .frames
                .last()
                .map_or(0, |frame| frame.extent - child.under(true));
            budget
                .charge(SPAWN_REDUCTIONS.saturating_add(
                    u64::try_from(words / WORDS_PER_REDUCTION).unwrap_or(u64::MAX),
                ));
            spawning.started = true;
        }
        // A durable child is stored as it is at its start, at the
        // spawner's cost, and is from then on what its continuation gives
        // (contract 06 §4.5).
        let mut state = Vec::new();
        if spawning.durable {
            let mut settle = spawning
                .settle
                .take()
                .unwrap_or_else(|| Settle::new(0, turn.max_state_bytes));
            match settle.run(&spawning.child, release, atoms, budget) {
                Ok(Step::Done((child, bytes))) => {
                    spawning.child = child;
                    state = bytes;
                }
                Ok(Step::Paused) => {
                    spawning.settle = Some(settle);
                    self.walk = Some(Walk::Spawn(spawning));
                    return Err(Stop::Paused);
                }
                Err(SettleError::SystemLimit) => return Err(error(known::SYSTEM_LIMIT)),
                Err(SettleError::Fault(what)) => return Err(Stop::Fault(what)),
            }
        }
        let Spawning {
            child,
            priority,
            durable,
            ..
        } = *spawning;
        // Checked again: the copy may have been cut, and other actors
        // spawned in between.
        if full(turn) {
            return Err(error(known::SYSTEM_LIMIT));
        }
        // The child is held until the turn commits: there must be room in
        // the shard's budget for it (specification §7.6).
        let held = child.born_bytes(&state);
        if held > turn.left() {
            return Err(error(known::SYSTEM_LIMIT));
        }
        turn.effects
            .try_reserve(1)
            .map_err(|_| error(known::SYSTEM_LIMIT))?;
        let serial = turn.serials.pid().ok_or_else(|| refused(turn))?;
        let pid = Word::local_pid(serial.get()).ok_or(error(known::SYSTEM_LIMIT))?;
        // As for `MONITOR`, serials are wasted if there is no room for
        // the reference and the pair.
        let (bond, result) = match opcode {
            Opcode::SpawnLink => (Bond::Link, pid),
            Opcode::SpawnMonitor => {
                let reference = Id {
                    shard: self.arena.shard(),
                    serial: turn.serials.reference().ok_or_else(|| refused(turn))?,
                };
                let word = self.arena.reference(reference).map_err(built)?;
                let pair = self.arena.tuple(&[pid, word]).map_err(built)?;
                *turn.monitored += 1;
                (Bond::Monitor(reference), pair)
            }
            _ => (Bond::None, pid),
        };
        *turn.free -= 1;
        turn.bear(serial);
        *turn.spawned = turn.spawned.saturating_add(held);
        turn.effects.push(Effect::Spawn {
            serial,
            pid,
            child: Box::new(child),
            priority,
            durable,
            state,
            bond,
        });
        self.replace(4, result)
    }

    /// The order of two terms that are not both small integers, by a walk
    /// that can be cut.
    #[inline(never)]
    fn compare(
        &mut self,
        a: Word,
        b: Word,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Ordering, Stop> {
        let mut compare = match self.walk.take() {
            Some(Walk::Compare(compare)) => compare,
            _ => Compare::new(a, b),
        };
        let step = compare
            .run(&self.arena, &self.arena, atoms, budget)
            .map_err(|_| Stop::Fault("an operand is not a term"))?;
        match step {
            Step::Done(order) => Ok(order),
            Step::Paused => {
                self.walk = Some(Walk::Compare(compare));
                Err(Stop::Paused)
            }
        }
    }

    /// The instructions whose work depends on the size of their operands.
    /// Operands stay on the stack until the result exists; progress is kept
    /// in `self.walk`.
    #[inline(never)]
    fn exec_walking(
        &mut self,
        atoms: &AtomTable,
        budget: &mut Budget,
        op: &Op,
        module: &LoadedModule,
    ) -> Result<Next, Stop> {
        use Opcode as O;
        let one = || match op.operands {
            Operands::One(value) => Ok(value),
            _ => Err(OPERANDS),
        };
        let count = |value: u32| usize::try_from(value).map_err(|_| OPERANDS);
        match op.opcode {
            O::Const => {
                let (constants, term) = module.constant(one()?).ok_or(OPERANDS)?;
                let mut copy = match self.walk.take() {
                    Some(Walk::Copy(copy)) => copy,
                    _ => Copy::new(term),
                };
                match copy
                    .run(constants, &mut self.arena, atoms, budget)
                    .map_err(built)?
                {
                    Step::Done(word) => self.push(word),
                    Step::Paused => {
                        self.walk = Some(Walk::Copy(copy));
                        Err(Stop::Paused)
                    }
                }
            }
            O::Length => {
                let mut walk = resume!(self, Length, Length::new(self.one()?));
                let length = done!(self, Length, walk, walk.run(&self.arena, budget));
                let length =
                    i64::try_from(length).map_err(|_| Stop::Fault("a length beyond i64"))?;
                let word = self.arena.integer(length).map_err(built)?;
                self.replace(1, word)
            }
            O::MapGet => {
                let label = one()?;
                let (map, key) = self.two()?;
                let mut walk = resume!(self, Search, Search::new(map, key));
                let found = done!(self, Search, walk, walk.run(&self.arena, atoms, budget));
                let value = match (found, self.arena.view(map)) {
                    (Ok(at), View::Map(map)) => map.values.get(at).copied(),
                    _ => None,
                };
                match value {
                    Some(value) => self.replace(2, value),
                    None => {
                        self.pop()?;
                        self.pop()?;
                        Ok(Next::Goto(label))
                    }
                }
            }
            O::MapPut => {
                let (map, key, value) = self.three()?;
                let mut walk = resume!(self, MapEdit, MapEdit::put(map, key, value));
                let map = done!(
                    self,
                    MapEdit,
                    walk,
                    walk.run(&mut self.arena, atoms, budget)
                );
                self.replace(3, map)
            }
            O::MapRemove => {
                let (map, key) = self.two()?;
                let mut walk = resume!(self, MapEdit, MapEdit::remove(map, key));
                let map = done!(
                    self,
                    MapEdit,
                    walk,
                    walk.run(&mut self.arena, atoms, budget)
                );
                self.replace(2, map)
            }
            O::MakeMap => {
                let words = count(one()?)?.checked_mul(2).ok_or(OPERANDS)?;
                let start = self.stack.len().checked_sub(words).ok_or(UNDERFLOW)?;
                let mut walk = resume!(self, MakeMap, MakeMap::new());
                let step = walk.run(&self.stack[start..], &mut self.arena, atoms, budget);
                let map = done!(self, MakeMap, walk, step);
                self.replace(words, map)
            }
            O::MapFromList => {
                let mut walk = resume!(self, MapFromList, Box::new(MapFromList::new(self.one()?)));
                let map = done!(
                    self,
                    MapFromList,
                    walk,
                    walk.run(&mut self.arena, atoms, budget)
                );
                self.replace(1, map)
            }
            O::MapToList => {
                let mut walk = resume!(self, MapToList, MapToList::new(self.one()?));
                let list = done!(self, MapToList, walk, walk.run(&mut self.arena, budget));
                self.replace(1, list)
            }
            O::BinaryConcat => {
                let (first, second) = self.two()?;
                let mut walk = resume!(
                    self,
                    Bytes,
                    Bytes::concat(&self.arena, first, second).map_err(walked)?
                );
                let binary = done!(self, Bytes, walk, walk.run(&mut self.arena, budget));
                self.replace(2, binary)
            }
            O::BinarySlice => {
                let (binary, start, len) = self.three()?;
                let mut walk = resume!(
                    self,
                    Bytes,
                    Bytes::slice(&self.arena, binary, start, len).map_err(walked)?
                );
                let binary = done!(self, Bytes, walk, walk.run(&mut self.arena, budget));
                self.replace(3, binary)
            }
            O::BinaryFromList => {
                let mut walk = resume!(self, FromList, FromList::new(self.one()?));
                let binary = done!(self, FromList, walk, walk.run(&mut self.arena, budget));
                self.replace(1, binary)
            }

            _ => Err(OPERANDS),
        }
    }
}
