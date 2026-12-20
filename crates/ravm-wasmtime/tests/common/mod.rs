//! The simulation of `ravm-core` as a host can give it through the
//! boundary of contract 07, for either side of it: the runtime in
//! Wasmtime, and the runtime without Wasm.
//!
//! A log of `ravm-core`'s simulation is what is done to a shard by a
//! caller that holds it. A host of the boundary can do less: it has no
//! Pid to give, and it cannot kill an actor, ask one to collect or name
//! one. So an event is **turned into what the boundary has**
//! ([`Replay::apply`]), and the commit sequence is made of what the
//! calls give: every result, every output, what `ravm_take` gave after
//! each, and at the end of each life what the imports were asked for,
//! with a digest of every transaction the host was given.
//!
//! A replay goes on after its shard is lost, as that of `ravm-core`
//! with lives does: the instance is dropped, what was not committed is
//! gone from the store, and the next instance is activated over it
//! (contract 07 §6.4).
//!
//! Used by `tests/wasm.rs` and by `examples/boundary.rs`.
#![allow(dead_code)] // Each user takes a part of this.

#[path = "../../../ravm-core/tests/common/sim.rs"]
pub mod sim;

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;

use ravm_cf::runtime::{BEGAN, ENDED, Refusal};
use ravm_core::shard::Config;
use ravm_core::store::{MemoryStore, Store, TableRow};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::Term;
use ravm_format::wire::{Reader, write_uleb};
use ravm_wasmtime::native::Native;
use ravm_wasmtime::wasm::Module;
use ravm_wasmtime::{Boundary, Error};

use sim::{Event, Fuse, Fused, Log};

/// Actors that stand in for the Pid a host cannot give: each starts
/// the function of the world on itself and what else it was given.
pub const STAND_INS: &str = "
module b abi 1
const #{}
const #{durable => true}

; Spawns w:Function on [Self | Rest], and waits for what comes.
func about/2 export locals 2 stack 5
    ATOM w
    LOAD_LOCAL 0
    SELF
    LOAD_LOCAL 1
    CONS
    CONST 0
    SPAWN
    POP
    ATOM infinity
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end

; The same, with a durable actor.
func durably/2 export locals 2 stack 5
    ATOM w
    LOAD_LOCAL 0
    SELF
    LOAD_LOCAL 1
    CONS
    CONST 1
    SPAWN
    POP
    ATOM infinity
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end
";

/// The module files a shard of the simulation is given: the world, and
/// the stand-ins.
pub fn modules() -> Vec<Vec<u8>> {
    [sim::WORLD, STAND_INS]
        .map(|source| {
            assemble(source, DEFAULT_MAX_MODULE_BYTES)
                .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind))
                .as_bytes()
                .to_vec()
        })
        .to_vec()
}

/// Which side of the boundary a replay runs.
#[derive(Clone, Copy)]
pub enum Side<'a> {
    /// The runtime without Wasm.
    Native,
    /// The module in Wasmtime.
    Wasm(&'a Module),
    /// The runtime without Wasm, with every call written on a tape.
    Taped(&'a Tape),
}

impl Side<'_> {
    /// An instance over `store`.
    pub fn instance(&self, store: Box<dyn Store>) -> Box<dyn Boundary> {
        match self {
            Self::Native => Box::new(Native::new(store)),
            Self::Wasm(module) => Box::new(module.instantiate(store).expect("instantiates")),
            Self::Taped(tape) => {
                if !tape.0.borrow().is_empty() {
                    tape.note(String::from(r#"{"call": "end"}"#));
                }
                Box::new(Taped {
                    inner: Native::new(store),
                    tape: (*tape).clone(),
                })
            }
        }
    }

    /// The store of the instance fails after `writes` more writes and
    /// commits.
    fn fused(&self, writes: u64) {
        if let Self::Taped(tape) = self {
            tape.note(format!(r#"{{"call": "fuse", "writes": {writes}}}"#));
        }
    }
}

/// What a host did and what it was answered, step by step, for a host
/// elsewhere to do again and hold its answers against: each step an
/// object of JSON.
///
/// A step is `{"call": NAME, ...}`: with `"input"` the bytes given, in
/// hexadecimal, and `"now"` the time of `advance`; with `"output"` the
/// bytes a call gave, or with `"result"` the number it returned, which
/// for a call that gives bytes is the code of its refusal. `asked` is
/// what the imports of the instance were asked for until then. Two
/// steps are no call of the boundary: `end`, after which the instance
/// is another, and `fuse`, after which the store of the instance fails
/// once it has taken `writes` more writes and commits.
#[derive(Debug, Clone, Default)]
pub struct Tape(Rc<RefCell<Vec<String>>>);

impl Tape {
    pub fn note(&self, step: String) {
        self.0.borrow_mut().push(step);
    }

    /// The steps so far.
    pub fn steps(&self) -> Vec<String> {
        self.0.borrow().clone()
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The runtime without Wasm, which writes every call on a [`Tape`].
struct Taped {
    inner: Native,
    tape: Tape,
}

impl Taped {
    /// A call that gives bytes.
    fn bytes(
        &mut self,
        call: &str,
        input: Option<&[u8]>,
        result: Result<Vec<u8>, Error>,
    ) -> Result<Vec<u8>, Error> {
        let input = input.map_or_else(String::new, |input| {
            format!(r#""input": "{}", "#, hex(input))
        });
        let came = match &result {
            Ok(output) => format!(r#""output": "{}""#, hex(output)),
            Err(Error::Refused(code)) => format!(r#""result": {code}"#),
            Err(_) => return result,
        };
        self.tape
            .note(format!(r#"{{"call": "{call}", {input}{came}}}"#));
        result
    }

    /// A call that gives a number.
    fn number(&mut self, call: &str, result: Result<i32, Error>) -> Result<i32, Error> {
        if let Ok(number) | Err(Error::Refused(number)) = &result {
            self.tape
                .note(format!(r#"{{"call": "{call}", "result": {number}}}"#));
        }
        result
    }
}

impl Boundary for Taped {
    fn load(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.load(input);
        self.bytes("load", Some(input), result)
    }

    fn open(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.open(input);
        self.bytes("open", Some(input), result)
    }

    fn advance(&mut self, now: i64) -> Result<i32, Error> {
        let result = self.inner.advance(now);
        if let Ok(number) | Err(Error::Refused(number)) = &result {
            self.tape.note(format!(
                r#"{{"call": "advance", "now": {now}, "result": {number}}}"#
            ));
        }
        result
    }

    fn run(&mut self) -> Result<i32, Error> {
        let result = self.inner.run();
        self.number("run", result)
    }

    fn persist(&mut self) -> Result<i32, Error> {
        let result = self.inner.persist();
        self.number("persist", result)
    }

    fn next_timer(&mut self) -> Result<Option<i64>, Error> {
        let result = self.inner.next_timer();
        if let Ok(time) = &result {
            self.tape.note(format!(
                r#"{{"call": "next_timer", "result": {}}}"#,
                time.unwrap_or(-1)
            ));
        }
        result
    }

    fn spawn(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.spawn(input);
        self.bytes("spawn", Some(input), result)
    }

    fn send(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.send(input);
        self.bytes("send", Some(input), result)
    }

    fn whereis(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.whereis(input);
        self.bytes("whereis", Some(input), result)
    }

    fn status(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.inner.status();
        self.bytes("status", None, result)
    }

    fn take(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.inner.take();
        self.bytes("take", None, result)
    }

    fn check_store(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.inner.check_store();
        self.bytes("check_store", None, result)
    }

    fn asked(&self) -> ravm_wasmtime::backing::Asked {
        let asked = self.inner.asked();
        self.tape.note(format!(
            r#"{{"call": "asked", "reads": {}, "commits": {}, "given": "{:016x}"}}"#,
            asked.reads, asked.commits, asked.given
        ));
        asked
    }
}

/// `bytes` of a layout (contract 07 §2.3).
pub fn bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    write_uleb(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// A `term` of an input.
pub fn term(out: &mut Vec<u8>, term: &Term) {
    bytes(
        out,
        &encode_document(term, Context::Storage, usize::MAX).expect("encodes"),
    );
}

/// The input of `ravm_open`.
pub fn opening(shard: u32, now: u64, config: &[(u8, u64)]) -> Vec<u8> {
    let mut input = shard.to_le_bytes().to_vec();
    input.extend_from_slice(&now.to_le_bytes());
    write_uleb(&mut input, config.len() as u64);
    for (id, value) in config {
        input.push(*id);
        write_uleb(&mut input, *value);
    }
    input
}

/// The parameters of contract 07 §3.2 that say `config`. A size is at
/// most 2³² − 1 there, which is no limit.
pub fn parameters(config: &Config) -> Vec<(u8, u64)> {
    let size = |size: usize| (size as u64).min(u64::from(u32::MAX));
    vec![
        (1, config.actor_slice),
        (2, config.shard_slice),
        (3, size(config.max_actors)),
        (4, size(config.actor_words)),
        (5, config.max_turn_reductions),
        (6, size(config.max_message_bytes)),
        (7, size(config.max_mailbox_messages)),
        (8, size(config.max_mailbox_bytes)),
        (9, size(config.max_turn_messages)),
        (10, size(config.max_turn_message_bytes)),
        (11, size(config.max_monitors)),
        (12, size(config.max_state_bytes)),
        (13, size(config.max_loaded)),
        (14, config.passivate_after),
        (15, size(config.shard_bytes)),
    ]
}

/// The input of `ravm_spawn`, at the priority `normal`.
pub fn spawning(module: &str, function: &str, arguments: &[Term]) -> Vec<u8> {
    let mut input = Vec::new();
    bytes(&mut input, module.as_bytes());
    bytes(&mut input, function.as_bytes());
    input.push(2);
    write_uleb(&mut input, arguments.len() as u64);
    for argument in arguments {
        term(&mut input, argument);
    }
    input
}

/// The input of `ravm_send`.
pub fn sending(serial: u64, message: &Term) -> Vec<u8> {
    let mut input = serial.to_le_bytes().to_vec();
    term(&mut input, message);
    input
}

/// The input of `ravm_whereis`.
pub fn asking(name: &str) -> Vec<u8> {
    let mut input = Vec::new();
    bytes(&mut input, name.as_bytes());
    input
}

/// A record of `ravm_take` (contract 07 §3.6).
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Began {
        serial: u64,
        parent: u64,
        durable: bool,
    },
    Ended {
        serial: u64,
        how: u8,
        /// The reason, as the bytes of its document.
        reason: Option<Vec<u8>>,
    },
}

/// The records of an output of `ravm_take`.
pub fn news(output: &[u8]) -> Vec<News> {
    let mut input = Reader::new(output);
    let mut all = Vec::new();
    let number = |input: &mut Reader<'_>| u64::from_le_bytes(input.array().expect("a number"));
    while input.remaining() > 0 {
        match input.u8().expect("a tag") {
            BEGAN => {
                let (serial, parent) = (number(&mut input), number(&mut input));
                let _priority = input.u8().expect("a priority");
                let durable = input.u8().expect("a flag") == 1;
                all.push(News::Began {
                    serial,
                    parent,
                    durable,
                });
            }
            ENDED => {
                let serial = number(&mut input);
                let how = input.u8().expect("how");
                let reason = matches!(how, 1..=3 | 8).then(|| {
                    let length = usize::try_from(input.uleb64().expect("a length")).expect("small");
                    input.bytes(length).expect("a reason").to_vec()
                });
                all.push(News::Ended {
                    serial,
                    how,
                    reason,
                });
            }
            other => panic!("no record begins with {other}"),
        }
    }
    all
}

/// `term` as a host can give it: a Pid is the number of its serial.
fn outside(term: &Term) -> Term {
    match term {
        Term::Pid(pid) => Term::Integer(pid.serial.get().cast_signed()),
        Term::Tuple(tuple) => {
            Term::tuple(tuple.elements().iter().map(outside).collect()).expect("as long")
        }
        Term::List(list) => Term::list(list.elements().iter().map(outside).collect()),
        other => other.clone(),
    }
}

/// Shard slices a replay runs after its last event, at most.
const SETTLE: usize = 20_000;

/// A replay through the boundary: the instance, and the commit sequence
/// so far.
pub struct Replay<'a> {
    side: Side<'a>,
    config: Config,
    /// Opens the store as the next life finds it, with what was not
    /// committed gone. The instance of the last life is dropped before.
    open: Box<dyn FnMut() -> Box<dyn Store> + 'a>,
    instance: Option<Box<dyn Boundary>>,
    modules: Vec<Vec<u8>>,
    pub sequence: Vec<u8>,
    /// The time the host has told.
    now: u64,
    /// The fuse of the store of this life.
    pub fuse: Fuse,
    /// After how many writes each of the next lives fails, the first of
    /// them first. A life beyond these does not fail by itself.
    pub fuses: VecDeque<u64>,
    /// How many instances there were.
    pub lives: u64,
    /// The rows each loss left, if they are kept.
    pub losses: Vec<Vec<TableRow>>,
    keep: bool,
    /// The store, if it is one in memory that keeps a copy of itself at
    /// every commit: what a loss leaves is held against that.
    watched: Option<MemoryStore>,
    /// The actors `ravm_take` said began and did not say ended.
    alive: BTreeSet<u64>,
    /// How many actors ended in each way.
    pub ends: [u64; 11],
}

impl<'a> Replay<'a> {
    /// A replay of `side` whose lives find their store by `open`. With
    /// `keep`, the rows each loss left are kept.
    pub fn new(
        side: Side<'a>,
        config: Config,
        fuses: &[u64],
        keep: bool,
        open: impl FnMut() -> Box<dyn Store> + 'a,
    ) -> Self {
        Self::watching(side, config, fuses, keep, None, open)
    }

    /// A replay over a new store in memory, which keeps what its losses
    /// left. Each loss must leave what the last commit left: the store
    /// is given whole transactions only (contract 07 §4.3).
    pub fn in_memory(side: Side<'a>, config: Config, fuses: &[u64], store: &MemoryStore) -> Self {
        store.keep_committed();
        let watched = Some(store.clone());
        Self::watching(side, config, fuses, true, watched, sim::memory(store))
    }

    fn watching(
        side: Side<'a>,
        config: Config,
        fuses: &[u64],
        keep: bool,
        watched: Option<MemoryStore>,
        open: impl FnMut() -> Box<dyn Store> + 'a,
    ) -> Self {
        let mut replay = Self {
            side,
            config,
            open: Box::new(open),
            instance: None,
            modules: modules(),
            sequence: Vec::new(),
            now: 0,
            fuse: Fuse::default(),
            fuses: fuses.iter().copied().collect(),
            lives: 0,
            losses: Vec::new(),
            keep,
            watched,
            alive: BTreeSet::new(),
            ends: [0; 11],
        };
        replay.activate();
        replay
    }

    fn number(&mut self, value: u64) {
        self.sequence.extend_from_slice(&value.to_le_bytes());
    }

    fn output(&mut self, output: &[u8]) {
        self.number(output.len() as u64);
        self.sequence.extend_from_slice(output);
    }

    fn instance(&mut self) -> &mut dyn Boundary {
        &mut **self.instance.as_mut().expect("an instance")
    }

    /// What the imports of the life that ends here were asked for.
    fn asked(&mut self) {
        if let Some(instance) = &self.instance {
            let asked = instance.asked();
            self.sequence.push(6);
            self.number(asked.reads);
            self.number(asked.commits);
            self.number(asked.given);
        }
    }

    /// Drops the instance, and activates the next over what was
    /// committed.
    fn activate(&mut self) {
        loop {
            self.asked();
            // Dropped before the store is opened again: a file is the
            // store of one shard at a time.
            self.instance = None;
            let fuse = self.fuses.pop_front();
            self.fuse = Fuse::default();
            if let Some(writes) = fuse {
                self.fuse.fail_after(writes);
            }
            let store = (self.open)();
            if self.keep && self.lives > 0 {
                let rows = sim::stored(&*store);
                if let Some(watched) = &self.watched {
                    assert!(
                        Some(&rows) == watched.committed().as_ref(),
                        "a loss left a part of a transaction"
                    );
                }
                self.losses.push(rows);
            }
            self.lives += 1;
            let mut instance = self.side.instance(Box::new(Fused::new(store, &self.fuse)));
            if let Some(writes) = fuse {
                self.side.fused(writes);
            }
            for module in &self.modules {
                instance.load(module).expect("loads");
            }
            let input = opening(sim::SHARD, self.now, &parameters(&self.config));
            let opened = instance.open(&input);
            self.instance = Some(instance);
            match opened {
                Ok(output) => {
                    self.sequence.push(4);
                    self.output(&output);
                    break;
                }
                // The activation is a transaction too, and was cut off.
                Err(Error::Refused(code)) if code == Refusal::Stopped.code() && fuse.is_some() => {
                    self.sequence.push(5);
                }
                Err(error) => panic!("the store a life left is not activated: {error}"),
            }
        }
        self.took();
    }

    /// Takes what left the shard, and goes on with another instance if
    /// this one has stopped.
    fn took(&mut self) -> bool {
        let taken = self.instance().take().expect("is answered");
        for record in news(&taken) {
            match record {
                News::Began { serial, .. } => assert!(self.alive.insert(serial), "{serial} twice"),
                News::Ended { serial, how, .. } => {
                    self.alive.remove(&serial);
                    self.ends[usize::from(how)] += 1;
                }
            }
        }
        self.output(&taken);
        let stopped = self.instance().status() == Err(Error::Refused(Refusal::Stopped.code()));
        if stopped {
            self.activate();
        }
        stopped
    }

    /// Adds what a call came to, and what left the shard by it. Whether
    /// the shard stopped.
    fn came_to(&mut self, result: Result<Vec<u8>, Error>) -> bool {
        match result {
            Ok(output) => {
                self.number(0);
                self.output(&output);
            }
            Err(Error::Refused(code)) => self.number(u64::from(code.cast_unsigned())),
            Err(error) => panic!("{error}"),
        }
        self.took()
    }

    /// The same of a call that gives a number.
    fn counted(&mut self, result: Result<i32, Error>) -> (i32, bool) {
        let number = match result {
            Ok(number) => number,
            Err(Error::Refused(code)) => code,
            Err(error) => panic!("{error}"),
        };
        self.number(u64::from(number.cast_unsigned()));
        (number, self.took())
    }

    /// The actor an event about `serial` is about: after a loss one of
    /// those there are, since a later life issues far larger serials
    /// than a log names (contract 06 §6.3).
    fn about(&self, serial: u64) -> u64 {
        if self.lives > 1 && !self.alive.is_empty() {
            let nth = usize::try_from(serial).expect("a small serial") % self.alive.len();
            return *self.alive.iter().nth(nth).expect("one of them");
        }
        serial
    }

    /// Spawns `module:function` from outside, as an event. Gives the
    /// serial.
    pub fn spawn(&mut self, module: &str, function: &str, arguments: &[Term]) -> Option<u64> {
        self.sequence.push(0);
        let result = self
            .instance()
            .spawn(&spawning(module, function, arguments));
        let serial = result
            .as_ref()
            .ok()
            .map(|output| u64::from_le_bytes(output[..].try_into().expect("a serial")));
        self.came_to(result);
        serial
    }

    /// Does to the shard what a host can do of `event`:
    ///
    /// - a spawn whose first argument is a Pid is a spawn of a stand-in
    ///   ([`STAND_INS`]), which is that Pid; any other Pid is the number
    ///   of its serial;
    /// - a kill is `ravm_status`, a request to collect is
    ///   `ravm_persist`, and a name given is `ravm_whereis` of it.
    pub fn apply(&mut self, event: &Event) {
        self.sequence.push(0);
        match event {
            Event::Spawn(function, arguments) => {
                let (function, arguments, durable) = match (*function, &arguments[..]) {
                    ("durable", [Term::Atom(function), list]) => {
                        let arguments = match list {
                            Term::List(list) => list.elements().to_vec(),
                            _ => Vec::new(),
                        };
                        (function.as_str().to_owned(), arguments, true)
                    }
                    _ => ((*function).to_owned(), arguments.clone(), false),
                };
                let name = Term::atom(&function).expect("an atom");
                let input = match (&arguments[..], durable) {
                    ([Term::Pid(_), rest @ ..], durable) => {
                        let rest = Term::list(rest.iter().map(outside).collect());
                        let stand_in = if durable { "durably" } else { "about" };
                        spawning("b", stand_in, &[name, rest])
                    }
                    (arguments, true) => {
                        let list = Term::list(arguments.iter().map(outside).collect());
                        spawning("w", "durable", &[name, list])
                    }
                    (arguments, false) => {
                        let arguments: Vec<Term> = arguments.iter().map(outside).collect();
                        spawning("w", &function, &arguments)
                    }
                };
                let result = self.instance().spawn(&input);
                self.came_to(result);
            }
            Event::Send(serial, message) => {
                let input = sending(self.about(*serial), &outside(message));
                let result = self.instance().send(&input);
                self.came_to(result);
            }
            Event::Kill(_) => {
                let result = self.instance().status();
                self.came_to(result);
            }
            Event::Collect(_) => {
                let result = self.instance().persist();
                self.counted(result);
            }
            Event::Register(name, _) => {
                let result = self.instance().whereis(&asking(name));
                self.came_to(result);
            }
            Event::Advance(by) => {
                self.now += by;
                let now = self.now.cast_signed();
                let result = self.instance().advance(now);
                self.counted(result);
            }
            Event::Run(slices) => {
                for _ in 0..*slices {
                    let result = self.instance().run();
                    if self.counted(result) != (1, false) {
                        break;
                    }
                }
            }
            Event::Crash => {
                self.activate();
            }
            Event::Fail(writes) => {
                self.fuse.fail_after(*writes);
                self.side.fused(*writes);
            }
        }
    }

    /// Runs until nothing is runnable and no timeout is left, or
    /// [`SETTLE`] shard slices have been run. Returns whether it came to
    /// rest.
    pub fn settle(&mut self) -> bool {
        for _ in 0..SETTLE {
            let result = self.instance().run();
            match self.counted(result) {
                (_, true) | (1, false) => continue,
                (0, false) => {}
                (code, false) => panic!("a run gave {code}"),
            }
            let Some(time) = self.instance().next_timer().expect("is answered") else {
                return true;
            };
            self.now = self.now.max(time.cast_unsigned());
            let now = self.now.cast_signed();
            let result = self.instance().advance(now);
            self.counted(result);
        }
        false
    }

    /// The end of a log: whether the shard came to rest, what it is,
    /// the time, and what its imports were asked for.
    pub fn finish(mut self) -> Self {
        let rested = self.settle();
        self.sequence.push(u8::from(rested));
        let status = self.instance().status().expect("is answered");
        self.output(&status);
        let now = self.now;
        self.number(now);
        self.asked();
        self
    }
}

/// Replays `log` to its end through `side`, over a store in memory.
pub fn run<'a>(side: Side<'a>, log: &Log, store: &MemoryStore) -> Replay<'a> {
    let mut replay = Replay::in_memory(side, log.config, &[], store);
    for event in &log.events {
        replay.apply(event);
    }
    replay.finish()
}
