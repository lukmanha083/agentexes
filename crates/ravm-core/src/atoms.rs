//! A shard's atom table (contract 01 §1.2).
//!
//! Inside a shard an atom is an index into this table. The index never
//! leaves the shard: atoms travel as their names. The table only grows, up
//! to `max_atoms` (contract 02 §6), and it starts with the pre-registered
//! atoms of contract 05 §11 at fixed indices.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use ravm_format::term::MAX_ATOM_BYTES;

/// Default for `max_atoms` (contract 02 §6).
pub const DEFAULT_MAX_ATOMS: usize = 65_536;

/// Indices from here on are never given to an atom of a table. A decoder
/// uses them for the atoms of a document it has not accepted yet
/// ([`crate::rtf::Decode`]).
pub const PENDING_BASE: u32 = 1 << 31;

/// Something that knows the names of atoms by their indices.
pub trait Names {
    /// The name of the atom with index `index`.
    fn name(&self, index: u32) -> Option<&str>;
}

/// Why an atom could not be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AtomError {
    /// The name is empty or longer than 255 bytes.
    #[error("bad_atom")]
    BadName,
    /// The table already holds `max_atoms` atoms.
    #[error("atom_limit")]
    Limit,
}

macro_rules! known_atoms {
    ($($constant:ident = $name:literal,)*) => {
        /// Indices of the pre-registered atoms. They are the same in every
        /// shard.
        pub mod known {
            known_atoms!(@index 0u32; $($constant = $name,)*);
        }

        /// Names of the pre-registered atoms, in index order.
        pub const PRE_REGISTERED: &[&str] = &[$($name),*];
    };
    (@index $index:expr; $constant:ident = $name:literal, $($rest:tt)*) => {
        #[doc = concat!("The atom `", $name, "`.")]
        pub const $constant: u32 = $index;
        known_atoms!(@index $index + 1; $($rest)*);
    };
    (@index $index:expr;) => {};
}

known_atoms! {
    // Values.
    TRUE = "true",
    FALSE = "false",
    OK = "ok",
    ERROR = "error",
    UNDEFINED = "undefined",
    INFINITY = "infinity",
    TIMEOUT = "timeout",
    // Classes, besides `error`.
    EXIT = "exit",
    THROW = "throw",
    // Raised reasons.
    BADARG = "badarg",
    BADARITH = "badarith",
    BADFUN = "badfun",
    BADARITY = "badarity",
    BADMATCH = "badmatch",
    UNDEF = "undef",
    SYSTEM_LIMIT = "system_limit",
    // Exit reasons.
    NORMAL = "normal",
    KILL = "kill",
    KILLED = "killed",
    NOPROC = "noproc",
    NOCATCH = "nocatch",
    HEAP_LIMIT = "heap_limit",
    TURN_LIMIT = "turn_limit",
    MAILBOX_FULL = "mailbox_full",
    OUTBOX_FULL = "outbox_full",
    NAME_CONFLICT = "name_conflict",
    STATE_CORRUPT = "state_corrupt",
    SHARD_RESTART = "shard_restart",
    // Message tags.
    EXIT_TAG = "EXIT",
    DOWN_TAG = "DOWN",
    HOST_REPLY = "host_reply",
    TOO_LARGE = "too_large",
    INVALID_REASON = "invalid_reason",
    // Spawn options.
    DURABLE = "durable",
    PRIORITY = "priority",
    HIGH = "high",
    // The host ABI (contract 09 §11): its functions, in the order of
    // their numbers,
    CLOCK_NOW = "clock.now",
    RANDOM_BYTES = "random.bytes",
    LOG_WRITE = "log.write",
    HTTP_FETCH = "http.fetch",
    R2_GET = "r2.get",
    R2_PUT = "r2.put",
    R2_DELETE = "r2.delete",
    R2_LIST = "r2.list",
    D1_QUERY = "d1.query",
    SANDBOX_EXEC = "sandbox.exec",
    SANDBOX_READ = "sandbox.read",
    SANDBOX_WRITE = "sandbox.write",
    CONTAINER_REQUEST = "container.request",
    // what a call raises,
    DENIED = "denied",
    // the reasons of a reply,
    INTERRUPTED = "interrupted",
    NOT_FOUND = "not_found",
    UNAVAILABLE = "unavailable",
    INVALID = "invalid",
    FAILED = "failed",
    // the keys of its maps,
    METHOD = "method",
    URL = "url",
    PATH = "path",
    HEADERS = "headers",
    BODY = "body",
    STATUS = "status",
    OFFSET = "offset",
    LENGTH = "length",
    FROM = "from",
    LIMIT = "limit",
    KEYS = "keys",
    MORE = "more",
    COLUMNS = "columns",
    ROWS = "rows",
    CHANGES = "changes",
    CMD = "cmd",
    STDIN = "stdin",
    STDOUT = "stdout",
    STDERR = "stderr",
    CODE = "code",
    TRUNCATED = "truncated",
    // and their values.
    DEBUG = "debug",
    INFO = "info",
    WARN = "warn",
    BLOB = "blob",
    EXITED = "exited",
    SIGNALED = "signaled",
    DEADLOCK = "deadlock",
    // What contract 10 adds (§10), after the atoms before it: a reason.
    QUOTA = "quota",
    // Its functions of introspection (§4),
    INSPECT_ACTOR = "inspect.actor",
    INSPECT_SHARD = "inspect.shard",
    // the keys of their maps that were not there,
    RELEASE = "release",
    MAILBOX = "mailbox",
    MAILBOX_BYTES = "mailbox_bytes",
    WORDS = "words",
    LINKS = "links",
    MONITORS = "monitors",
    NAME = "name",
    REQUESTS = "requests",
    TRAP_EXIT = "trap_exit",
    SHARD = "shard",
    ACTORS = "actors",
    MAX_ACTORS = "max_actors",
    ADMITTED = "admitted",
    SHARD_BYTES = "shard_bytes",
    RUNNABLE = "runnable",
    // and their values.
    RUNNING = "running",
    WAITING = "waiting",
    MAX = "max",
}

/// The atoms of one shard.
#[derive(Debug, Clone)]
pub struct AtomTable {
    names: Vec<Box<str>>,
    indices: BTreeMap<Box<str>, u32>,
    max_atoms: usize,
}

impl AtomTable {
    /// A table holding the pre-registered atoms, that can grow to
    /// `max_atoms` atoms in all. A limit below the number of pre-registered
    /// atoms leaves no room for any other.
    #[must_use]
    pub fn new(max_atoms: usize) -> Self {
        let mut table = Self {
            names: Vec::new(),
            indices: BTreeMap::new(),
            max_atoms: max_atoms
                .max(PRE_REGISTERED.len())
                .min(PENDING_BASE as usize),
        };
        for name in PRE_REGISTERED {
            // Cannot fail: the names are valid and the limit allows them.
            let _ = table.intern(name);
        }
        table
    }

    /// The index of `name`, adding it to the table if it is new.
    pub fn intern(&mut self, name: &str) -> Result<u32, AtomError> {
        if let Some(index) = self.indices.get(name) {
            return Ok(*index);
        }
        if name.is_empty() || name.len() > MAX_ATOM_BYTES {
            return Err(AtomError::BadName);
        }
        if self.names.len() >= self.max_atoms {
            return Err(AtomError::Limit);
        }
        let index = u32::try_from(self.names.len()).map_err(|_| AtomError::Limit)?;
        self.names.push(name.into());
        self.indices.insert(name.into(), index);
        Ok(index)
    }

    /// The index of `name`, if the table holds it.
    #[must_use]
    pub fn lookup(&self, name: &str) -> Option<u32> {
        self.indices.get(name).copied()
    }

    /// The name of the atom with index `index`.
    #[must_use]
    pub fn name(&self, index: u32) -> Option<&str> {
        self.names
            .get(usize::try_from(index).ok()?)
            .map(|name| &**name)
    }

    /// How many atoms the table holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Never true: the pre-registered atoms are always present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

impl Names for AtomTable {
    fn name(&self, index: u32) -> Option<&str> {
        AtomTable::name(self, index)
    }
}

impl Default for AtomTable {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ATOMS)
    }
}

impl ravm_format::rtf::AtomTable for AtomTable {
    fn contains(&self, name: &str) -> bool {
        self.indices.contains_key(name)
    }

    fn free_slots(&self) -> usize {
        self.max_atoms.saturating_sub(self.names.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravm_format::rtf::AtomTable as _;

    #[test]
    fn pre_registered_atoms_have_their_fixed_indices() {
        let table = AtomTable::default();
        assert_eq!(table.len(), PRE_REGISTERED.len());
        assert_eq!(table.name(known::TRUE), Some("true"));
        assert_eq!(table.name(known::FALSE), Some("false"));
        assert_eq!(table.name(known::BADARITH), Some("badarith"));
        assert_eq!(table.name(known::EXIT_TAG), Some("EXIT"));
        assert_eq!(table.name(known::HIGH), Some("high"));
        for (index, name) in (0u32..).zip(PRE_REGISTERED) {
            assert_eq!(table.lookup(name), Some(index), "{name}");
        }
        // No name is listed twice.
        let distinct: alloc::collections::BTreeSet<_> = PRE_REGISTERED.iter().collect();
        assert_eq!(distinct.len(), PRE_REGISTERED.len());
    }

    #[test]
    fn interning_is_stable_and_limited() {
        let mut table = AtomTable::new(PRE_REGISTERED.len() + 2);
        assert_eq!(table.free_slots(), 2);
        let first = table.intern("alpha").expect("room");
        assert_eq!(table.intern("alpha"), Ok(first));
        assert_eq!(table.intern("ok"), Ok(known::OK));
        let second = table.intern("beta").expect("room");
        assert_ne!(first, second);
        assert_eq!(table.free_slots(), 0);
        assert_eq!(table.intern("gamma"), Err(AtomError::Limit));
        // A known atom is still found when the table is full.
        assert_eq!(table.intern("beta"), Ok(second));
        assert!(table.contains("beta"));
        assert!(!table.contains("gamma"));
        assert_eq!(table.name(second + 1), None);
    }

    #[test]
    fn names_must_be_1_to_255_bytes() {
        let mut table = AtomTable::default();
        assert_eq!(table.intern(""), Err(AtomError::BadName));
        assert!(table.intern(&"a".repeat(255)).is_ok());
        assert_eq!(table.intern(&"a".repeat(256)), Err(AtomError::BadName));
    }

    #[test]
    fn a_limit_below_the_pre_registered_atoms_leaves_no_room() {
        let mut table = AtomTable::new(0);
        assert_eq!(table.len(), PRE_REGISTERED.len());
        assert_eq!(table.intern("another"), Err(AtomError::Limit));
    }
}
