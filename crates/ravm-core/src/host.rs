//! Host calls and capabilities (contract 09).
//!
//! A program reaches what is outside its shard through `HOST_CALL`, and
//! every host function takes a capability first (09 A1). A capability
//! names a [`Resource`] that the deployment declares; a shard is given
//! the list before it runs ([`crate::shard::Shard::resources`]) and
//! grants a resource to a root actor it starts
//! ([`crate::shard::Shard::start`]).
//!
//! Of the functions of contract 09 §4 the immediate ones are here:
//! `clock.now`, `random.bytes` and `log.write`. The clock is the shard's
//! own time; the other two reach a [`Host`] during the instruction.
//!
//! What is not here yet: the asynchronous functions, and the rows of the
//! table `capability` (09 §7.1). Until those rows are written a
//! capability is good for the life of the shard's memory: one that a
//! durable actor kept across a loss names nothing, and a call with it is
//! `denied`.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt::Debug;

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

const MAX_NAME_BYTES: usize = 64;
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
    ClockNow,
    RandomBytes,
    LogWrite,
}

impl Function {
    /// The function of this name that this build has: the asynchronous
    /// ones are not built yet, and a module that names one is refused
    /// (contract 03 §5.2).
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "clock.now" => Self::ClockNow,
            "random.bytes" => Self::RandomBytes,
            "log.write" => Self::LogWrite,
            _ => return None,
        })
    }

    /// How many arguments it takes, the capability among them.
    pub(crate) fn arity(self) -> u32 {
        match self {
            Self::ClockNow => 1,
            Self::RandomBytes => 2,
            Self::LogWrite => 3,
        }
    }

    /// The kind of resource its capability must be of.
    pub(crate) fn kind(self) -> Kind {
        match self {
            Self::ClockNow => Kind::Clock,
            Self::RandomBytes => Kind::Random,
            Self::LogWrite => Kind::Log,
        }
    }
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
            let has_key = matches!(resource.kind, Kind::Http | Kind::Container | Kind::Sandbox);
            if resource.name.is_empty()
                || resource.name.len() > MAX_NAME_BYTES
                || resource.rights > 3
                || resource.scope.len() > MAX_SCOPE_BYTES
                || resource.headers.len() > MAX_HEADERS
                || (resource.keyed && !has_key)
            {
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

    /// Notes that the capability `serial` is that of `name`.
    pub(crate) fn grant(&mut self, name: &str, serial: u64) {
        self.by_serial.insert(serial, String::from(name));
        self.by_name.insert(String::from(name), serial);
    }

    /// Whether the capability `serial` of this shard has a resource of
    /// `kind` in this life (09 §3.2): one that was never granted, or
    /// whose resource is gone or of another kind, has not.
    pub(crate) fn allows(&self, serial: u64, kind: Kind) -> bool {
        self.by_serial
            .get(&serial)
            .and_then(|name| self.resources.get(name))
            .is_some_and(|resource| resource.kind == kind)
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
