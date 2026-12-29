//! The native host: one shard over a SQLite file, run until it rests or
//! is told to stop, and taken up again at the next start.
//!
//! What it does at a start:
//!
//! 1. It loads the modules it is given: RASM text from files that end
//!    in `.rasm`, module files otherwise.
//! 2. It opens the store and activates the shard over it (contract 06
//!    §7.1). A shard that has lived before recovers: its durable actors
//!    are there again, and the others have ended (§7.2).
//! 3. If a starting function is named and none was started in this
//!    store before, it spawns that function. That it did is a row of
//!    the host's own (`started` in the table `host`), written in the
//!    transaction of the spawn: a start that was lost before it was
//!    committed is made again, and one that was committed never is. An
//!    actor spawned from outside is volatile: what must go on after a
//!    stop is a durable actor that it spawns. With grants
//!    ([`Options::grants`]) the function is started with a map of the
//!    capabilities of those resources as its one argument (contract 09
//!    §2.6), and gives them on in the arguments of what it spawns.
//! 4. It runs shard slices, and sleeps until the next timeout when
//!    nothing is runnable, until nothing is left to wait for or it has
//!    run as many slices as it may.
//!
//! The host is one of the immediate calls of contract 09 (§4.1): it
//! declares the resources [`RESOURCES`] to every life of the shard, so
//! that a capability a durable actor keeps is good in the next, gives
//! random bytes of the machine, and writes a line of the log out when
//! it is written, which is not taken back when its turn is. It declares
//! no resource of an asynchronous function, so no actor of it asks one.
//!
//! A commit is durable when it returns (contract 06 §2.3, the first
//! case), and the host says nothing of what happened in the shard before
//! the transaction it happened in is committed: what it has written out
//! is in the file.

use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::host::{Host, Kind, Level, Resource};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_core::store::{Row, Store, StoreError};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;

use crate::sqlite::SqliteStore;

/// The time, and waiting for it.
pub trait Clock {
    /// Now, in milliseconds since a moment that is the same at every
    /// start: the shard's timeouts are stored as such times.
    fn now(&mut self) -> u64;
    /// Returns when it is `time`, or later.
    fn wait_until(&mut self, time: u64);
}

/// The clock of the machine: milliseconds since 1970.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&mut self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            })
    }

    fn wait_until(&mut self, time: u64) {
        let now = self.now();
        if time > now {
            std::thread::sleep(Duration::from_millis(time - now));
        }
    }
}

/// The resources this host declares, by their names: those of the
/// immediate functions (contract 09 §4.1).
pub const RESOURCES: [(&str, Kind); 3] = [
    ("clock", Kind::Clock),
    ("random", Kind::Random),
    ("log", Kind::Log),
];

/// The lines of the log that were written and not yet written out.
type Lines = Rc<RefCell<Vec<u8>>>;

/// What the immediate calls of the shard reach (contract 09 §9.2).
#[derive(Debug)]
struct Native {
    lines: Lines,
}

impl Host for Native {
    fn random(&mut self, out: &mut [u8]) {
        // A machine that has no random bytes to give ends the host: no
        // actor is given bytes that could be guessed.
        getrandom::fill(out).expect("the machine gives random bytes");
    }

    fn log(&mut self, level: Level, text: &str) {
        let level = match level {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        };
        // The text is data of the line: what would end it is escaped.
        let line = format!("log {level} {text:?}\n");
        self.lines.borrow_mut().extend_from_slice(line.as_bytes());
    }
}

/// What a start of the host is given.
#[derive(Debug, Clone)]
pub struct Options {
    /// The file of the store.
    pub store: PathBuf,
    /// The files of the modules the shard runs.
    pub modules: Vec<PathBuf>,
    /// The module and the function, of no arguments, that is spawned
    /// if none was started in this store before.
    pub start: Option<(String, String)>,
    /// The names of the resources of [`RESOURCES`] the starting function
    /// is granted. With any, it is a function of one argument, the map
    /// of their capabilities; with none, one of no arguments.
    pub grants: Vec<String>,
    /// How many shard slices are run at most, those of a recovery not
    /// counted. `None`: until the shard rests.
    pub slices: Option<u64>,
    /// The index of the shard.
    pub shard: u32,
    /// The shard's configuration.
    pub config: Config,
}

/// Why the host ended a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rest {
    /// No actor is runnable and none waits with a timeout.
    Rested,
    /// It has run as many shard slices as it may.
    Stopped,
}

/// What a start came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// Why it ended.
    pub rest: Rest,
    /// Whether the starting function was spawned at this start.
    pub started: bool,
    /// How many shard slices it ran, those of a recovery not counted.
    pub slices: u64,
    /// How many actors the shard has.
    pub actors: usize,
}

/// Why the host did not run, or did not go on.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// A file could not be read.
    #[error("{0}: {1}")]
    Read(PathBuf, std::io::Error),
    /// A file is not a module that can be run.
    #[error("{0}: {1}")]
    Module(PathBuf, String),
    /// The file of the store is not one.
    #[error("the store: {0}")]
    Store(#[from] crate::sqlite::OpenError),
    /// The shard was not activated over the store.
    #[error("the shard: {0}")]
    Shard(#[from] ravm_core::shard::OpenError),
    /// The starting function was not spawned.
    #[error("{0}:{1} cannot be started: {2}")]
    Start(String, String, String),
    /// The shard did not take the resources of the host.
    #[error("the resources: {0}")]
    Resources(#[from] ravm_core::host::ResourceError),
    /// The store failed, and the shard has stopped (contract 06 §9.1).
    #[error("the store failed: {0}")]
    Failed(String),
    /// What happened could not be written out.
    #[error("the output: {0}")]
    Output(#[from] std::io::Error),
}

/// The host's own table in the store, and its row that says that the
/// starting function was spawned.
const HOST: &str = "host";
const STARTED: &[u8] = b"started";

/// The store, held by the shard and by the host at once: the host's
/// own row is written in a transaction of the shard's.
#[derive(Debug, Clone)]
struct Shared(Rc<RefCell<SqliteStore>>);

impl Store for Shared {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.borrow().get(table, key)
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.0.borrow_mut().put(table, key, value)
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.0.borrow_mut().delete(table, key)
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.0.borrow_mut().delete_range(table, from, to)
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.0.borrow().next(table, from)
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.0.borrow().prev(table, before)
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        self.0.borrow_mut().commit()
    }
}

/// Why the file at `path` is not a module that can be run.
fn unfit(path: &Path, error: impl ToString) -> HostError {
    HostError::Module(path.to_path_buf(), error.to_string())
}

/// The module in the file at `path`.
fn module(path: &Path) -> Result<Module, HostError> {
    let bytes = std::fs::read(path).map_err(|error| HostError::Read(path.to_path_buf(), error))?;
    if path
        .extension()
        .is_some_and(|extension| extension == "rasm")
    {
        let source = String::from_utf8(bytes).map_err(|error| unfit(path, error))?;
        assemble(&source, DEFAULT_MAX_MODULE_BYTES).map_err(|error| unfit(path, error))
    } else {
        Module::decode(&bytes, DEFAULT_MAX_MODULE_BYTES).map_err(|error| unfit(path, error))
    }
}

/// Writes what happened in the shard, a line for each.
fn tell(shard: &mut Shard, out: &mut Vec<u8>) -> Result<(), HostError> {
    for record in shard.take_records() {
        match record {
            Record::Spawned { pid, durable, .. } => {
                let kind = if durable { "durable" } else { "volatile" };
                writeln!(out, "spawned {} {kind}", pid.serial)?;
            }
            Record::Exited { pid, exit, remains } => match exit {
                Exit::Normal => writeln!(out, "exited {} normal", pid.serial)?,
                Exit::Raised { class, reason } => {
                    match remains.arena().export(reason, shard.atoms()) {
                        Some(reason) => {
                            writeln!(out, "exited {} {class:?} {reason:?}", pid.serial)?;
                        }
                        None => writeln!(out, "exited {} {class:?}", pid.serial)?,
                    }
                }
                Exit::Signal(reason) => match reason.term() {
                    Some(reason) => writeln!(out, "exited {} signal {reason:?}", pid.serial)?,
                    None => writeln!(out, "exited {} signal", pid.serial)?,
                },
                other => writeln!(out, "exited {} {other:?}", pid.serial)?,
            },
            // A shard of this host is alone: nobody gives it a batch.
            // Nor has it resources (contract 09), so no actor of it
            // holds a capability to ask the host with.
            Record::Slice { .. }
            | Record::Applied { .. }
            | Record::Requested(_)
            | Record::Unwanted { .. }
            | Record::Wanted { .. } => {}
        }
    }
    Ok(())
}

/// Runs the shard of `options` over its store until it rests or has run
/// as many slices as it may, and writes what happens to `out`.
///
/// # Errors
///
/// If a module or the store cannot be used, or the store fails.
pub fn run(
    options: &Options,
    clock: &mut dyn Clock,
    out: &mut dyn Write,
) -> Result<Report, HostError> {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    for path in &options.modules {
        let loaded = LoadedModule::load(&module(path)?, options.shard, &mut atoms)
            .map_err(|error| unfit(path, error))?;
        release.add(loaded).map_err(|error| unfit(path, error))?;
    }
    let store = SqliteStore::open(&options.store)?;
    let failure = store.failure();
    // What the engine said, where it said something.
    let failed = || {
        let refused = || String::from("an operation was refused");
        HostError::Failed(failure.message().unwrap_or_else(refused))
    };
    let mut store = Shared(Rc::new(RefCell::new(store)));
    let shard = Shard::open(
        options.shard,
        options.config,
        atoms,
        release,
        Box::new(store.clone()),
    );
    let mut shard = shard.map_err(|error| match error {
        ravm_core::shard::OpenError::Store(_) => failed(),
        other => HostError::Shard(other),
    })?;
    // In every life, before the shard runs (contract 09 §9.4).
    let lines = Lines::default();
    let resources = RESOURCES
        .iter()
        .map(|(name, kind)| Resource::plain(name, *kind))
        .collect();
    let host = Native {
        lines: Rc::clone(&lines),
    };
    shard.resources(resources, Box::new(host))?;
    shard.advance(clock.now());
    let mut started = false;
    if let Some((module, function)) = &options.start
        && store.get(HOST, STARTED).map_err(|_| failed())?.is_none()
    {
        let unstarted = |why: String| HostError::Start(module.clone(), function.clone(), why);
        let names = (shard.atoms().lookup(module), shard.atoms().lookup(function));
        let (Some(module_atom), Some(function_atom)) = names else {
            return Err(unstarted(String::from("undef")));
        };
        // Before anything is started: a name that is none of the host's
        // would be left out of the map without a word.
        if let Some(unknown) = options
            .grants
            .iter()
            .find(|grant| RESOURCES.iter().all(|(name, _)| name != grant))
        {
            return Err(unstarted(format!("{unknown} is no resource of this host")));
        }
        if options.grants.is_empty() {
            shard
                .spawn(module_atom, function_atom, &[], Priority::Normal)
                .map_err(|error| unstarted(error.to_string()))?;
        } else {
            let grants: Vec<&str> = options.grants.iter().map(String::as_str).collect();
            shard
                .start(
                    module_atom,
                    function_atom,
                    &[],
                    Priority::Normal,
                    false,
                    &grants,
                )
                .map_err(|error| unstarted(error.to_string()))?;
        }
        // In the transaction of the spawn, which the next run ends.
        store.put(HOST, STARTED, &[]).map_err(|_| failed())?;
        started = true;
    }
    let mut slices = 0;
    // What happened in a transaction that is not committed yet.
    let mut pending = Vec::new();
    let rest = loop {
        if options.slices.is_some_and(|most| slices >= most) {
            break Rest::Stopped;
        }
        // A recovery is not counted: a start that may run few slices
        // would otherwise never come to run an actor.
        slices += u64::from(!shard.is_recovering());
        let progress = shard.run();
        // A line of the log is written out whatever comes of its turn.
        out.write_all(&lines.take())?;
        tell(&mut shard, &mut pending)?;
        if progress == Progress::Stopped {
            return Err(failed());
        }
        if shard.persist() {
            out.write_all(&pending)?;
            pending.clear();
        }
        if progress == Progress::Idle {
            let Some(time) = shard.next_timer() else {
                break Rest::Rested;
            };
            clock.wait_until(time);
        }
        shard.advance(clock.now());
    };
    if shard.stopped().is_some() {
        return Err(failed());
    }
    Ok(Report {
        rest,
        started,
        slices,
        actors: shard.actors(),
    })
}
