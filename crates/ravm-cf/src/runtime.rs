//! What the exports of the module do (contract 07 §3, §5), over bytes.
//!
//! A [`Runtime`] is one instance: modules are loaded into it, a shard is
//! activated over the store of its host, and from then on it is that
//! shard for one life (§6.4). Every function here is one export; what it
//! takes is the input buffer and what it gives is the output buffer.

use std::num::NonZeroU64;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::Class;
use ravm_core::pending::Pending;
use ravm_core::shard::{
    AckError, Config, DeliverError, Exit, OpenError, Priority, Progress, Record, SendError, Shard,
    SpawnError,
};
use ravm_core::store::{Store, StoreError};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rtf::{Context, DecodeOptions, decode_document, encode_document};
use ravm_format::term::{Id, Term};
use ravm_format::wire::{Reader, write_uleb};

use crate::host::{Host, HostStore};

/// The most a message may encode to over a store: a row holds it
/// (contract 06 §2.1).
const MAX_MESSAGE_BYTES: usize = 1 << 20;

/// The tag of the record of an actor that began (contract 07 §3.6).
pub const BEGAN: u8 = 0x01;
/// The tag of the record of an actor that ended.
pub const ENDED: u8 = 0x02;
/// The tag of the record of a batch that was applied (contract 08
/// §10.2).
pub const APPLIED: u8 = 0x03;

/// Why an export did not do what it was called for (contract 07 §3.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// An operation of the store failed, now or before.
    Stopped,
    /// The call is not one for this moment.
    BadState,
    /// The input is not the layout of the call.
    BadInput,
    /// No such module, or it exports no such function.
    Undef,
    /// The shard admits no more actors, or a message is too large.
    SystemLimit,
    /// No such actor is alive.
    NoProc,
    /// The mailbox is full.
    MailboxFull,
    /// A term of the input does not decode as input from outside.
    BadTerm,
    /// The bytes are not a valid module, one with its name is loaded, or
    /// the shard cannot take it.
    BadModule,
    /// Another batch is not yet applied, or the shard recovers.
    Busy,
    /// The bytes are not a batch.
    BadBatch,
    /// The batch is of a version the build does not read.
    BadVersion,
    /// The store has a format the build does not read.
    Format,
    /// The store is another shard's.
    Shard,
    /// A row of the shard itself is missing or cannot be read.
    Meta,
    /// A stored atom is not one.
    Atom,
    /// There are more stored atoms than the table takes.
    Atoms,
}

impl Refusal {
    /// The negative number an export returns for it.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            Self::Stopped => -1,
            Self::BadState => -2,
            Self::BadInput => -3,
            Self::Undef => -4,
            Self::SystemLimit => -5,
            Self::NoProc => -6,
            Self::MailboxFull => -7,
            Self::BadTerm => -8,
            Self::BadModule => -9,
            Self::Busy => -10,
            Self::BadBatch => -11,
            Self::BadVersion => -12,
            Self::Format => -16,
            Self::Shard => -17,
            Self::Meta => -18,
            Self::Atom => -19,
            Self::Atoms => -20,
        }
    }
}

impl From<OpenError> for Refusal {
    fn from(error: OpenError) -> Self {
        match error {
            OpenError::Store(_) => Self::Stopped,
            OpenError::Format(_) => Self::Format,
            OpenError::Shard(_) => Self::Shard,
            // A capability has no refusal of its own before the boundary
            // has resources (contract 09 §9): the shard's rows are unreadable.
            OpenError::Meta(_) | OpenError::Capability => Self::Meta,
            OpenError::Atom => Self::Atom,
            OpenError::Atoms => Self::Atoms,
        }
    }
}

/// What an instance is at a moment.
#[derive(Debug)]
enum State {
    /// Before `ravm_open`: the modules that were loaded.
    Before(Vec<Module>),
    /// The shard, and the most a term of an input may encode to.
    Running(Box<Shard>, usize),
    /// Its life is over, and every call is answered with this.
    Over(Refusal),
}

/// One instance of the module: what is behind its exports.
#[derive(Debug)]
pub struct Runtime<H> {
    host: H,
    state: State,
    /// The records of the open transaction (contract 07 §3.6, H8).
    held: Vec<u8>,
    /// The records of transactions that are committed, which
    /// `ravm_take` has not given yet.
    ready: Vec<u8>,
}

/// A read of an input that fails is an input that is not the layout.
fn read<T, E>(read: Result<T, E>) -> Result<T, Refusal> {
    read.map_err(|_| Refusal::BadInput)
}

/// `bytes`: a length and that many bytes.
fn bytes<'a>(input: &mut Reader<'a>) -> Result<&'a [u8], Refusal> {
    let length = read(usize::try_from(read(input.uleb64())?))?;
    read(input.bytes(length))
}

/// `text`: `bytes` that are UTF-8.
fn text<'a>(input: &mut Reader<'a>) -> Result<&'a str, Refusal> {
    read(core::str::from_utf8(bytes(input)?))
}

/// A `u64`, little-endian.
fn number(input: &mut Reader<'_>) -> Result<u64, Refusal> {
    read(input.array()).map(u64::from_le_bytes)
}

/// Nothing is left of the input.
fn ended(input: &Reader<'_>) -> Result<(), Refusal> {
    if input.remaining() == 0 {
        Ok(())
    } else {
        Err(Refusal::BadInput)
    }
}

/// The parameters of a shard (contract 07 §3.2).
fn config(input: &mut Reader<'_>) -> Result<Config, Refusal> {
    let mut config = Config::default();
    let mut last = 0;
    for _ in 0..read(input.uleb64())? {
        let id = read(input.u8())?;
        let value = read(input.uleb64())?;
        if id <= last {
            return Err(Refusal::BadInput);
        }
        last = id;
        // A size is 32 bits wide, as it is in the module, whatever this
        // is built for (contract 07 §3.2).
        let size = read(u32::try_from(value)).map(|size| size as usize);
        match id {
            1 => config.actor_slice = value,
            2 => config.shard_slice = value,
            3 => config.max_actors = size?,
            4 => config.actor_words = size?,
            5 => config.max_turn_reductions = value,
            6 => config.max_message_bytes = size?,
            7 => config.max_mailbox_messages = size?,
            8 => config.max_mailbox_bytes = size?,
            9 => config.max_turn_messages = size?,
            10 => config.max_turn_message_bytes = size?,
            11 => config.max_monitors = size?,
            12 => config.max_state_bytes = size?,
            13 => config.max_loaded = size?,
            14 => config.passivate_after = value,
            15 => config.shard_bytes = size?,
            16 => config.max_outbox_messages = size?,
            17 => config.max_outbox_bytes = size?,
            _ => return Err(Refusal::BadInput),
        }
    }
    if config.max_message_bytes > MAX_MESSAGE_BYTES || config.max_turn_reductions == 0 {
        return Err(Refusal::BadInput);
    }
    Ok(config)
}

/// Whether `term` can leave the shard: it holds no closure and no
/// capability (contract 07 §3.6).
fn leaves(term: &Term) -> bool {
    let mut left = vec![term];
    while let Some(term) = left.pop() {
        match term {
            Term::Closure(_) | Term::Capability(_) => return false,
            Term::Tuple(tuple) => left.extend(tuple.elements()),
            Term::List(list) => left.extend(list.elements()),
            Term::Map(map) => {
                for (key, value) in map.pairs() {
                    left.push(key);
                    left.push(value);
                }
            }
            _ => {}
        }
    }
    true
}

/// Adds the reason of an exit to a record as a `term`: `reason` if it
/// can leave the shard, and the atom `undefined` if not.
fn reason(out: &mut Vec<u8>, reason: Option<Term>) {
    let document = reason
        .filter(leaves)
        .and_then(|reason| encode_document(&reason, Context::Storage, usize::MAX).ok())
        .or_else(|| {
            let undefined = Term::atom("undefined")?;
            encode_document(&undefined, Context::Storage, usize::MAX).ok()
        })
        .unwrap_or_default();
    write_uleb(out, document.len() as u64);
    out.extend_from_slice(&document);
}

/// Adds `record` to `out` in the layout of contract 07 §3.6.
fn record(out: &mut Vec<u8>, record: Record, atoms: &AtomTable) {
    match record {
        Record::Spawned {
            pid,
            parent,
            priority,
            durable,
        } => {
            out.push(BEGAN);
            out.extend_from_slice(&pid.serial.get().to_le_bytes());
            let parent = parent.map_or(0, |parent| parent.serial.get());
            out.extend_from_slice(&parent.to_le_bytes());
            out.push(match priority {
                Priority::Max => 0,
                Priority::High => 1,
                Priority::Normal => 2,
            });
            out.push(u8::from(durable));
        }
        Record::Exited { pid, exit, remains } => {
            out.push(ENDED);
            out.extend_from_slice(&pid.serial.get().to_le_bytes());
            match exit {
                Exit::Normal => out.push(0),
                Exit::Raised {
                    class,
                    reason: word,
                } => {
                    out.push(match class {
                        Class::Error => 1,
                        Class::Exit => 2,
                        Class::Throw => 3,
                    });
                    reason(out, remains.arena().export(word, atoms));
                }
                Exit::HeapLimit => out.push(4),
                Exit::TurnLimit => out.push(5),
                Exit::MailboxFull => out.push(6),
                Exit::NameConflict => out.push(7),
                Exit::Signal(signal) => {
                    out.push(8);
                    reason(out, signal.term());
                }
                Exit::SystemLimit => out.push(9),
                Exit::Unsupported(_) | Exit::Fault(_) => out.push(10),
                Exit::OutboxFull => out.push(11),
            }
        }
        Record::Applied { peer, mark } => {
            out.push(APPLIED);
            out.extend_from_slice(&peer.to_le_bytes());
            write_uleb(out, mark.0);
            write_uleb(out, mark.1);
        }
        // The boundary gives a shard no resources yet (contract 09 §9), so
        // none of its actors has a capability to ask the host with.
        Record::Slice { .. } | Record::Requested(_) | Record::Unwanted { .. } => {}
    }
}

impl<H: Host + Clone + core::fmt::Debug + 'static> Runtime<H> {
    /// An instance over the imports `host`, with no module loaded and no
    /// shard.
    pub fn new(host: H) -> Self {
        Self {
            host,
            state: State::Before(Vec::new()),
            held: Vec::new(),
            ready: Vec::new(),
        }
    }

    /// The store of the host, with the open transaction kept here.
    fn store(&self) -> Box<dyn Store> {
        Box::new(Pending::new(HostStore::new(self.host.clone())))
    }

    /// The shard, if there is one that runs.
    fn shard(&mut self) -> Result<(&mut Shard, usize), Refusal> {
        match &mut self.state {
            State::Before(_) => Err(Refusal::BadState),
            State::Running(shard, most) => Ok((shard, *most)),
            State::Over(refusal) => Err(*refusal),
        }
    }

    /// Ends the life of the instance if its shard has stopped: what the
    /// open transaction did has not happened (contract 06 §9.1). What
    /// was committed before stays for `ravm_take`.
    fn stopped(&mut self) -> Result<(), Refusal> {
        if let State::Running(shard, _) = &mut self.state
            && shard.stopped().is_some()
        {
            self.held = Vec::new();
            // Of a shard that has stopped, these are the records of
            // committed transactions only.
            for happened in shard.take_records() {
                record(&mut self.ready, happened, shard.atoms());
            }
            self.state = State::Over(Refusal::Stopped);
            return Err(Refusal::Stopped);
        }
        Ok(())
    }

    /// Takes what has happened in the shard, and lets it leave if no
    /// transaction is left open.
    fn news(&mut self) -> Result<(), Refusal> {
        self.stopped()?;
        if let State::Running(shard, _) = &mut self.state {
            for happened in shard.take_records() {
                record(&mut self.held, happened, shard.atoms());
            }
            if shard.persist() {
                self.ready.append(&mut self.held);
            }
        }
        self.stopped()
    }

    /// `ravm_load`: adds the module file `input` to the release the
    /// shard will run, or to that of the shard that runs, and gives its
    /// identity.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadModule`] for bytes that are not a valid module or
    /// have the name of one that is loaded, or whose atoms the shard's
    /// table cannot take; after `ravm_open`, also what a shard that has
    /// stopped or failed refuses.
    pub fn load(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        if !matches!(self.state, State::Before(_)) {
            let (shard, _) = self.shard()?;
            let module =
                Module::decode(input, DEFAULT_MAX_MODULE_BYTES).map_err(|_| Refusal::BadModule)?;
            shard.add_module(&module).map_err(|_| Refusal::BadModule)?;
            return Ok(module.hash().to_vec());
        }
        let State::Before(modules) = &mut self.state else {
            return Err(Refusal::BadState);
        };
        let module =
            Module::decode(input, DEFAULT_MAX_MODULE_BYTES).map_err(|_| Refusal::BadModule)?;
        let name = module.name();
        if ravm_std::MODULES.iter().any(|library| library.name == name)
            || modules.iter().any(|loaded| loaded.name() == name)
        {
            return Err(Refusal::BadModule);
        }
        let identity = module.hash().to_vec();
        modules.push(module);
        Ok(identity)
    }

    /// `ravm_open`: activates the shard over the store, and gives its
    /// incarnation and whether it recovers.
    ///
    /// # Errors
    ///
    /// A second `ravm_open` is refused and changes nothing. After any
    /// other, the instance has no life (contract 07 §6.4): an input
    /// that is not the layout, a module the shard cannot take, a store
    /// that cannot be read or is not this shard's.
    pub fn open(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        if !matches!(self.state, State::Before(_)) {
            return Err(self.shard().err().unwrap_or(Refusal::BadState));
        }
        match self.activate(input) {
            Ok((shard, most, output)) => {
                self.state = State::Running(shard, most);
                self.stopped()?;
                Ok(output)
            }
            Err(refusal) => {
                self.state = State::Over(match refusal {
                    Refusal::Stopped => Refusal::Stopped,
                    _ => Refusal::BadState,
                });
                Err(refusal)
            }
        }
    }

    /// The shard that `ravm_open` asks for, the most a term of an input
    /// may encode to, and the output of the call.
    fn activate(&mut self, input: &[u8]) -> Result<(Box<Shard>, usize, Vec<u8>), Refusal> {
        let mut input = Reader::new(input);
        let id = read(input.array()).map(u32::from_le_bytes)?;
        let now = number(&mut input)?;
        let config = config(&mut input)?;
        ended(&input)?;
        let mut atoms = AtomTable::default();
        let mut release = Release::new();
        let library = ravm_std::MODULES.iter().map(|module| {
            Module::decode(module.bytes, DEFAULT_MAX_MODULE_BYTES).map_err(|_| Refusal::BadModule)
        });
        let loaded = match &mut self.state {
            State::Before(modules) => core::mem::take(modules),
            _ => Vec::new(),
        };
        for module in library.chain(loaded.into_iter().map(Ok)) {
            let module =
                LoadedModule::load(&module?, id, &mut atoms).map_err(|_| Refusal::BadModule)?;
            release.add(module).map_err(|_| Refusal::BadModule)?;
        }
        let mut shard = Shard::open(id, config, atoms, release, self.store())?;
        shard.advance(now);
        shard.persist();
        let mut output = Vec::new();
        write_uleb(&mut output, shard.incarnation());
        output.push(u8::from(shard.is_recovering()));
        Ok((Box::new(shard), config.max_message_bytes, output))
    }

    /// `ravm_advance`: tells the shard the time, and gives how many
    /// timeouts fired. A time before 0 is 0.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] before `ravm_open`, and
    /// [`Refusal::Stopped`].
    pub fn advance(&mut self, now: i64) -> Result<i32, Refusal> {
        let (shard, _) = self.shard()?;
        let fired = shard.advance(u64::try_from(now).unwrap_or(0));
        self.stopped()?;
        Ok(i32::try_from(fired).unwrap_or(i32::MAX))
    }

    /// `ravm_run`: one shard slice. 1 if actors are still runnable, 0 if
    /// none is.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] before `ravm_open`, and
    /// [`Refusal::Stopped`].
    pub fn run(&mut self) -> Result<i32, Refusal> {
        let (shard, _) = self.shard()?;
        let progress = shard.run();
        self.news()?;
        Ok(i32::from(progress == Progress::More))
    }

    /// `ravm_persist`: ends the open transaction if the shard is
    /// settled. 1 if nothing is left open.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] before `ravm_open`, and
    /// [`Refusal::Stopped`].
    pub fn persist(&mut self) -> Result<i32, Refusal> {
        let (shard, _) = self.shard()?;
        let closed = shard.persist();
        self.news()?;
        Ok(i32::from(closed))
    }

    /// `ravm_next_timer`: the time at which the first timeout expires;
    /// −1 if no actor waits with one, or no shard runs.
    pub fn next_timer(&mut self) -> i64 {
        let Ok((shard, _)) = self.shard() else {
            return -1;
        };
        let next = shard.next_timer();
        if self.stopped().is_err() {
            return -1;
        }
        next.map_or(-1, |time| i64::try_from(time).unwrap_or(i64::MAX))
    }

    /// `ravm_spawn`: an actor made from outside. Gives its serial. With
    /// the serial of an actor of this shard after the arguments, the Pid
    /// of that actor is the first argument, before those that were
    /// given: what no term from outside can hold.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], [`Refusal::BadTerm`], [`Refusal::Undef`],
    /// [`Refusal::NoProc`] when there is no actor with that serial,
    /// [`Refusal::SystemLimit`], and those of every call after
    /// `ravm_open`.
    pub fn spawn(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, most) = self.shard()?;
        let mut input = Reader::new(input);
        let module = text(&mut input)?;
        let function = text(&mut input)?;
        let priority = match read(input.u8())? {
            0 => Priority::Max,
            1 => Priority::High,
            2 => Priority::Normal,
            _ => return Err(Refusal::BadInput),
        };
        let durable = match read(input.u8())? {
            0 => false,
            1 => true,
            _ => return Err(Refusal::BadInput),
        };
        let count = read(input.uleb64())?;
        if count > 255 {
            return Err(Refusal::BadInput);
        }
        let mut arguments = Vec::new();
        for _ in 0..count {
            arguments.push(bytes(&mut input)?);
        }
        // The serial of the actor the new one is about, if there is one.
        let about = if input.remaining() == 0 {
            None
        } else {
            Some(number(&mut input)?)
        };
        ended(&input)?;
        let mut arguments = arguments
            .into_iter()
            .map(|document| term(document, shard.atoms(), most))
            .collect::<Result<Vec<Term>, Refusal>>()?;
        if let Some(serial) = about {
            let Some(serial) = NonZeroU64::new(serial).filter(|serial| shard.lives(*serial)) else {
                self.stopped()?;
                return Err(Refusal::NoProc);
            };
            let pid = Id {
                shard: shard.id(),
                serial,
            };
            arguments.insert(0, Term::Pid(pid));
        }
        let (Some(module), Some(function)) =
            (shard.atoms().lookup(module), shard.atoms().lookup(function))
        else {
            return Err(Refusal::Undef);
        };
        let spawned = shard.spawn_durable(module, function, &arguments, priority, durable);
        self.stopped()?;
        // A durable spawn is committed, so its record is taken now.
        if durable && spawned.is_ok() {
            self.news()?;
        }
        match spawned {
            Ok(pid) => Ok(pid.serial.get().to_le_bytes().to_vec()),
            Err(SpawnError::Undefined) => Err(Refusal::Undef),
            Err(SpawnError::BadArg) => Err(Refusal::BadInput),
            Err(SpawnError::SystemLimit) => Err(Refusal::SystemLimit),
            Err(SpawnError::Stopped) => Err(Refusal::Stopped),
        }
    }

    /// `ravm_send`: a message to an actor of this shard.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], [`Refusal::BadTerm`], [`Refusal::NoProc`],
    /// [`Refusal::MailboxFull`], [`Refusal::SystemLimit`], and those of
    /// every call after `ravm_open`.
    pub fn send(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, most) = self.shard()?;
        let mut input = Reader::new(input);
        let serial = number(&mut input)?;
        let message = bytes(&mut input)?;
        ended(&input)?;
        let message = term(message, shard.atoms(), most)?;
        let Some(serial) = NonZeroU64::new(serial) else {
            return Err(Refusal::NoProc);
        };
        let to = Id {
            shard: shard.id(),
            serial,
        };
        let sent = shard.send(to, &message);
        self.stopped()?;
        match sent {
            Ok(()) => Ok(Vec::new()),
            Err(SendError::SystemLimit) => Err(Refusal::SystemLimit),
            Err(SendError::MailboxFull) => Err(Refusal::MailboxFull),
            Err(SendError::NoActor) => Err(Refusal::NoProc),
            Err(SendError::Stopped) => Err(Refusal::Stopped),
        }
    }

    /// `ravm_whereis`: the serial of the actor that has a name, or 0.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], and those of every call after `ravm_open`.
    pub fn whereis(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let mut input = Reader::new(input);
        let name = text(&mut input)?;
        ended(&input)?;
        let serial = shard.whereis(name).map_or(0, |pid| pid.serial.get());
        self.stopped()?;
        Ok(serial.to_le_bytes().to_vec())
    }

    /// `ravm_status`: what the shard is (contract 07 §3.5).
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] before `ravm_open`, and
    /// [`Refusal::Stopped`].
    pub fn status(&mut self) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let mut output = Vec::new();
        write_uleb(&mut output, shard.actors() as u64);
        write_uleb(&mut output, shard.in_memory() as u64);
        output.push(u8::from(shard.is_runnable()));
        output.push(u8::from(shard.is_settled()));
        output.push(u8::from(shard.is_recovering()));
        // What its actors in memory hold, for the host to hold against
        // the size of the memory (specification §7.6).
        let (admitted, held) = shard.memory();
        write_uleb(&mut output, held);
        // What the shard is a share of, for the fill a host reports
        // (specification §10.6): the part of the count that spawning
        // is held against, the two caps, and which shard it is.
        let (max_actors, shard_bytes) = shard.caps();
        write_uleb(&mut output, admitted);
        write_uleb(&mut output, max_actors as u64);
        write_uleb(&mut output, shard_bytes);
        write_uleb(&mut output, u64::from(shard.id()));
        Ok(output)
    }

    /// `ravm_channels`: how many messages of other shards were dropped,
    /// and the shards the shard has a batch for (contract 08 §10.1).
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] before `ravm_open`, and
    /// [`Refusal::Stopped`].
    pub fn channels(&mut self) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let mut output = Vec::new();
        let (dropped, rejected) = shard.dropped();
        write_uleb(&mut output, dropped);
        write_uleb(&mut output, rejected);
        for peer in shard.channels() {
            output.extend_from_slice(&peer.to_le_bytes());
        }
        Ok(output)
    }

    /// `ravm_batch`: the batch of the channel to the shard `peer`, or
    /// nothing (contract 08 §10.1).
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] before `ravm_open`, and
    /// [`Refusal::Stopped`].
    pub fn batch(&mut self, peer: u32) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        Ok(shard.batch(peer).unwrap_or_default())
    }

    /// `ravm_acked`: an answer of another shard, up to which the records
    /// of its channel are dropped (contract 08 §10.1).
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], also for a position the shard cannot have
    /// made, and those of every call after `ravm_open`.
    pub fn acked(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let mut input = Reader::new(input);
        let peer = read(input.array()).map(u32::from_le_bytes)?;
        let mark = (read(input.uleb64())?, read(input.uleb64())?);
        ended(&input)?;
        let taken = shard.acked(peer, mark);
        self.stopped()?;
        match taken {
            Ok(()) => Ok(Vec::new()),
            Err(AckError::BadInput) => Err(Refusal::BadInput),
            Err(AckError::Stopped) => Err(Refusal::Stopped),
        }
    }

    /// `ravm_deliver`: takes a batch of another shard, which the
    /// `ravm_run` that follow apply (contract 08 §10.2).
    ///
    /// # Errors
    ///
    /// [`Refusal::Busy`], [`Refusal::BadBatch`],
    /// [`Refusal::BadVersion`], and those of every call after
    /// `ravm_open`.
    pub fn deliver(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let taken = shard.deliver(input);
        self.stopped()?;
        match taken {
            Ok(()) => Ok(Vec::new()),
            Err(DeliverError::Busy) => Err(Refusal::Busy),
            Err(DeliverError::BadBatch) => Err(Refusal::BadBatch),
            Err(DeliverError::BadVersion) => Err(Refusal::BadVersion),
            Err(DeliverError::Stopped) => Err(Refusal::Stopped),
        }
    }

    /// `ravm_take`: what has happened in committed transactions since
    /// the last call. It is answered after the shard has stopped too.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] where there was never a shard.
    pub fn take(&mut self) -> Result<Vec<u8>, Refusal> {
        match self.state {
            State::Running(..) | State::Over(Refusal::Stopped) => {
                Ok(core::mem::take(&mut self.ready))
            }
            _ => Err(Refusal::BadState),
        }
    }

    /// `ravm_check_store`: runs the checks every store must pass against
    /// the imports. Gives nothing if they hold, and what does not hold
    /// otherwise, as text. The instance has no life after it.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] after `ravm_open`.
    pub fn check_store(&mut self) -> Result<Vec<u8>, Refusal> {
        if !matches!(self.state, State::Before(_)) {
            return Err(self.shard().err().unwrap_or(Refusal::BadState));
        }
        self.state = State::Over(Refusal::BadState);
        let mut open = || -> Result<Box<dyn Store>, StoreError> { Ok(self.store()) };
        match ravm_core::conformance::store(&mut open) {
            Ok(()) => Ok(Vec::new()),
            Err(what) if what.is_empty() => Ok(b"a check does not hold".to_vec()),
            Err(what) => Ok(what.into_bytes()),
        }
    }
}

/// A `term` of an input, decoded as input from outside (contract 02 §5).
fn term(document: &[u8], atoms: &AtomTable, most: usize) -> Result<Term, Refusal> {
    let options = DecodeOptions::new(Context::External, most).with_atoms(atoms);
    decode_document(document, &options).map_err(|_| Refusal::BadTerm)
}
