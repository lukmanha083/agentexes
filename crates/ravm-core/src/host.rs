//! Host calls and capabilities (contract 09).
//!
//! A program reaches what is outside its shard through `HOST_CALL`, and
//! every host function takes a capability first (09 A1). A capability
//! names a [`Resource`] that the deployment declares; a shard is given
//! the list before it runs ([`crate::shard::Shard::resources`]) and
//! grants a resource to a root actor it starts
//! ([`crate::shard::Shard::start`]).
//!
//! Of the functions of contract 09 §4 the immediate ones are
//! `clock.now`, `random.bytes` and `log.write`. The clock is the shard's
//! own time; the other two reach a [`Host`] during the instruction.
//!
//! The asynchronous ones are those of `http`, `r2`, `d1`, `sandbox` and
//! `container`:
//! the instruction checks its arguments against the resource (`check`)
//! and makes a [`Request`], which the shard holds from the commit of its
//! turn until its one reply (09 §3.4).
//!
//! Which capability a shard made for which name is in its table
//! `capability` (09 §7.1), so one that a durable actor kept is the same
//! term, of the same name, in every life of its shard.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt::Debug;
use core::num::NonZeroU64;

use ravm_format::term::Id;
use ravm_format::wire::{Reader, write_uleb};

use crate::arena::{Arena, BinaryView, View};
use crate::atoms::known;
use crate::shard::Priority;
use crate::word::Word;

/// The version of the host ABI a module names in its Meta section
/// (contract 03 §2.2).
pub const ABI: u32 = 1;

/// The most names of resources a shard grants (09 §6,
/// `max_capabilities`).
pub const MAX_CAPABILITIES: usize = 1024;
/// The most bytes `random.bytes` gives in one call (09 §4.1).
pub const MAX_RANDOM_BYTES: usize = 1024;
/// The most bytes of a line of the log (09 §4.1).
pub const MAX_LOG_BYTES: usize = 4096;
/// The most resources a start is granted (09 §2.6).
pub const MAX_GRANTS: usize = 32;

/// The most bytes of the URL of a request (09 §2.1).
pub const MAX_URL_BYTES: usize = 8192;
/// The most bytes of a key or a prefix of a bucket (09 §4.3).
pub const MAX_KEY_BYTES: usize = 1024;
/// The most headers of a request, and the most bytes of their names and
/// values together (09 §4.2).
pub const MAX_REQUEST_HEADERS: usize = 64;
/// See [`MAX_REQUEST_HEADERS`].
pub const MAX_HEADER_BYTES: usize = 16 << 10;
/// The most parameters of a statement (09 §4.4).
pub const MAX_PARAMS: usize = 100;
/// The time a request has when its `Opts` name none, and the most they
/// may name, in milliseconds (09 §5.4).
pub const DEFAULT_TIMEOUT: u64 = 30_000;
/// See [`DEFAULT_TIMEOUT`].
pub const MAX_TIMEOUT: u64 = 300_000;
/// The same of a command of a sandbox (09 §5.4).
pub const DEFAULT_EXEC_TIMEOUT: u64 = 60_000;
/// See [`DEFAULT_EXEC_TIMEOUT`].
pub const MAX_EXEC_TIMEOUT: u64 = 600_000;
/// The time of a request to a Container when it names none, and the
/// greatest it may name, in milliseconds (09 §5.4).
pub const DEFAULT_CONTAINER_TIMEOUT: u64 = 60_000;
/// See [`DEFAULT_CONTAINER_TIMEOUT`].
pub const MAX_CONTAINER_TIMEOUT: u64 = 900_000;
/// The most bytes of the path of a file of a sandbox (09 §4.5).
pub const MAX_PATH_BYTES: usize = 1024;

const MAX_NAME_BYTES: usize = 64;
const MAX_METHOD_BYTES: usize = 16;
const MAX_HEADER_NAME_BYTES: usize = 256;
const MAX_LIST: i64 = 1000;
const READ: u8 = 1;
const WRITE: u8 = 2;
const MAX_SCOPE_BYTES: usize = 1024;
const MAX_HEADERS: usize = 16;

/// What sort of thing a resource is (09 §1), by its number at the
/// boundary (09 §9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// The shard's time.
    Clock = 1,
    /// The host's source of randomness.
    Random = 2,
    /// The operator's log.
    Log = 3,
    /// A prefix of URLs.
    Http = 4,
    /// A bucket and a prefix of its keys.
    R2 = 5,
    /// A database.
    D1 = 6,
    /// Sandboxes, by a prefix of their names.
    Sandbox = 7,
    /// Containers of one class, by a prefix of their names.
    Container = 8,
    /// What the actors of the shard and the shard are (contract 10 §4).
    Inspect = 9,
}

impl Kind {
    /// The kind with this number.
    #[must_use]
    pub fn from_number(number: u8) -> Option<Self> {
        Some(match number {
            1 => Self::Clock,
            2 => Self::Random,
            3 => Self::Log,
            4 => Self::Http,
            5 => Self::R2,
            6 => Self::D1,
            7 => Self::Sandbox,
            8 => Self::Container,
            9 => Self::Inspect,
            _ => return None,
        })
    }
}

/// A resource of the deployment (09 §2.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    /// Its name: 1 to 64 bytes, unique in the list.
    pub name: String,
    /// What it is.
    pub kind: Kind,
    /// 1 for `read`, 2 for `write`, 3 for both.
    pub rights: u8,
    /// Whether its service recognises the key of a request (09 §5.2).
    pub keyed: bool,
    /// The part of its kind's things it covers: at most 1,024 bytes.
    pub scope: Vec<u8>,
    /// The names of the headers the host adds, at most 16. Never their
    /// values.
    pub headers: Vec<String>,
}

impl Resource {
    /// A resource of a kind that has no scope and needs no right.
    #[must_use]
    pub fn plain(name: &str, kind: Kind) -> Self {
        Self {
            name: String::from(name),
            kind,
            rights: 0,
            keyed: false,
            scope: Vec::new(),
            headers: Vec::new(),
        }
    }

    /// Whether it is a resource a deployment can declare (09 §2.1):
    /// its name, rights, scope and headers are within their bounds, and
    /// its scope is one of its kind.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        let has_key = matches!(self.kind, Kind::Http | Kind::Container | Kind::Sandbox);
        !self.name.is_empty()
            && self.name.len() <= MAX_NAME_BYTES
            && self.rights <= 3
            && self.scope.len() <= MAX_SCOPE_BYTES
            && self.headers.len() <= MAX_HEADERS
            && (has_key || !self.keyed)
            // No right, no scope (10 §8).
            && (self.kind != Kind::Inspect || self.rights == 0)
            // A prefix of URLs that cannot be continued into another
            // host or another directory (09 §2.1).
            && match self.kind {
                Kind::Http => {
                    is_url(&self.scope)
                        && self.scope.ends_with(b"/")
                        && !self.scope.contains(&b'?')
                        && !self.scope.iter().any(u8::is_ascii_uppercase)
                }
                // Kinds that have no scope.
                Kind::Clock | Kind::Random | Kind::Log | Kind::D1 | Kind::Inspect => {
                    self.scope.is_empty()
                }
                _ => true,
            }
    }
}

/// Why a list of resources is not one (09 §9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ResourceError {
    /// A name is empty, too long, or there twice; a scope or the headers
    /// are past their bounds; `rights` is above 3; or `keyed` is set for
    /// a kind that has no key.
    #[error("bad_input")]
    Malformed,
}

/// How urgent a line of the log is (09 §4.1), by its number at the
/// boundary (09 §9.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// `debug`.
    Debug = 0,
    /// `info`.
    Info = 1,
    /// `warn`.
    Warn = 2,
    /// `error`.
    Error = 3,
}

/// What an immediate host function reaches during its instruction
/// (contract 05 §9, 09 §9.2). Neither call fails, waits, or touches the
/// store.
///
/// A shard gives the same commit sequence for the same events only if
/// its host gives the same bytes: a host for tests is seeded.
pub trait Host: Debug {
    /// Fills `out` with random bytes, fit for secrets.
    fn random(&mut self, out: &mut [u8]);
    /// Takes a line of the log. `text` is data of the line, never lines
    /// of its own.
    fn log(&mut self, level: Level, text: &str);
}

/// A host function (09 §4), in the order of their numbers (09 §11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Function {
    ClockNow = 1,
    RandomBytes = 2,
    LogWrite = 3,
    HttpFetch = 4,
    R2Get = 5,
    R2Put = 6,
    R2Delete = 7,
    R2List = 8,
    D1Query = 9,
    SandboxExec = 10,
    SandboxRead = 11,
    SandboxWrite = 12,
    /// A request to a Container, as one of HTTP (09 §4.6).
    ContainerRequest = 13,
    /// What an actor of the shard is (contract 10 §4).
    InspectActor = 14,
    /// What the shard is.
    InspectShard = 15,
}

impl Function {
    /// The function of this name, if there is one: a module that names
    /// another is refused (contract 03 §5.2).
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "clock.now" => Self::ClockNow,
            "random.bytes" => Self::RandomBytes,
            "log.write" => Self::LogWrite,
            "http.fetch" => Self::HttpFetch,
            "r2.get" => Self::R2Get,
            "r2.put" => Self::R2Put,
            "r2.delete" => Self::R2Delete,
            "r2.list" => Self::R2List,
            "d1.query" => Self::D1Query,
            "sandbox.exec" => Self::SandboxExec,
            "sandbox.read" => Self::SandboxRead,
            "sandbox.write" => Self::SandboxWrite,
            "container.request" => Self::ContainerRequest,
            "inspect.actor" => Self::InspectActor,
            "inspect.shard" => Self::InspectShard,
            _ => return None,
        })
    }

    /// The function with this number (09 §9.3).
    fn numbered(number: u8) -> Option<Self> {
        Some(match number {
            1 => Self::ClockNow,
            2 => Self::RandomBytes,
            3 => Self::LogWrite,
            4 => Self::HttpFetch,
            5 => Self::R2Get,
            6 => Self::R2Put,
            7 => Self::R2Delete,
            8 => Self::R2List,
            9 => Self::D1Query,
            10 => Self::SandboxExec,
            11 => Self::SandboxRead,
            12 => Self::SandboxWrite,
            13 => Self::ContainerRequest,
            14 => Self::InspectActor,
            15 => Self::InspectShard,
            _ => return None,
        })
    }

    /// How many arguments it takes, the capability among them.
    pub(crate) fn arity(self) -> u32 {
        match self {
            Self::ClockNow | Self::InspectShard => 1,
            Self::RandomBytes | Self::InspectActor => 2,
            Self::LogWrite | Self::HttpFetch | Self::R2Get | Self::R2Delete | Self::R2List => 3,
            Self::R2Put
            | Self::D1Query
            | Self::SandboxExec
            | Self::SandboxRead
            | Self::ContainerRequest => 4,
            Self::SandboxWrite => 5,
        }
    }

    /// The kind of resource its capability must be of.
    pub(crate) fn kind(self) -> Kind {
        match self {
            Self::ClockNow => Kind::Clock,
            Self::RandomBytes => Kind::Random,
            Self::LogWrite => Kind::Log,
            Self::HttpFetch => Kind::Http,
            Self::R2Get | Self::R2Put | Self::R2Delete | Self::R2List => Kind::R2,
            Self::D1Query => Kind::D1,
            Self::SandboxExec | Self::SandboxRead | Self::SandboxWrite => Kind::Sandbox,
            Self::ContainerRequest => Kind::Container,
            Self::InspectActor | Self::InspectShard => Kind::Inspect,
        }
    }

    /// Whether its result is the term the instruction pushes (09 §3.3):
    /// the others give a Reference and reply by a message (§3.4).
    pub(crate) fn is_immediate(self) -> bool {
        matches!(
            self,
            Self::ClockNow
                | Self::RandomBytes
                | Self::LogWrite
                | Self::InspectActor
                | Self::InspectShard
        )
    }
}

/// Where an actor is in its shard's schedule (contract 10 §4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It is the actor that asks.
    Running = 0,
    /// It is in a run queue.
    Runnable = 1,
    /// It waits: in a receive, or for a module in its turn.
    Waiting = 2,
}

/// What a shard says of one of its actors (contract 10 §4.2): counts,
/// sizes and states, and nothing an actor holds. All of it follows from
/// what the shard was given, and none of it from what is in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// Where it is in the schedule.
    pub status: Standing,
    /// Its priority.
    pub priority: Priority,
    /// Whether it is durable.
    pub durable: bool,
    /// The release it was bound to at its last commit.
    pub release: u32,
    /// The messages that were sent to it and that no turn of its own
    /// that committed has taken, and their bytes.
    pub mailbox: u64,
    /// See `mailbox`.
    pub mailbox_bytes: u64,
    /// The words of its terms and frames that are in use.
    pub words: u64,
    /// The actors it is linked with.
    pub links: u64,
    /// The monitors it holds.
    pub monitors: u64,
    /// The name it holds, an atom of the shard.
    pub name: Option<u32>,
    /// Its unanswered requests.
    pub requests: u64,
    /// Whether it traps exits.
    pub trap_exit: bool,
}

/// What a shard says of itself (contract 10 §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Whole {
    /// Its number.
    pub shard: u32,
    /// The actors that are alive, and the most it has.
    pub actors: u64,
    /// See `actors`.
    pub max_actors: u64,
    /// What spawning and sending are held against, in bytes, and the
    /// most of it.
    pub admitted: u64,
    /// See `admitted`.
    pub shard_bytes: u64,
    /// The actors in its run queues.
    pub runnable: u64,
    /// The unanswered requests of host calls.
    pub requests: u64,
    /// The greatest release that is declared.
    pub release: u32,
}

/// What a process in front of a call of introspection asks of its shard
/// ([`crate::interp::Outcome::Asks`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    Actor(NonZeroU64),
    Shard,
}

/// What it is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Told {
    /// `None` when no such actor is alive.
    Actor(Option<Seen>),
    Shard(Whole),
}

/// What a shard has of the resources of its deployment: the list of this
/// life, the capabilities it has granted, and the host.
#[derive(Debug, Default)]
pub(crate) struct Grants {
    resources: BTreeMap<String, Resource>,
    /// The name each capability was granted for, by its serial.
    by_serial: BTreeMap<u64, String>,
    /// The serial of the capability of each name that was granted.
    by_name: BTreeMap<String, u64>,
    host: Option<Box<dyn Host>>,
}

impl Grants {
    /// Takes the list of this life and its host.
    pub(crate) fn set(
        &mut self,
        resources: Vec<Resource>,
        host: Box<dyn Host>,
    ) -> Result<(), ResourceError> {
        let mut list = BTreeMap::new();
        for resource in resources {
            if !resource.is_well_formed() {
                return Err(ResourceError::Malformed);
            }
            if list.insert(resource.name.clone(), resource).is_some() {
                return Err(ResourceError::Malformed);
            }
        }
        self.resources = list;
        self.host = Some(host);
        Ok(())
    }

    /// Whether the list has a resource of this name.
    pub(crate) fn declares(&self, name: &str) -> bool {
        self.resources.contains_key(name)
    }

    /// The serial of the capability of `name`, if it was granted.
    pub(crate) fn serial(&self, name: &str) -> Option<u64> {
        self.by_name.get(name).copied()
    }

    /// Whether one more name can be granted (09 §2.2).
    pub(crate) fn has_room(&self) -> bool {
        self.by_name.len() < MAX_CAPABILITIES
    }

    /// The capabilities that were granted, in the order of their
    /// serials, each with its name.
    pub(crate) fn granted(&self) -> impl Iterator<Item = (u64, &str)> {
        self.by_serial
            .iter()
            .map(|(serial, name)| (*serial, name.as_str()))
    }

    /// Notes that the capability `serial` is that of `name`.
    pub(crate) fn grant(&mut self, name: &str, serial: u64) {
        self.by_serial.insert(serial, String::from(name));
        self.by_name.insert(String::from(name), serial);
    }

    /// Whether the capability `serial` of this shard has a resource of
    /// `kind` in this life (09 §3.2): one that was never granted, or
    /// whose resource is gone or of another kind, has not.
    pub(crate) fn allows(&self, serial: u64, kind: Kind) -> bool {
        self.resource(serial, kind).is_some()
    }

    /// The resource of `kind` that the capability `serial` of this shard
    /// has in this life.
    pub(crate) fn resource(&self, serial: u64, kind: Kind) -> Option<&Resource> {
        self.by_serial
            .get(&serial)
            .and_then(|name| self.resources.get(name))
            .filter(|resource| resource.kind == kind)
    }

    /// The host. There is one whenever a capability is allowed, since a
    /// list comes with its host.
    pub(crate) fn host(&mut self) -> Option<&mut (dyn Host + 'static)> {
        self.host.as_deref_mut()
    }
}

/// The lines a [`Seeded`] host was given, in their order.
pub type Lines = Rc<RefCell<Vec<(Level, String)>>>;

/// A host for tests and for replaying a log of events: its random bytes
/// follow from a seed, so the same events give the same run, and it keeps
/// the lines of the log for the test to read. **Never the host of a
/// deployment**: its bytes can be predicted.
#[derive(Debug)]
pub struct Seeded {
    state: u64,
    lines: Lines,
}

impl Seeded {
    /// A host that begins at `seed`, and the lines it will be given.
    #[must_use]
    pub fn new(seed: u64) -> (Self, Lines) {
        let lines = Lines::default();
        (
            Self {
                state: seed,
                lines: Rc::clone(&lines),
            },
            lines,
        )
    }

    /// SplitMix64.
    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

impl Host for Seeded {
    fn random(&mut self, out: &mut [u8]) {
        for chunk in out.chunks_mut(8) {
            let bytes = self.next().to_le_bytes();
            for (byte, random) in chunk.iter_mut().zip(bytes) {
                *byte = random;
            }
        }
    }

    fn log(&mut self, level: Level, text: &str) {
        self.lines.borrow_mut().push((level, String::from(text)));
    }
}

/// What is promised of a request whose shard lost its memory before it
/// was answered (09 §5.2), by its number at the boundary (09 §9.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// It is made again.
    Again = 0,
    /// It is asked again, with its key.
    Keyed = 1,
    /// It is made if it was not begun, and answered `interrupted` if it
    /// was.
    Once = 2,
}

/// What an asynchronous host call asks of the host (09 §3.4): held by
/// the shard from the commit of its turn until its one reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The Reference the call gave: the reply names it.
    pub reference: Id,
    /// The actor that asked.
    pub actor: Id,
    /// The number of its turn, and the place of the call among the
    /// asynchronous calls of that turn, from 0 (contract 05 §9).
    pub turn: u64,
    /// See `turn`.
    pub index: u32,
    /// The function, by its number (09 §11).
    pub function: u8,
    /// What is promised of it after a loss.
    pub class: Class,
    /// Whether the host said it was about to make it (09 §5.3).
    pub begun: bool,
    /// The time of the shard at or after which it is timed out.
    pub until: u64,
    /// The name of the resource.
    pub name: String,
    /// The arguments after the capability, each a term of the External
    /// context (contract 02 §5), one after the other.
    pub arguments: Vec<u8>,
}

impl Request {
    /// Its idempotency key (09 §5.1). A host puts before it what makes
    /// it unique among every store that reaches the same service.
    #[must_use]
    pub fn key(&self) -> String {
        format!(
            "s{}.a{}.t{}.c{}",
            self.actor.shard, self.actor.serial, self.turn, self.index
        )
    }

    /// How many arguments follow the capability.
    #[must_use]
    pub fn arguments(&self) -> u32 {
        Function::numbered(self.function).map_or(0, |function| function.arity() - 1)
    }

    /// The value of its row of `host_call` (09 §7.2).
    pub(crate) fn row(&self) -> Vec<u8> {
        let mut row = Vec::new();
        write_uleb(&mut row, self.actor.serial.get());
        write_uleb(&mut row, self.turn);
        write_uleb(&mut row, u64::from(self.index));
        row.extend_from_slice(&[self.function, self.class as u8, u8::from(self.begun)]);
        write_uleb(&mut row, self.until);
        write_uleb(&mut row, self.name.len() as u64);
        row.extend_from_slice(self.name.as_bytes());
        row.extend_from_slice(&self.arguments);
        row
    }

    /// The request of the row `value` under the Reference `reference`
    /// of the shard `shard`, if it is one. The arguments are taken as
    /// they are: they were encoded by this shard.
    pub(crate) fn read(shard: u32, reference: u64, value: &[u8]) -> Option<Self> {
        let id = |serial: u64| Id::new(shard, serial);
        let mut reader = Reader::new(value);
        let actor = id(reader.uleb64().ok()?)?;
        let turn = reader.uleb64().ok()?;
        let index = reader.uleb32().ok()?;
        let [function, class, begun] = reader.array().ok()?;
        let function = Function::numbered(function).filter(|function| !function.is_immediate())?;
        let class = match class {
            0 => Class::Again,
            1 => Class::Keyed,
            2 => Class::Once,
            _ => return None,
        };
        if begun > 1 {
            return None;
        }
        let until = reader.uleb64().ok()?;
        let length = usize::try_from(reader.uleb32().ok()?).ok()?;
        if length == 0 || length > MAX_NAME_BYTES {
            return None;
        }
        let name = core::str::from_utf8(reader.bytes(length).ok()?).ok()?;
        let arguments = reader.bytes(reader.remaining()).ok()?;
        Some(Self {
            reference: id(reference)?,
            actor,
            turn,
            index,
            function: function as u8,
            class,
            begun: begun == 1,
            until,
            name: String::from(name),
            arguments: arguments.to_vec(),
        })
    }
}

/// Why an asynchronous call is not made (09 §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flaw {
    /// An argument has not the type or the bounds the function asks.
    BadArg,
    /// The capability has no resource of the function's kind, the
    /// resource has not the right, or the call is outside its scope.
    Denied,
}

/// What `check` found of a call that may be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Checked {
    pub(crate) class: Class,
    /// The time the request has, in milliseconds.
    pub(crate) timeout: u64,
}

/// The bytes of a binary of at most `most` bytes.
fn bytes(arena: &Arena, word: Word, most: usize) -> Option<Vec<u8>> {
    match arena.view(word) {
        View::Binary(binary) if binary.len() <= most => Some(binary.iter().collect()),
        _ => None,
    }
}

fn binary(arena: &Arena, word: Word) -> Option<BinaryView<'_>> {
    match arena.view(word) {
        View::Binary(binary) => Some(binary),
        _ => None,
    }
}

/// The entries of a map whose keys are all atoms among `allowed`.
fn entries(arena: &Arena, word: Word, allowed: &[u32]) -> Option<Vec<(u32, Word)>> {
    let View::Map(map) = arena.view(word) else {
        return None;
    };
    if map.keys.len() > allowed.len() {
        return None;
    }
    map.keys
        .iter()
        .zip(map.values)
        .map(|(key, value)| match arena.view(*key) {
            View::Atom(key) if allowed.contains(&key) => Some((key, *value)),
            _ => None,
        })
        .collect()
}

fn entry(entries: &[(u32, Word)], key: u32) -> Option<Word> {
    entries
        .iter()
        .find(|(found, _)| *found == key)
        .map(|(_, value)| *value)
}

/// The `Opts` of a call (09 §5.4): its time, and the other keys that
/// its function allows.
fn opts(arena: &Arena, word: Word, others: &[u32]) -> Option<(u64, Vec<(u32, Word)>)> {
    timed(arena, word, others, DEFAULT_TIMEOUT, MAX_TIMEOUT)
}

/// [`opts`] of a function whose time is `default` when none is named
/// and `most` at most.
fn timed(
    arena: &Arena,
    word: Word,
    others: &[u32],
    default: u64,
    most: u64,
) -> Option<(u64, Vec<(u32, Word)>)> {
    let mut allowed = alloc::vec![known::TIMEOUT];
    allowed.extend_from_slice(others);
    let entries = entries(arena, word, &allowed)?;
    let timeout = match entry(&entries, known::TIMEOUT) {
        None => default,
        Some(word) => match arena.view(word) {
            View::Integer(time) => u64::try_from(time)
                .ok()
                .filter(|time| (1..=most).contains(time))?,
            _ => return None,
        },
    };
    Some((timeout, entries))
}

/// The name of a sandbox or of a Container (09 §4.5, §4.6): 1 to 64
/// bytes of letters, digits, `_` and `-`.
fn sandbox(arena: &Arena, word: Word, scanned: &mut usize) -> Option<Vec<u8>> {
    let name = bytes(arena, word, MAX_NAME_BYTES)?;
    *scanned += name.len();
    let fits = !name.is_empty()
        && name
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    fits.then_some(name)
}

/// The path of a file of a sandbox (09 §4.5): text within its bound.
fn path(arena: &Arena, word: Word, scanned: &mut usize) -> Option<()> {
    let path = bytes(arena, word, MAX_PATH_BYTES)?;
    *scanned += path.len();
    core::str::from_utf8(&path).ok()?;
    Some(())
}

/// Whether `url` is one a request may name (09 §2.1): absolute and of
/// `https`, of visible ASCII, with a host, no user part and no
/// fragment, and a path in which nothing is or could be decoded into a
/// dot segment or another boundary.
fn is_url(url: &[u8]) -> bool {
    let Some(rest) = url.strip_prefix(b"https://") else {
        return false;
    };
    if url.len() > MAX_URL_BYTES || !url.iter().all(|byte| (0x21..=0x7E).contains(byte)) {
        return false;
    }
    if rest.contains(&b'#') {
        return false;
    }
    let end = rest
        .iter()
        .position(|byte| matches!(byte, b'/' | b'?'))
        .unwrap_or(rest.len());
    let (authority, rest) = rest.split_at(end);
    // A host, and not a port alone.
    if authority.is_empty()
        || authority.starts_with(b":")
        || authority.contains(&b'@')
        || authority.contains(&b'\\')
    {
        return false;
    }
    is_path(rest)
}

/// Whether the path of `rest`, a path with what may follow it of a
/// URL, has nothing that is or could be decoded into a dot segment or
/// another boundary (09 §2.1).
fn is_path(rest: &[u8]) -> bool {
    let path = rest.split(|byte| *byte == b'?').next().unwrap_or(rest);
    let escaped = path.windows(3).any(|window| {
        window[0] == b'%'
            && matches!(
                (window[1], window[2].to_ascii_lowercase()),
                (b'2', b'e' | b'f') | (b'5', b'c')
            )
    });
    !escaped
        && !path.contains(&b'\\')
        && !path
            .split(|byte| *byte == b'/')
            .any(|segment| segment == b"." || segment == b"..")
}

/// The method of a request, `GET` when it names none: 1 to 16
/// upper-case letters of ASCII (09 §4.2).
fn method(arena: &Arena, request: &[(u32, Word)]) -> Option<Vec<u8>> {
    match entry(request, known::METHOD) {
        None => Some(b"GET".to_vec()),
        Some(word) => bytes(arena, word, MAX_METHOD_BYTES)
            .filter(|method| !method.is_empty())
            .filter(|method| method.iter().all(u8::is_ascii_uppercase)),
    }
}

/// The headers of a request: a list of `{Name, Value}`, both Binaries
/// without a control byte, within the bounds, and none of a name the
/// host adds itself (09 §4.2).
fn headers(
    arena: &Arena,
    mut list: Word,
    resource: Option<&Resource>,
    scanned: &mut usize,
) -> Option<()> {
    let (mut count, mut held) = (0, 0usize);
    let clean = |bytes: &[u8]| bytes.iter().all(|byte| *byte >= 0x20 && *byte != 0x7F);
    // The letters of a name (RFC 9110 §5.6.2): nothing a host could
    // trim or fold into another name.
    let token = |bytes: &[u8]| {
        bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(byte))
    };
    loop {
        let (head, tail) = match arena.view(list) {
            View::Nil => return Some(()),
            View::List { head, tail } => (head, tail),
            _ => return None,
        };
        count += 1;
        let View::Tuple([name, value]) = arena.view(head) else {
            return None;
        };
        let name = bytes(arena, *name, MAX_HEADER_NAME_BYTES)?;
        let value = bytes(arena, *value, MAX_HEADER_BYTES)?;
        let both = name.len().saturating_add(value.len());
        held = held.saturating_add(both);
        // Counted before they are looked at, so that what is refused
        // is charged too.
        *scanned = scanned.saturating_add(both);
        if count > MAX_REQUEST_HEADERS
            || held > MAX_HEADER_BYTES
            || name.is_empty()
            || !token(&name)
            || !clean(&value)
            || name.eq_ignore_ascii_case(b"idempotency-key")
            || resource.is_some_and(|resource| {
                resource
                    .headers
                    .iter()
                    .any(|added| name.eq_ignore_ascii_case(added.as_bytes()))
            })
        {
            return None;
        }
        list = tail;
    }
}

/// The parameters of a statement: a list of at most [`MAX_PARAMS`], each
/// an Integer, a Float, a Binary, `{blob, Binary}` or `undefined` (09
/// §4.4).
fn params(arena: &Arena, mut list: Word) -> bool {
    let mut count = 0;
    loop {
        let (head, tail) = match arena.view(list) {
            View::Nil => return true,
            View::List { head, tail } => (head, tail),
            _ => return false,
        };
        count += 1;
        let is_one = match arena.view(head) {
            View::Integer(_) | View::Float(_) | View::Binary(_) | View::Atom(known::UNDEFINED) => {
                true
            }
            View::Tuple([tag, blob]) => {
                matches!(arena.view(*tag), View::Atom(known::BLOB))
                    && binary(arena, *blob).is_some()
            }
            _ => false,
        };
        if count > MAX_PARAMS || !is_one {
            return false;
        }
        list = tail;
    }
}

/// Holds the arguments of the asynchronous `function` after its
/// capability against what the function asks, and then against
/// `resource`, which is that of the capability if it has one of the
/// function's kind (09 §3.2): the types and bounds first, then the
/// resource, its right and its scope. Gives the class and the time of
/// the request, and how many bytes were looked at, which the caller
/// charges; all of that is bounded, whatever the arguments hold.
pub(crate) fn check(
    arena: &Arena,
    function: Function,
    resource: Option<&Resource>,
    arguments: &[Word],
) -> (Result<Checked, Flaw>, usize) {
    let mut scanned = 0;
    let found = (|| {
        // What the resource must allow: a right, and bytes its scope
        // begins.
        let (timeout, right, inside, class): (u64, u8, Vec<u8>, Option<Class>) =
            match (function, arguments) {
                (Function::HttpFetch, [request, options]) => {
                    let request = entries(
                        arena,
                        *request,
                        &[known::METHOD, known::URL, known::HEADERS, known::BODY],
                    )?;
                    let method = method(arena, &request)?;
                    let url = bytes(arena, entry(&request, known::URL)?, MAX_URL_BYTES)?;
                    scanned += url.len();
                    if !is_url(&url) {
                        return None;
                    }
                    if let Some(list) = entry(&request, known::HEADERS) {
                        headers(arena, list, resource, &mut scanned)?;
                    }
                    if let Some(body) = entry(&request, known::BODY) {
                        binary(arena, body)?;
                    }
                    let (timeout, _) = opts(arena, *options, &[])?;
                    let reads = method == b"GET" || method == b"HEAD";
                    // Keyed or Once by the resource, which is looked
                    // at below.
                    let class = reads.then_some(Class::Again);
                    (timeout, if reads { READ } else { WRITE }, url, class)
                }
                (Function::R2Get | Function::R2Delete | Function::R2List, [key, options]) => {
                    let key = bytes(arena, *key, MAX_KEY_BYTES)?;
                    scanned += key.len();
                    core::str::from_utf8(&key).ok()?;
                    let others: &[u32] = match function {
                        Function::R2Get => &[known::OFFSET, known::LENGTH],
                        Function::R2List => &[known::FROM, known::LIMIT],
                        _ => &[],
                    };
                    let (timeout, options) = opts(arena, *options, others)?;
                    for (name, value) in options {
                        let fits = match (name, arena.view(value)) {
                            (known::TIMEOUT, _) => true,
                            (known::OFFSET | known::LENGTH, View::Integer(count)) => count >= 0,
                            (known::LIMIT, View::Integer(count)) => (1..=MAX_LIST).contains(&count),
                            (known::FROM, _) => {
                                let from = bytes(arena, value, MAX_KEY_BYTES)?;
                                scanned += from.len();
                                core::str::from_utf8(&from).is_ok()
                            }
                            _ => false,
                        };
                        if !fits {
                            return None;
                        }
                    }
                    let right = if function == Function::R2Delete {
                        WRITE
                    } else {
                        READ
                    };
                    (timeout, right, key, Some(Class::Again))
                }
                (Function::R2Put, [key, body, options]) => {
                    let key = bytes(arena, *key, MAX_KEY_BYTES)?;
                    scanned += key.len();
                    core::str::from_utf8(&key).ok()?;
                    binary(arena, *body)?;
                    let (timeout, _) = opts(arena, *options, &[])?;
                    (timeout, WRITE, key, Some(Class::Again))
                }
                (Function::D1Query, [sql, list, options]) => {
                    if binary(arena, *sql)?.is_empty() || !params(arena, *list) {
                        return None;
                    }
                    let (timeout, _) = opts(arena, *options, &[])?;
                    (timeout, WRITE, Vec::new(), Some(Class::Once))
                }
                (Function::SandboxExec, [name, request, options]) => {
                    let name = sandbox(arena, *name, &mut scanned)?;
                    let request =
                        entries(arena, *request, &[known::CMD, known::STDIN, known::LIMIT])?;
                    binary(arena, entry(&request, known::CMD)?)?;
                    if let Some(stdin) = entry(&request, known::STDIN) {
                        binary(arena, stdin)?;
                    }
                    if let Some(limit) = entry(&request, known::LIMIT)
                        && !matches!(arena.view(limit), View::Integer(limit) if limit >= 1)
                    {
                        return None;
                    }
                    let (timeout, _) =
                        timed(arena, *options, &[], DEFAULT_EXEC_TIMEOUT, MAX_EXEC_TIMEOUT)?;
                    // Keyed or Once by the resource.
                    (timeout, WRITE, name, None)
                }
                (Function::SandboxRead, [name, file, options]) => {
                    let name = sandbox(arena, *name, &mut scanned)?;
                    path(arena, *file, &mut scanned)?;
                    let (timeout, _) = opts(arena, *options, &[])?;
                    (timeout, READ, name, Some(Class::Again))
                }
                (Function::SandboxWrite, [name, file, body, options]) => {
                    let name = sandbox(arena, *name, &mut scanned)?;
                    path(arena, *file, &mut scanned)?;
                    binary(arena, *body)?;
                    let (timeout, _) = opts(arena, *options, &[])?;
                    (timeout, WRITE, name, Some(Class::Again))
                }
                (Function::ContainerRequest, [name, request, options]) => {
                    let name = sandbox(arena, *name, &mut scanned)?;
                    let request = entries(
                        arena,
                        *request,
                        &[known::METHOD, known::PATH, known::HEADERS, known::BODY],
                    )?;
                    let method = method(arena, &request)?;
                    let path = bytes(arena, entry(&request, known::PATH)?, MAX_URL_BYTES)?;
                    scanned += path.len();
                    let fits = path.starts_with(b"/")
                        && path.iter().all(|byte| (0x21..=0x7E).contains(byte))
                        && !path.contains(&b'#')
                        && is_path(&path);
                    if !fits {
                        return None;
                    }
                    if let Some(list) = entry(&request, known::HEADERS) {
                        headers(arena, list, resource, &mut scanned)?;
                    }
                    if let Some(body) = entry(&request, known::BODY) {
                        binary(arena, body)?;
                    }
                    let (timeout, _) = timed(
                        arena,
                        *options,
                        &[],
                        DEFAULT_CONTAINER_TIMEOUT,
                        MAX_CONTAINER_TIMEOUT,
                    )?;
                    let reads = method == b"GET" || method == b"HEAD";
                    // Keyed or Once by the resource.
                    let class = reads.then_some(Class::Again);
                    (timeout, if reads { READ } else { WRITE }, name, class)
                }
                _ => return None,
            };
        Some(match resource {
            Some(resource)
                if resource.rights & right != 0 && inside.starts_with(&resource.scope) =>
            {
                let class = class.unwrap_or(if resource.keyed {
                    Class::Keyed
                } else {
                    Class::Once
                });
                Ok(Checked { class, timeout })
            }
            _ => Err(Flaw::Denied),
        })
    })();
    (found.unwrap_or(Err(Flaw::BadArg)), scanned)
}
