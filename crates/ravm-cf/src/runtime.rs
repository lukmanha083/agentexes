//! What the exports of the module do (contract 07 §3, §5), over bytes.
//!
//! A [`Runtime`] is one instance: modules are loaded into it, a shard is
//! activated over the store of its host, and from then on it is that
//! shard for one life (§6.4). Every function here is one export; what it
//! takes is the input buffer and what it gives is the output buffer.

use std::num::NonZeroU64;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{BASE, LoadedModule, MAX_RELEASES, Release};
use ravm_core::host::{self, Kind, Level, Resource};
use ravm_core::interp::Class;
use ravm_core::pending::Pending;
use ravm_core::shard::{
    AckError, Config, DeliverError, Exit, LEVELS, OpenError, Priority, Progress, Record,
    ResultError, SendError, Shard, SpawnError,
};
use ravm_core::store::{Store, StoreError};
use ravm_core::trace::{self, Traced};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module, hash};
use ravm_format::rtf::{Context, DecodeOptions, decode_document, encode_document};
use ravm_format::term::{HASH_BYTES, Id, Term};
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
/// The tag of the record of a request to make (contract 09 §9.3).
pub const REQUESTED: u8 = 0x04;
/// The tag of the record of a request that is no longer wanted.
pub const UNWANTED: u8 = 0x05;
/// The tag of the record of a module an actor waits for (contract 07
/// §3.10).
pub const WANTED: u8 = 0x06;

/// The most headers a resource adds (contract 09 §9.1).
const MAX_HEADERS: u64 = 16;
/// The most resources a start names, and the most terms it gives: with
/// the map and a Pid they are the 255 arguments of a function.
const MAX_GRANTS: u64 = 32;
const MAX_START_TERMS: u64 = 253;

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
    /// A row of the capabilities cannot be read.
    Capability,
    /// The release is the base release, names a module that is not
    /// held or two of one name, or is another than the one of its
    /// number.
    BadRelease,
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
            Self::BadRelease => -13,
            Self::Format => -16,
            Self::Shard => -17,
            Self::Meta => -18,
            Self::Atom => -19,
            Self::Atoms => -20,
            Self::Capability => -21,
        }
    }
}

impl From<OpenError> for Refusal {
    fn from(error: OpenError) -> Self {
        match error {
            OpenError::Store(_) => Self::Stopped,
            OpenError::Format(_) => Self::Format,
            OpenError::Level(_) => Self::BadInput,
            OpenError::Shard(_) => Self::Shard,
            OpenError::Meta(_) => Self::Meta,
            OpenError::Capability => Self::Capability,
            OpenError::Atom => Self::Atom,
            OpenError::Atoms => Self::Atoms,
        }
    }
}

/// What `ravm_hold` and `ravm_release` gave before `ravm_open`: the
/// modules that are in no release by themselves, and the releases, each
/// its number and the identities of its modules.
#[derive(Debug, Default)]
struct Staged {
    held: Vec<Module>,
    releases: Vec<(u32, Vec<Hash>)>,
}

/// The identity of a module (contract 03 §3).
type Hash = [u8; HASH_BYTES];

/// What an instance is at a moment.
#[derive(Debug)]
enum State {
    /// Before `ravm_open`: the modules that were loaded, the resources
    /// the shard will be given, and the modules that are held and the
    /// releases that were declared.
    Before(Vec<Module>, Vec<Resource>, Staged),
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
    /// The inputs from outside that were refused with `system_limit` or
    /// `mailbox_full` (contract 10 §3.1).
    refused: u64,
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

/// A flag: 0 or 1.
fn flag(input: &mut Reader<'_>) -> Result<bool, Refusal> {
    match read(input.u8())? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Refusal::BadInput),
    }
}

/// The imports of the host that an immediate host call reaches
/// (contract 09 §9.2), as the shard asks for them.
#[derive(Debug)]
struct Outside<H>(H);

impl<H: Host + core::fmt::Debug> host::Host for Outside<H> {
    fn random(&mut self, out: &mut [u8]) {
        self.0.random(out);
    }

    fn log(&mut self, level: Level, text: &str) {
        self.0.log(level as u8, text.as_bytes());
    }
}

/// What a spawn and a start begin with: the module and the function,
/// the priority, and whether the actor is durable (contract 07 §3.4).
fn head<'a>(input: &mut Reader<'a>) -> Result<(&'a str, &'a str, Priority, bool), Refusal> {
    let module = text(input)?;
    let function = text(input)?;
    let priority = match read(input.u8())? {
        0 => Priority::Max,
        1 => Priority::High,
        2 => Priority::Normal,
        _ => return Err(Refusal::BadInput),
    };
    Ok((module, function, priority, flag(input)?))
}

/// A count of at most `most`, and that many `bytes`.
fn listed<'a>(input: &mut Reader<'a>, most: u64) -> Result<Vec<&'a [u8]>, Refusal> {
    let count = read(input.uleb64())?;
    if count > most {
        return Err(Refusal::BadInput);
    }
    (0..count).map(|_| bytes(input)).collect()
}

/// The serial of the actor an input is about, if it ends with one, and
/// nothing after it.
fn about(input: &mut Reader<'_>) -> Result<Option<u64>, Refusal> {
    let about = if input.remaining() == 0 {
        None
    } else {
        Some(number(input)?)
    };
    ended(input)?;
    Ok(about)
}

/// The Pid of the actor of `shard` with the serial `about`, if it is
/// alive: one that is in the store only is loaded for it.
fn pid(shard: &mut Shard, about: u64) -> Option<Id> {
    let serial = NonZeroU64::new(about).filter(|serial| shard.lives(*serial))?;
    Some(Id {
        shard: shard.id(),
        serial,
    })
}

/// What a spawn or a start came to, as its refusal.
fn spawned<T>(made: Result<T, SpawnError>) -> Result<T, Refusal> {
    made.map_err(|error| match error {
        SpawnError::Undefined => Refusal::Undef,
        SpawnError::BadArg => Refusal::BadInput,
        SpawnError::SystemLimit => Refusal::SystemLimit,
        SpawnError::Stopped => Refusal::Stopped,
    })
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
            // One the build does not run at is refused here, and one
            // below what the store holds at the opening.
            18 => {
                config.level = read(u32::try_from(value))?;
                if !(LEVELS.0..=LEVELS.1).contains(&config.level) {
                    return Err(Refusal::BadInput);
                }
            }
            19 => config.max_trace_records = size?,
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
        Record::Requested(request) => {
            out.push(REQUESTED);
            out.extend_from_slice(&request.reference.serial.get().to_le_bytes());
            out.extend_from_slice(&request.actor.serial.get().to_le_bytes());
            write_uleb(out, request.turn);
            write_uleb(out, u64::from(request.index));
            out.push(request.function);
            out.push(request.class as u8);
            let until = i64::try_from(request.until).unwrap_or(i64::MAX);
            out.extend_from_slice(&until.to_le_bytes());
            write_uleb(out, request.name.len() as u64);
            out.extend_from_slice(request.name.as_bytes());
            // The arguments as the shard holds them: terms without the
            // byte of the version, one after the other.
            write_uleb(out, u64::from(request.arguments()));
            write_uleb(out, request.arguments.len() as u64);
            out.extend_from_slice(&request.arguments);
        }
        Record::Unwanted { reference } => {
            out.push(UNWANTED);
            out.extend_from_slice(&reference.serial.get().to_le_bytes());
        }
        Record::Wanted { hash } => {
            out.push(WANTED);
            out.extend_from_slice(&hash);
        }
        Record::Slice { .. } => {}
    }
}

impl<H: Host + Clone + core::fmt::Debug + 'static> Runtime<H> {
    /// An instance over the imports `host`, with no module loaded and no
    /// shard.
    pub fn new(host: H) -> Self {
        Self {
            host,
            state: State::Before(Vec::new(), Vec::new(), Staged::default()),
            held: Vec::new(),
            ready: Vec::new(),
            refused: 0,
        }
    }

    /// The store of the host, with the open transaction kept here.
    fn store(&self) -> Box<dyn Store> {
        Box::new(Pending::new(HostStore::new(self.host.clone())))
    }

    /// The shard, if there is one that runs.
    fn shard(&mut self) -> Result<(&mut Shard, usize), Refusal> {
        match &mut self.state {
            State::Before(..) => Err(Refusal::BadState),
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
        if !matches!(self.state, State::Before(..)) {
            let (shard, _) = self.shard()?;
            let module =
                Module::decode(input, DEFAULT_MAX_MODULE_BYTES).map_err(|_| Refusal::BadModule)?;
            shard.add_module(&module).map_err(|_| Refusal::BadModule)?;
            return Ok(module.hash().to_vec());
        }
        let State::Before(modules, _, _) = &mut self.state else {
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

    /// `ravm_hold`: holds the module file `input` under its identity, in
    /// no release, for a release that names it (`ravm_release`), and
    /// gives its identity. A module that is held or loaded already is
    /// that one.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadModule`] for bytes that are not a valid module, or
    /// whose atoms the shard's table cannot take; after `ravm_open`,
    /// also what a shard that has stopped or failed refuses.
    pub fn hold(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        if let State::Over(refusal) = self.state {
            return Err(refusal);
        }
        let module =
            Module::decode(input, DEFAULT_MAX_MODULE_BYTES).map_err(|_| Refusal::BadModule)?;
        let identity = module.hash().to_vec();
        match &mut self.state {
            State::Before(modules, _, staged) => {
                let has = |held: &[Module]| held.iter().any(|other| other.hash() == module.hash());
                if !has(modules) && !has(&staged.held) {
                    staged.held.push(module);
                }
            }
            _ => {
                let (shard, _) = self.shard()?;
                shard.hold_module(&module).map_err(|_| Refusal::BadModule)?;
            }
        }
        Ok(identity)
    }

    /// `ravm_release`: declares a release (specification §11): its
    /// number, and the identities of its modules, each loaded or held.
    /// The modules of the standard library are of every release.
    /// The root actors that are started from then on are of the release
    /// of the greatest number.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`] for an input that is not the layout, and
    /// [`Refusal::BadRelease`] for the number 0, a module the instance
    /// has not, two modules of one name, and a number that was declared
    /// with other modules: each changes nothing. After `ravm_open`,
    /// also what a shard that has stopped or failed refuses.
    pub fn release(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        if let State::Over(refusal) = self.state {
            return Err(refusal);
        }
        let mut input = Reader::new(input);
        let number = read(input.uleb32())?;
        let count = usize::try_from(read(input.uleb32())?).map_err(|_| Refusal::BadInput)?;
        // No more than the input can hold.
        if count > input.remaining() / HASH_BYTES {
            return Err(Refusal::BadInput);
        }
        let mut hashes: Vec<Hash> = Vec::with_capacity(count);
        for _ in 0..count {
            hashes.push(read(input.array())?);
        }
        ended(&input)?;
        // The standard library is of the runtime, and of every release:
        // a release names the modules beside it.
        let library: Vec<(Hash, &str)> = ravm_std::MODULES
            .iter()
            .map(|module| (hash(module.bytes), module.name))
            .collect();
        for (identity, _) in &library {
            if !hashes.contains(identity) {
                hashes.push(*identity);
            }
        }
        let State::Before(modules, _, staged) = &mut self.state else {
            let (shard, _) = self.shard()?;
            return shard
                .declare(number, &hashes)
                .map(|()| Vec::new())
                .map_err(|_| Refusal::BadRelease);
        };
        // Held against what the shard will have, as the shard does it.
        if number == BASE {
            return Err(Refusal::BadRelease);
        }
        let mut names: Vec<&str> = Vec::with_capacity(hashes.len());
        for identity in &hashes {
            let name = library
                .iter()
                .find(|(of, _)| of == identity)
                .map(|(_, name)| *name)
                .or_else(|| {
                    modules
                        .iter()
                        .chain(staged.held.iter())
                        .find(|module| module.hash() == identity)
                        .map(Module::name)
                })
                .ok_or(Refusal::BadRelease)?;
            if names.contains(&name) {
                return Err(Refusal::BadRelease);
            }
            names.push(name);
        }
        // No identity is there twice, so the same ones in any order
        // are as many, each among the others.
        let same = |before: &[Hash]| {
            before.len() == hashes.len() && before.iter().all(|one| hashes.contains(one))
        };
        match staged.releases.iter().find(|(other, _)| *other == number) {
            Some((_, before)) if same(before) => {}
            Some(_) => return Err(Refusal::BadRelease),
            None if staged.releases.len() >= MAX_RELEASES => return Err(Refusal::BadRelease),
            None => staged.releases.push((number, hashes)),
        }
        Ok(Vec::new())
    }

    /// `ravm_fetching`: whether the host gives the modules the shard
    /// asks for (contract 07 §3.10): one byte, 1 or 0. With 1 an actor
    /// that calls a closure of a module the shard does not hold waits
    /// for it, and a record of `ravm_take` says which.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], and those of every call after `ravm_open`.
    pub fn fetching(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        match input {
            [fetches @ (0 | 1)] => shard.fetching(*fetches == 1),
            _ => return Err(Refusal::BadInput),
        }
        Ok(Vec::new())
    }

    /// `ravm_absent`: the host has no module of this identity (contract
    /// 07 §3.10): the actors that wait for it go on, to `undef`.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], and those of every call after `ravm_open`.
    pub fn absent(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let hash = <[u8; HASH_BYTES]>::try_from(input).map_err(|_| Refusal::BadInput)?;
        shard.absent(hash);
        Ok(Vec::new())
    }

    /// `ravm_retire`: takes away the releases no actor is of and
    /// forgets the modules none needs then (contract 07 §3.10). The
    /// input is the most rows of actors the shard may read for it. Gives
    /// one byte, 1 if it was done and 0 if nothing was changed, then the
    /// numbers of the releases and the identities of the modules.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], and those of every call after `ravm_open`.
    pub fn retire(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let mut input = Reader::new(input);
        let most = read(input.uleb64())?;
        ended(&input)?;
        let retired = shard.retire(usize::try_from(most).unwrap_or(usize::MAX));
        self.stopped()?;
        let mut out = vec![u8::from(retired.is_some())];
        let retired = retired.unwrap_or_default();
        write_uleb(&mut out, retired.releases.len() as u64);
        for number in retired.releases {
            out.extend_from_slice(&number.to_le_bytes());
        }
        write_uleb(&mut out, retired.modules.len() as u64);
        for hash in retired.modules {
            out.extend_from_slice(&hash);
        }
        Ok(out)
    }

    /// `ravm_resources`: the resources of the deployment as they are
    /// now (contract 09 §9.1), which the shard is given when it is
    /// opened. A second list replaces the first.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`] for a list that is not well formed, which
    /// changes nothing; after `ravm_open`, [`Refusal::BadState`], or
    /// what ended the instance.
    pub fn resources(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let State::Before(_, kept, _) = &mut self.state else {
            return Err(self.shard().err().unwrap_or(Refusal::BadState));
        };
        let mut input = Reader::new(input);
        let mut resources: Vec<Resource> = Vec::new();
        for _ in 0..read(input.uleb64())? {
            let name = text(&mut input)?;
            // In ascending order, so each once.
            if resources
                .last()
                .is_some_and(|last| last.name.as_str() >= name)
            {
                return Err(Refusal::BadInput);
            }
            let kind = Kind::from_number(read(input.u8())?).ok_or(Refusal::BadInput)?;
            let rights = read(input.u8())?;
            let keyed = flag(&mut input)?;
            let scope = bytes(&mut input)?.to_vec();
            let headers = listed(&mut input, MAX_HEADERS)?
                .into_iter()
                .map(|name| read(core::str::from_utf8(name)).map(String::from))
                .collect::<Result<Vec<String>, Refusal>>()?;
            let resource = Resource {
                name: String::from(name),
                kind,
                rights,
                keyed,
                scope,
                headers,
            };
            if !resource.is_well_formed() {
                return Err(Refusal::BadInput);
            }
            resources.push(resource);
        }
        ended(&input)?;
        *kept = resources;
        Ok(Vec::new())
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
        if !matches!(self.state, State::Before(..)) {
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
        let (loaded, resources, staged) = match &mut self.state {
            State::Before(modules, resources, staged) => (
                core::mem::take(modules),
                core::mem::take(resources),
                core::mem::take(staged),
            ),
            _ => (Vec::new(), Vec::new(), Staged::default()),
        };
        for module in library.chain(loaded.into_iter().map(Ok)) {
            let module =
                LoadedModule::load(&module?, id, &mut atoms).map_err(|_| Refusal::BadModule)?;
            release.add(module).map_err(|_| Refusal::BadModule)?;
        }
        // The modules of the releases, and the releases, as they were
        // given: each was held against the others when it was.
        for module in &staged.held {
            let module =
                LoadedModule::load(module, id, &mut atoms).map_err(|_| Refusal::BadModule)?;
            release.hold(module);
        }
        for (number, hashes) in &staged.releases {
            release
                .declare(*number, hashes)
                .map_err(|_| Refusal::BadRelease)?;
        }
        let mut shard = Shard::open(id, config, atoms, release, self.store())?;
        // The resources as they are in this life, and the imports an
        // immediate call reaches, before anything runs (contract 09
        // §9.4).
        read(shard.resources(resources, Box::new(Outside(self.host.clone()))))?;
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
        let (module, function, priority, durable) = head(&mut input)?;
        let arguments = listed(&mut input, 255)?;
        let about = about(&mut input)?;
        let mut arguments = arguments
            .into_iter()
            .map(|document| term(document, shard.atoms(), most))
            .collect::<Result<Vec<Term>, Refusal>>()?;
        if let Some(about) = about {
            let Some(pid) = pid(shard, about) else {
                self.stopped()?;
                return Err(Refusal::NoProc);
            };
            arguments.insert(0, Term::Pid(pid));
        }
        let (Some(module), Some(function)) =
            (shard.atoms().lookup(module), shard.atoms().lookup(function))
        else {
            return Err(Refusal::Undef);
        };
        let made = shard.spawn_durable(module, function, &arguments, priority, durable);
        self.stopped()?;
        self.refused += u64::from(matches!(made, Err(SpawnError::SystemLimit)));
        // A durable spawn is committed, so its record is taken now.
        if durable && made.is_ok() {
            self.news()?;
        }
        Ok(spawned(made)?.serial.get().to_le_bytes().to_vec())
    }

    /// `ravm_start`: an actor made from outside that is granted
    /// resources (contract 09 §2.6, §9.1): its function is given the
    /// Pid of the actor it is about, if there is one, then a map from
    /// the name of each granted resource to its capability, then the
    /// terms. Gives its serial, and how many of the names are not in
    /// the map.
    ///
    /// # Errors
    ///
    /// As [`Runtime::spawn`].
    pub fn start(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, most) = self.shard()?;
        let mut input = Reader::new(input);
        let (module, function, priority, durable) = head(&mut input)?;
        let arguments = listed(&mut input, MAX_START_TERMS)?;
        let names = listed(&mut input, MAX_GRANTS)?
            .into_iter()
            .map(|name| read(core::str::from_utf8(name)))
            .collect::<Result<Vec<&str>, Refusal>>()?;
        let about = about(&mut input)?;
        let arguments = arguments
            .into_iter()
            .map(|document| term(document, shard.atoms(), most))
            .collect::<Result<Vec<Term>, Refusal>>()?;
        let about = match about {
            None => None,
            Some(about) => {
                let Some(pid) = pid(shard, about) else {
                    self.stopped()?;
                    return Err(Refusal::NoProc);
                };
                Some(pid)
            }
        };
        let (Some(module), Some(function)) =
            (shard.atoms().lookup(module), shard.atoms().lookup(function))
        else {
            return Err(Refusal::Undef);
        };
        let made = shard.start_about(
            module, function, about, &arguments, priority, durable, &names,
        );
        self.stopped()?;
        self.refused += u64::from(matches!(made, Err(SpawnError::SystemLimit)));
        // A durable start is committed, so its record is taken now.
        if durable && made.is_ok() {
            self.news()?;
        }
        let (pid, left_out) = spawned(made)?;
        let mut output = pid.serial.get().to_le_bytes().to_vec();
        write_uleb(&mut output, left_out as u64);
        Ok(output)
    }

    /// `ravm_begun`: the host is about to make a request (contract 09
    /// §5.3, §9.3). Gives 1, or 0 if there is no such request any more.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], and those of every call after `ravm_open`.
    pub fn begun(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let mut input = Reader::new(input);
        let reference = number(&mut input)?;
        ended(&input)?;
        let begun = Id::new(shard.id(), reference).is_some_and(|reference| shard.begun(reference));
        self.stopped()?;
        Ok(vec![u8::from(begun)])
    }

    /// `ravm_result`: the result of a request, `{ok, Value}` or
    /// `{error, Reason}` (contract 09 §9.3). Gives 1 if the reply was
    /// delivered, and 0 if the request is not there any more. A result
    /// that is longer than a message may be is taken as `{error,
    /// too_large}`.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], also for a term that is no result and for
    /// one of a request of the class Once that is not begun;
    /// [`Refusal::BadTerm`]; and those of every call after `ravm_open`.
    pub fn result(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, most) = self.shard()?;
        let mut input = Reader::new(input);
        let reference = number(&mut input)?;
        let document = bytes(&mut input)?;
        ended(&input)?;
        let result = if document.len().saturating_sub(1) > most {
            let too_large = || Term::tuple(vec![Term::atom("error")?, Term::atom("too_large")?]);
            too_large().ok_or(Refusal::SystemLimit)?
        } else {
            term(document, shard.atoms(), most)?
        };
        let Some(reference) = Id::new(shard.id(), reference) else {
            return Ok(vec![0]);
        };
        let given = shard.result(reference, &result);
        self.stopped()?;
        match given {
            Ok(delivered) => Ok(vec![u8::from(delivered)]),
            Err(ResultError::BadInput) => Err(Refusal::BadInput),
            Err(ResultError::Stopped) => Err(Refusal::Stopped),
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
        self.refused += u64::from(matches!(
            sent,
            Err(SendError::SystemLimit | SendError::MailboxFull)
        ));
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
        // The actors a loss of the memory would end, for a host that
        // gives memory back by ending the instance (specification §7.6).
        write_uleb(&mut output, shard.volatile() as u64);
        Ok(output)
    }

    /// `ravm_levels`: the levels the build runs at, the oldest and the
    /// newest (contract 10 §6.2). Before `ravm_open` and after it.
    ///
    /// # Errors
    ///
    /// None.
    pub fn levels(&mut self) -> Result<Vec<u8>, Refusal> {
        let mut output = Vec::new();
        write_uleb(&mut output, u64::from(LEVELS.0));
        write_uleb(&mut output, u64::from(LEVELS.1));
        Ok(output)
    }

    /// `ravm_busy`: what the shard says of its load (contract 10 §3.1).
    /// It changes nothing and reads no row.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadState`] before `ravm_open`, and
    /// [`Refusal::Stopped`].
    pub fn busy(&mut self) -> Result<Vec<u8>, Refusal> {
        let refused = self.refused;
        let (shard, _) = self.shard()?;
        let busy = shard.busy();
        let (full, bad) = shard.dropped();
        let mut output = Vec::new();
        write_uleb(&mut output, busy.runnable as u64);
        let since = busy
            .since
            .map_or(-1, |since| i64::try_from(since).unwrap_or(i64::MAX));
        output.extend_from_slice(&since.to_le_bytes());
        write_uleb(&mut output, busy.requests as u64);
        write_uleb(&mut output, refused);
        write_uleb(&mut output, full);
        write_uleb(&mut output, bad);
        Ok(output)
    }

    /// `ravm_tracing`: turns the trace on and off (contract 10 §5.1).
    /// `what: u8`, a set of kinds of record, and a count of at most 64
    /// with that many `serial: u64`, the actors that are traced alone.
    /// It holds for this instance and changes nothing the shard does:
    /// no input.
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`] for a kind there is none of, more actors
    /// than 64 or a serial of 0, and those of every call after
    /// `ravm_open`.
    pub fn tracing(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let mut input = Reader::new(input);
        let what = read(input.u8())?;
        let count = read(usize::try_from(read(input.uleb64())?))?;
        if what & !trace::ALL != 0 || count > trace::MAX_TRACED {
            return Err(Refusal::BadInput);
        }
        let mut only = Vec::with_capacity(count);
        for _ in 0..count {
            only.push(NonZeroU64::new(number(&mut input)?).ok_or(Refusal::BadInput)?);
        }
        ended(&input)?;
        if !shard.tracing(what, &only) {
            return Err(Refusal::BadInput);
        }
        Ok(Vec::new())
    }

    /// `ravm_trace`: the records of the trace since the last call
    /// (contract 10 §5.2): how many were dropped, and the records in
    /// the order they were made. No input, and no transaction.
    ///
    /// # Errors
    ///
    /// Those of every call after `ravm_open`.
    pub fn trace(&mut self) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let (lost, records) = shard.traced();
        let mut out = Vec::new();
        write_uleb(&mut out, lost);
        let serial = |out: &mut Vec<u8>, serial: NonZeroU64| {
            out.extend_from_slice(&serial.get().to_le_bytes());
        };
        for record in records {
            match record {
                Traced::Time(now) => {
                    out.push(0x01);
                    let now = i64::try_from(now).unwrap_or(i64::MAX);
                    out.extend_from_slice(&now.to_le_bytes());
                }
                Traced::Slice {
                    serial: actor,
                    reductions,
                    beyond,
                } => {
                    out.push(0x02);
                    serial(&mut out, actor);
                    write_uleb(&mut out, reductions);
                    write_uleb(&mut out, beyond);
                }
                Traced::Turn {
                    serial: actor,
                    turn,
                    outcome,
                    reductions,
                } => {
                    out.push(0x03);
                    serial(&mut out, actor);
                    write_uleb(&mut out, turn);
                    out.push(outcome);
                    write_uleb(&mut out, reductions);
                }
                Traced::Sent {
                    from,
                    shard,
                    to,
                    bytes,
                } => {
                    out.push(0x04);
                    serial(&mut out, from);
                    out.extend_from_slice(&shard.to_le_bytes());
                    serial(&mut out, to);
                    write_uleb(&mut out, bytes as u64);
                }
                Traced::Taken {
                    serial: actor,
                    bytes,
                } => {
                    out.push(0x05);
                    serial(&mut out, actor);
                    write_uleb(&mut out, bytes as u64);
                }
                Traced::Arrived {
                    shard,
                    to,
                    bytes,
                    delivered,
                } => {
                    out.push(0x06);
                    out.extend_from_slice(&shard.to_le_bytes());
                    serial(&mut out, to);
                    write_uleb(&mut out, bytes as u64);
                    out.push(u8::from(!delivered));
                }
                Traced::Call {
                    serial: actor,
                    function,
                    reference,
                } => {
                    out.push(0x07);
                    serial(&mut out, actor);
                    out.push(function);
                    out.extend_from_slice(&reference.to_le_bytes());
                }
                Traced::Reply {
                    serial: actor,
                    reference,
                    ok,
                } => {
                    out.push(0x08);
                    serial(&mut out, actor);
                    out.extend_from_slice(&reference.to_le_bytes());
                    out.push(u8::from(ok));
                }
                Traced::Exit { serial: actor, how } => {
                    out.push(0x09);
                    serial(&mut out, actor);
                    out.push(how);
                }
            }
        }
        Ok(out)
    }

    /// `ravm_inspect`: what an actor of the shard is, or with the serial
    /// 0 the shard (contract 10 §4.5). It is no input and writes
    /// nothing, but that an actor it had to read and could not ends by
    /// that: the call then answers [`Refusal::NoProc`].
    ///
    /// # Errors
    ///
    /// [`Refusal::BadInput`], [`Refusal::NoProc`] when no such actor is
    /// alive, [`Refusal::Busy`] while the shard recovers, and those of
    /// every call after `ravm_open`.
    pub fn inspect(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let (shard, _) = self.shard()?;
        let mut input = Reader::new(input);
        let serial = number(&mut input)?;
        ended(&input)?;
        if shard.is_recovering() {
            return Err(Refusal::Busy);
        }
        let mut output = Vec::new();
        let Some(serial) = NonZeroU64::new(serial) else {
            let whole = shard.whole();
            for count in [
                u64::from(whole.shard),
                whole.actors,
                whole.max_actors,
                whole.admitted,
                whole.shard_bytes,
                whole.runnable,
                whole.requests,
                u64::from(whole.release),
            ] {
                write_uleb(&mut output, count);
            }
            return Ok(output);
        };
        let seen = shard.inspect(serial);
        let name = seen
            .and_then(|seen| seen.name)
            .and_then(|name| shard.atoms().name(name))
            .map(String::from);
        self.stopped()?;
        let seen = seen.ok_or(Refusal::NoProc)?;
        let priority = match seen.priority {
            Priority::Max => 0,
            Priority::High => 1,
            Priority::Normal => 2,
        };
        output.extend_from_slice(&[seen.status as u8, priority, u8::from(seen.durable)]);
        for count in [
            u64::from(seen.release),
            seen.mailbox,
            seen.mailbox_bytes,
            seen.words,
            seen.links,
            seen.monitors,
        ] {
            write_uleb(&mut output, count);
        }
        match name {
            None => output.push(0),
            Some(name) => {
                output.push(1);
                write_uleb(&mut output, name.len() as u64);
                output.extend_from_slice(name.as_bytes());
            }
        }
        write_uleb(&mut output, seen.requests);
        output.push(u8::from(seen.trap_exit));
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
        if !matches!(self.state, State::Before(..)) {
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
