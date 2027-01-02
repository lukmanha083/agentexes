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
//! A plan of several shards (`net`) is replayed by `across`: every shard
//! a replay of this file, and the batches and answers carried between
//! them by the calls of contract 08 §10.
//!
//! Used by `tests/wasm.rs` and by `examples/boundary.rs`.
#![allow(dead_code)] // Each user takes a part of this.

#[path = "../../../ravm-core/tests/common/sim.rs"]
pub mod sim;

/// The plans of several shards, and the simulation of them without
/// the boundary.
#[path = "../../../ravm-core/tests/common/net.rs"]
pub mod net;

pub mod across;
pub mod conformance;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use ravm_cf::runtime::{APPLIED, BEGAN, ENDED, REQUESTED, Refusal, UNWANTED, WANTED};
use ravm_core::host::Resource;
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

/// The module files of these sources.
pub fn assembled(sources: &[&str]) -> Vec<Vec<u8>> {
    sources
        .iter()
        .map(|source| {
            assemble(source, DEFAULT_MAX_MODULE_BYTES)
                .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind))
                .as_bytes()
                .to_vec()
        })
        .collect()
}

/// The module files a shard of the simulation is given: the world, and
/// the stand-ins.
pub fn modules() -> Vec<Vec<u8>> {
    assembled(&[sim::WORLD, STAND_INS])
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
    /// The same as one shard of several, whose steps say which.
    TapedAs(&'a Tape, u32),
}

impl Side<'_> {
    /// This side for the shard `shard` of several: a tape says which
    /// shard a step is of.
    pub fn of(self, shard: u32) -> Self {
        match self {
            Self::Taped(tape) => Self::TapedAs(tape, shard),
            other => other,
        }
    }

    /// The tape of this side, as its steps are written.
    fn tape(&self) -> Option<Tape> {
        match self {
            Self::Taped(tape) => Some((*tape).clone()),
            Self::TapedAs(tape, shard) => Some(Tape(tape.0.clone(), Some(*shard))),
            Self::Native | Self::Wasm(_) => None,
        }
    }

    /// An instance over `store`.
    pub fn instance(&self, store: Box<dyn Store>) -> Box<dyn Boundary> {
        match self {
            Self::Native => Box::new(Native::new(store)),
            Self::Wasm(module) => Box::new(module.instantiate(store).expect("instantiates")),
            Self::Taped(_) | Self::TapedAs(..) => {
                let tape = self.tape().expect("taped");
                if tape.begun() {
                    tape.note(String::from(r#"{"call": "end"}"#));
                }
                Box::new(Taped {
                    inner: Native::new(store),
                    tape,
                })
            }
        }
    }

    /// The store of the instance fails after `writes` more writes and
    /// commits.
    fn fused(&self, writes: u64) {
        if let Some(tape) = self.tape() {
            tape.note(format!(r#"{{"call": "fuse", "writes": {writes}}}"#));
        }
    }

    /// The store of the instance fails no more.
    fn mended(&self) {
        if let Some(tape) = self.tape() {
            tape.note(String::from(r#"{"call": "fuse"}"#));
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
/// for a call that gives bytes is the code of its refusal. The `input`
/// of `batch` is its peer, an index of 32 bits, little-endian. `asked` is
/// what the imports of the instance were asked for until then. Two
/// steps are no call of the boundary: `end`, after which the instance
/// is another, and `fuse`, after which the store of the instance fails
/// once it has taken `writes` more writes and commits, and without
/// `writes` no more.
///
/// The tape of several shards has `"shard": NUMBER` first in every
/// step: the instance the step is of, and `end` ends that one.
#[derive(Debug, Clone, Default)]
pub struct Tape(Rc<RefCell<Vec<String>>>, Option<u32>);

impl Tape {
    /// What every step of this tape's shard begins with.
    fn prefix(&self) -> String {
        self.1.map_or_else(
            || String::from("{"),
            |shard| format!(r#"{{"shard": {shard}, "#),
        )
    }

    pub fn note(&self, step: String) {
        let step = format!("{}{}", self.prefix(), &step[1..]);
        self.0.borrow_mut().push(step);
    }

    /// Whether a step of this tape's shard is written.
    fn begun(&self) -> bool {
        let prefix = self.prefix();
        self.0.borrow().iter().any(|step| step.starts_with(&prefix))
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

    fn hold(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.hold(input);
        self.bytes("hold", Some(input), result)
    }

    fn release(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.release(input);
        self.bytes("release", Some(input), result)
    }

    fn open(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.open(input);
        self.bytes("open", Some(input), result)
    }

    fn resources(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.resources(input);
        self.bytes("resources", Some(input), result)
    }

    fn start(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.start(input);
        self.bytes("start", Some(input), result)
    }

    fn begun(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.begun(input);
        self.bytes("begun", Some(input), result)
    }

    fn result(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.result(input);
        self.bytes("result", Some(input), result)
    }

    fn fetching(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.fetching(input);
        self.bytes("fetching", Some(input), result)
    }

    fn absent(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.absent(input);
        self.bytes("absent", Some(input), result)
    }

    fn retire(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.retire(input);
        self.bytes("retire", Some(input), result)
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

    fn inspect(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.inspect(input);
        self.bytes("inspect", Some(input), result)
    }

    fn tracing(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.tracing(input);
        self.bytes("tracing", Some(input), result)
    }

    fn trace(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.inner.trace();
        self.bytes("trace", None, result)
    }

    fn status(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.inner.status();
        self.bytes("status", None, result)
    }

    fn take(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.inner.take();
        self.bytes("take", None, result)
    }

    fn channels(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.inner.channels();
        self.bytes("channels", None, result)
    }

    // No replay asks for the levels: they are of the build, not of a run.
    fn levels(&mut self) -> Result<Vec<u8>, Error> {
        self.inner.levels()
    }

    fn busy(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.inner.busy();
        self.bytes("busy", None, result)
    }

    fn batch(&mut self, peer: u32) -> Result<Vec<u8>, Error> {
        // The peer as an input: an index of 32 bits, little-endian.
        let result = self.inner.batch(peer);
        self.bytes("batch", Some(&peer.to_le_bytes()), result)
    }

    fn acked(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.acked(input);
        self.bytes("acked", Some(input), result)
    }

    fn deliver(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.inner.deliver(input);
        self.bytes("deliver", Some(input), result)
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
        (16, size(config.max_outbox_messages)),
        (17, size(config.max_outbox_bytes)),
    ]
}

/// The input of `ravm_spawn`, at the priority `normal`.
pub fn spawning(module: &str, function: &str, arguments: &[Term]) -> Vec<u8> {
    spawning_as(module, function, arguments, false)
}

/// The input of `ravm_spawn`, for a durable actor when `durable`.
pub fn spawning_as(module: &str, function: &str, arguments: &[Term], durable: bool) -> Vec<u8> {
    let mut input = Vec::new();
    bytes(&mut input, module.as_bytes());
    bytes(&mut input, function.as_bytes());
    input.push(2);
    input.push(u8::from(durable));
    write_uleb(&mut input, arguments.len() as u64);
    for argument in arguments {
        term(&mut input, argument);
    }
    input
}

/// The input of `ravm_release` (contract 07 §3.1): the number of a
/// release, and the identities of its modules.
pub fn releasing(number: u32, modules: &[&[u8]]) -> Vec<u8> {
    let mut input = Vec::new();
    write_uleb(&mut input, u64::from(number));
    write_uleb(&mut input, modules.len() as u64);
    for identity in modules {
        input.extend_from_slice(identity);
    }
    input
}

/// The modules of [`releases`]: `app`, whose asker waits for a message,
/// calls the standard library, which is of every release, asks `lib`
/// which it is and ends with that, and whose parent spawns a
/// durable asker and is one; and modules `lib`, which say 1 and 2, and
/// one that says 0, for the base release.
pub const RELEASES: [&str; 4] = [
    "module app abi 1
const #{durable => true}

func asker/0 export locals 0 stack 2
    ATOM infinity
    RECEIVE @never
    POP
    NIL
    CALL_EXT lists:reverse/1
    POP
    CALL_EXT lib:which/0
    RAISE exit
never:
    ATOM never
    RAISE exit
end

func parent/0 export locals 0 stack 4
    ATOM app
    ATOM asker
    NIL
    CONST 0
    SPAWN
    POP
    TAIL_CALL asker/0
end

; Registers the name it is given, takes a closure and then a word, and
; ends with what the closure gives.
func holder/1 export locals 0 stack 2
    LOAD_LOCAL 0
    SELF
    REGISTER
    ATOM infinity
    RECEIVE @never
    STORE_LOCAL 0
    ATOM infinity
    RECEIVE @never
    POP
    LOAD_LOCAL 0
    CALL_CLOSURE 0
    RAISE exit
never:
    ATOM never
    RAISE exit
end

; Sends a closure of the `lib` of its release to every name it is sent,
; and ends at `stop`.
func maker/0 export locals 1 stack 3
loop:
    ATOM infinity
    RECEIVE @never
    STORE_LOCAL 0
    LOAD_LOCAL 0
    ATOM stop
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    CALL_EXT lib:make/0
    SEND
    JUMP @loop
done:
    ATOM stopped
    RAISE exit
never:
    ATOM never
    RAISE exit
end
",
    "module lib abi 1\nfunc which/0 export locals 0 stack 1\n    INT 1\n    RETURN\nend\nfunc make/0 export locals 0 stack 1\n    MAKE_CLOSURE which/0 0\n    RETURN\nend\n",
    "module lib abi 1\nfunc which/0 export locals 0 stack 1\n    INT 2\n    RETURN\nend\nfunc make/0 export locals 0 stack 1\n    MAKE_CLOSURE which/0 0\n    RETURN\nend\n",
    "module lib abi 1\nfunc which/0 export locals 0 stack 1\n    INT 0\n    RETURN\nend\nfunc make/0 export locals 0 stack 1\n    MAKE_CLOSURE which/0 0\n    RETURN\nend\n",
];

/// What [`releases`] was answered: the codes of what was refused, and
/// for each of the two lives what the four actors ended with when they
/// were asked: the parent and the child of the release 1, and those of
/// the release 2.
#[derive(Debug, PartialEq)]
pub struct Released {
    pub refused: Vec<i32>,
    pub lives: [Vec<Option<Vec<u8>>>; 2],
    /// What the actors that called a closure of a module the shard did
    /// not hold ended with: the two whose module the host gave, and the
    /// one whose module it had not.
    pub waited: [Option<Vec<u8>>; 3],
    /// What `ravm_retire` gave: with a shard that may read no row, with
    /// one that may, and after the module was held again.
    pub retired: [Vec<u8>; 3],
}

/// A shard with actors of two releases side by side (specification
/// §11), through the boundary: the release 1 is declared before the
/// shard is opened and the release 2 while it runs, and the next life
/// is given both before it is opened. In each life a parent and its
/// child of either release are asked which `lib` theirs is.
pub fn releases(side: Side<'_>, store: &MemoryStore) -> Released {
    let files = assembled(&RELEASES);
    let [main, one, two, zero] = &files[..] else {
        unreachable!("four modules");
    };
    let refusal = |result: Result<Vec<u8>, Error>| match result {
        Err(Error::Refused(code)) => code,
        other => panic!("{other:?}"),
    };
    let rest = |instance: &mut dyn Boundary| {
        while instance.run().expect("runs") == 1 {}
        news(&instance.take().expect("is answered"))
    };
    // A durable parent, and its child.
    let family = |instance: &mut dyn Boundary| {
        let output = instance
            .spawn(&spawning_as("app", "parent", &[], true))
            .expect("spawns");
        let parent = u64::from_le_bytes(output.try_into().expect("a serial"));
        let child = rest(instance)
            .into_iter()
            .find_map(|record| match record {
                News::Began {
                    serial, parent: of, ..
                } if of == parent => Some(serial),
                _ => None,
            })
            .expect("a child");
        [parent, child]
    };
    // What the actor ends with once it is asked.
    let asked = |instance: &mut dyn Boundary, actor: u64| {
        let which = Term::atom("which").expect("an atom");
        assert_eq!(instance.send(&sending(actor, &which)), Ok(vec![]));
        rest(instance).into_iter().find_map(|record| match record {
            News::Ended { serial, reason, .. } if serial == actor => reason,
            _ => None,
        })
    };
    let mut refused = Vec::new();

    let mut instance = side.instance(Box::new(store.clone()));
    let app = instance.load(main).expect("loads");
    // The base release has a `lib` of its own, which no actor here is
    // to find.
    instance.load(zero).expect("loads");
    let first = instance.hold(one).expect("is held");
    // A release names modules the instance has, one for a name, and
    // its number is not 0.
    refused.push(refusal(instance.release(&releasing(1, &[&app, &[7; 32]]))));
    refused.push(refusal(instance.release(&releasing(0, &[&app, &first]))));
    refused.push(refusal(
        instance.release(releasing(1, &[&app]).split_last().expect("bytes").1),
    ));
    assert_eq!(instance.release(&releasing(1, &[&app, &first])), Ok(vec![]));
    assert_eq!(instance.open(&opening(1, 0, &[])), Ok(vec![1, 0]));
    let old = family(&mut *instance);
    // An actor of the release 1 that makes closures of its `lib`, for
    // the next life.
    let output = instance
        .spawn(&spawning_as("app", "maker", &[], true))
        .expect("spawns");
    let maker = u64::from_le_bytes(output.try_into().expect("a serial"));
    rest(&mut *instance);
    // The second `lib` is held by the shard that runs, in no release:
    // a module of its name is there, and `ravm_load` refuses it.
    refused.push(refusal(instance.load(two)));
    let second = instance.hold(two).expect("is held");
    assert_eq!(
        instance.hold(two),
        Ok(second.clone()),
        "the same module again"
    );
    refused.push(refusal(instance.release(&releasing(2, &[&first, &second]))));
    assert_eq!(
        instance.release(&releasing(2, &[&app, &second])),
        Ok(vec![])
    );
    // The same again is the same release, and another is none.
    assert_eq!(
        instance.release(&releasing(2, &[&second, &app])),
        Ok(vec![])
    );
    refused.push(refusal(instance.release(&releasing(2, &[&app, &first]))));
    let new = family(&mut *instance);
    let actors = [old[1], new[1], old[0], new[0]];
    // The children are asked in this life, and their parents in the
    // next.
    let mut lives = [Vec::new(), Vec::new()];
    for actor in &actors[..2] {
        lives[0].push(asked(&mut *instance, *actor));
    }
    drop(instance);

    let mut instance = side.instance(Box::new(store.clone()));
    instance.load(main).expect("loads");
    instance.load(zero).expect("loads");
    assert_eq!(instance.hold(one), Ok(first.clone()));
    assert_eq!(instance.hold(two), Ok(second.clone()));
    assert_eq!(
        instance.release(&releasing(2, &[&app, &second])),
        Ok(vec![])
    );
    assert_eq!(instance.release(&releasing(1, &[&app, &first])), Ok(vec![]));
    refused.push(refusal(instance.release(&releasing(2, &[&app, &first]))));
    assert_eq!(instance.open(&opening(1, 20, &[])), Ok(vec![2, 1]));
    rest(&mut *instance);
    for actor in &actors[2..] {
        lives[1].push(asked(&mut *instance, *actor));
    }
    // A root actor of this life is of the release 2.
    let last = family(&mut *instance);
    lives[1].push(asked(&mut *instance, last[0]));

    // Three actors of the release 2 are each sent a closure of the `lib`
    // of the release 1, by the last actor of that release, which ends.
    let atom = |name: &str| Term::atom(name).expect("an atom");
    // A host gives the atoms a module has.
    let names = ["holder", "maker", "asker"];
    let holders: Vec<u64> = names
        .iter()
        .map(|name| {
            let output = instance
                .spawn(&spawning_as("app", "holder", &[atom(name)], true))
                .expect("spawns");
            rest(&mut *instance);
            u64::from_le_bytes(output.try_into().expect("a serial"))
        })
        .collect();
    for name in names.iter().chain(&["stop"]) {
        assert_eq!(instance.send(&sending(maker, &atom(name))), Ok(vec![]));
        rest(&mut *instance);
    }
    assert_eq!(instance.fetching(&[1]), Ok(vec![]));
    refused.push(refusal(instance.fetching(&[2])));
    refused.push(refusal(instance.absent(&[0; 31])));
    // No actor is of the release 1 any more, and none stands in its
    // `lib`: both go, unless the shard may not read its rows for it.
    let most = |rows: u64| {
        let mut input = Vec::new();
        write_uleb(&mut input, rows);
        input
    };
    let unread = instance.retire(&most(0)).expect("is answered");
    let read = instance.retire(&most(1000)).expect("is answered");
    // An actor that calls a closure of a module the shard does not hold
    // waits for it in its turn (contract 05 §10): the host is told
    // which, once, and gives it.
    let mut ended: BTreeMap<u64, Option<Vec<u8>>> = BTreeMap::new();
    // Tells `holder` to go on, if there is one, and gives what the host
    // is asked for until the shard has nothing to do.
    let mut go = |instance: &mut dyn Boundary, holder: Option<u64>| {
        if let Some(holder) = holder {
            assert_eq!(instance.send(&sending(holder, &atom("which"))), Ok(vec![]));
        }
        let mut wanted = Vec::new();
        for record in rest(instance) {
            match record {
                News::Wanted { hash } => wanted.push(hash.to_vec()),
                News::Ended { serial, reason, .. } => {
                    ended.insert(serial, reason);
                }
                _ => {}
            }
        }
        wanted
    };
    assert_eq!(
        go(&mut *instance, Some(holders[0])),
        std::slice::from_ref(&first)
    );
    assert!(
        go(&mut *instance, Some(holders[1])).is_empty(),
        "the host was told"
    );
    assert_eq!(instance.hold(one), Ok(first.clone()));
    assert!(go(&mut *instance, None).is_empty());
    // The module is forgotten again, asked for again, and the host has
    // it no more.
    let again = instance.retire(&most(1000)).expect("is answered");
    assert_eq!(
        go(&mut *instance, Some(holders[2])),
        std::slice::from_ref(&first)
    );
    assert_eq!(instance.absent(&first), Ok(vec![]));
    assert!(go(&mut *instance, None).is_empty());
    let waited = [0, 1, 2].map(|holder| ended.get(&holders[holder]).cloned().flatten());
    Released {
        refused,
        lives,
        waited,
        retired: [unread, read, again],
    }
}

/// The input of `ravm_resources` (contract 09 §9.1): the resources in
/// the order of their names.
pub fn resourcing(resources: &[Resource]) -> Vec<u8> {
    let mut resources: Vec<&Resource> = resources.iter().collect();
    resources.sort_by(|a, b| a.name.cmp(&b.name));
    let mut input = Vec::new();
    write_uleb(&mut input, resources.len() as u64);
    for resource in resources {
        bytes(&mut input, resource.name.as_bytes());
        input.extend([
            resource.kind as u8,
            resource.rights,
            u8::from(resource.keyed),
        ]);
        bytes(&mut input, &resource.scope);
        write_uleb(&mut input, resource.headers.len() as u64);
        for header in &resource.headers {
            bytes(&mut input, header.as_bytes());
        }
    }
    input
}

/// The input of `ravm_start` (contract 09 §9.1), at the priority
/// `normal`: a spawn, and the names of the resources that are granted.
pub fn starting(
    module: &str,
    function: &str,
    arguments: &[Term],
    durable: bool,
    grants: &[&str],
) -> Vec<u8> {
    let mut input = spawning_as(module, function, arguments, durable);
    write_uleb(&mut input, grants.len() as u64);
    for name in grants {
        bytes(&mut input, name.as_bytes());
    }
    input
}

/// The input of `ravm_result` (contract 09 §9.3).
pub fn resulting(reference: u64, result: &Term) -> Vec<u8> {
    let mut input = reference.to_le_bytes().to_vec();
    term(&mut input, result);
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

/// The input of `ravm_acked` (contract 08 §10.1).
pub fn answering(peer: u32, mark: (u64, u64)) -> Vec<u8> {
    let mut input = peer.to_le_bytes().to_vec();
    write_uleb(&mut input, mark.0);
    write_uleb(&mut input, mark.1);
    input
}

/// The shards an output of `ravm_channels` names, after its two counts.
pub fn peers(output: &[u8]) -> Vec<u32> {
    let mut input = Reader::new(output);
    for _ in 0..2 {
        input.uleb64().expect("a count");
    }
    let mut peers = Vec::new();
    while input.remaining() > 0 {
        peers.push(u32::from_le_bytes(input.array().expect("a shard")));
    }
    peers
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
    /// The answer to a batch (contract 08 §10.2).
    Applied { peer: u32, mark: (u64, u64) },
    /// A request to make (contract 09 §9.3): its Reference, its class,
    /// and the name of its resource.
    Requested {
        reference: u64,
        class: u8,
        name: String,
    },
    /// A request that is no longer wanted.
    Unwanted { reference: u64 },
    /// A module an actor waits for (contract 07 §3.10): its identity.
    Wanted { hash: [u8; 32] },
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
            APPLIED => all.push(News::Applied {
                peer: u32::from_le_bytes(input.array().expect("a shard")),
                mark: (
                    input.uleb64().expect("an incarnation"),
                    input.uleb64().expect("a number"),
                ),
            }),
            REQUESTED => {
                let (reference, _actor) = (number(&mut input), number(&mut input));
                let (_turn, _index) = (input.uleb64().expect("a turn"), input.uleb64());
                let [_function, class] = input.array().expect("a function and a class");
                let _until: [u8; 8] = input.array().expect("a time");
                let part = |input: &mut Reader<'_>, what: &str| {
                    let length = usize::try_from(input.uleb64().expect(what)).expect("small");
                    input.bytes(length).expect(what).to_vec()
                };
                let name = String::from_utf8(part(&mut input, "a name")).expect("text");
                let _count = input.uleb64().expect("a count");
                part(&mut input, "the arguments");
                all.push(News::Requested {
                    reference,
                    class,
                    name,
                });
            }
            UNWANTED => all.push(News::Unwanted {
                reference: number(&mut input),
            }),
            WANTED => all.push(News::Wanted {
                hash: input.array().expect("an identity"),
            }),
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
    /// The index of the shard.
    shard: u32,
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
    pub ends: [u64; 12],
    /// The answers `ravm_take` gave, for whoever carries them, and the
    /// reasons actors ended with.
    pub applied: Vec<(u32, (u64, u64))>,
    pub reasons: Vec<Vec<u8>>,
    /// Each actor that ended: its serial, how, and the reason.
    pub ended: Vec<(u64, u8, Option<Vec<u8>>)>,
    /// The input of `ravm_resources` of every life.
    resources: Vec<u8>,
    /// The requests `ravm_take` gave this life and did not say are no
    /// longer wanted, each with its class, until their results are
    /// given; and those of the class Once the host said it would make,
    /// with that committed (contract 09 §9.4).
    pub asked: BTreeMap<u64, u8>,
    made: BTreeSet<u64>,
    /// The module files of the release 1, for [`Event::Upgrade`], the
    /// first of them the world of that release: held by every life, and
    /// declared to every life once the release was (specification §11).
    /// None for a shard of another world.
    next: Vec<Vec<u8>>,
    upgraded: bool,
    /// The actor that was started from outside last.
    started: Option<u64>,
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
        Self::watching(side, sim::SHARD, modules(), config, fuses, keep, None, open)
    }

    /// A replay of the shard `shard` with these module files, of a plan
    /// of several. With `watched`, the store in memory that `open`
    /// gives: it keeps what its losses left, as [`Replay::in_memory`].
    pub fn shard(
        side: Side<'a>,
        shard: u32,
        modules: Vec<Vec<u8>>,
        config: Config,
        watched: Option<&MemoryStore>,
        open: impl FnMut() -> Box<dyn Store> + 'a,
    ) -> Self {
        if let Some(store) = watched {
            store.keep_committed();
        }
        let keep = watched.is_some();
        Self::watching(
            side,
            shard,
            modules,
            config,
            &[],
            keep,
            watched.cloned(),
            open,
        )
    }

    /// A replay over a new store in memory, which keeps what its losses
    /// left. Each loss must leave what the last commit left: the store
    /// is given whole transactions only (contract 07 §4.3).
    pub fn in_memory(side: Side<'a>, config: Config, fuses: &[u64], store: &MemoryStore) -> Self {
        store.keep_committed();
        let watched = Some(store.clone());
        let open = sim::memory(store);
        Self::watching(
            side,
            sim::SHARD,
            modules(),
            config,
            fuses,
            true,
            watched,
            open,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn watching(
        side: Side<'a>,
        shard: u32,
        modules: Vec<Vec<u8>>,
        config: Config,
        fuses: &[u64],
        keep: bool,
        watched: Option<MemoryStore>,
        open: impl FnMut() -> Box<dyn Store> + 'a,
    ) -> Self {
        let mut replay = Self {
            side,
            shard,
            config,
            open: Box::new(open),
            instance: None,
            modules,
            sequence: Vec::new(),
            now: 0,
            fuse: Fuse::default(),
            fuses: fuses.iter().copied().collect(),
            lives: 0,
            losses: Vec::new(),
            keep,
            watched,
            alive: BTreeSet::new(),
            ends: [0; 12],
            applied: Vec::new(),
            reasons: Vec::new(),
            ended: Vec::new(),
            resources: resourcing(&sim::resources()),
            asked: BTreeMap::new(),
            made: BTreeSet::new(),
            next: Vec::new(),
            upgraded: false,
            started: None,
        };
        // The world of the simulation has a release 1: itself with one
        // line changed, and the stand-ins as they are.
        if replay.modules == self::modules() {
            let next = sim::next_of(sim::WORLD).expect("the world has a next");
            replay.next = vec![next.as_bytes().to_vec(), replay.modules[1].clone()];
        }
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
            self.number(asked.drawn);
            self.number(asked.logged);
        }
    }

    /// Drops the instance, and activates the next over what was
    /// committed.
    fn activate(&mut self) {
        loop {
            self.asked();
            // Dropped before the store is opened again: a file is the
            // store of one shard at a time. A host keeps nothing of a
            // request across the loss of its instance.
            self.instance = None;
            self.asked.clear();
            self.made.clear();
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
            // What the release 1 has is held by every life, and the
            // release declared to those after the one that was first.
            if let Some(world) = self.next.first() {
                instance.hold(world).expect("held");
                if self.upgraded {
                    instance.release(&self.release_one()).expect("declared");
                }
            }
            instance.resources(&self.resources).expect("resources");
            let input = opening(self.shard, self.now, &parameters(&self.config));
            let opened = instance.open(&input);
            self.instance = Some(instance);
            match opened {
                Ok(output) => {
                    self.sequence.push(4);
                    self.output(&output);
                    // A trace of every kind, of every actor, in every
                    // life: the flag is the host's (contract 10 §5.1).
                    let traced = self.instance().tracing(&[31, 0]);
                    assert_eq!(traced, Ok(Vec::new()));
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
                News::Ended {
                    serial,
                    how,
                    reason,
                } => {
                    self.alive.remove(&serial);
                    self.ends[usize::from(how)] += 1;
                    self.ended.push((serial, how, reason.clone()));
                    self.reasons.extend(reason);
                }
                News::Applied { peer, mark } => self.applied.push((peer, mark)),
                News::Requested {
                    reference, class, ..
                } => assert!(
                    self.asked.insert(reference, class).is_none(),
                    "the request {reference} was given twice"
                ),
                News::Wanted { .. } => panic!("no host of a replay gives a module"),
                News::Unwanted { reference } => {
                    assert!(
                        self.asked.remove(&reference).is_some(),
                        "the request {reference} was not given, and is not wanted"
                    );
                    self.made.remove(&reference);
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

    /// The input of `ravm_release` for the release 1.
    fn release_one(&self) -> Vec<u8> {
        let identities: Vec<_> = self
            .next
            .iter()
            .map(|module| ravm_format::module::hash(module))
            .collect();
        let identities: Vec<&[u8]> = identities.iter().map(|identity| &identity[..]).collect();
        releasing(1, &identities)
    }

    /// Adds what a call came to, and what left the shard by it. Whether
    /// the shard stopped.
    fn came_to(&mut self, result: Result<Vec<u8>, Error>) -> bool {
        self.gave(result).2
    }

    /// The same: 0 and what the call gave, or the number of its
    /// refusal; and whether the shard stopped.
    fn gave(&mut self, result: Result<Vec<u8>, Error>) -> (i32, Vec<u8>, bool) {
        let (code, output) = match result {
            Ok(output) => {
                self.number(0);
                self.output(&output);
                (0, output)
            }
            Err(Error::Refused(code)) => {
                self.number(u64::from(code.cast_unsigned()));
                (code, Vec::new())
            }
            Err(error) => panic!("{error}"),
        };
        (code, output, self.took())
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

    /// Keeps the serial a start from outside gave.
    fn note_started(&mut self, result: &Result<Vec<u8>, Error>) {
        if let Ok(output) = result
            && let Some(serial) = output.get(..8)
        {
            self.started = Some(u64::from_le_bytes(serial.try_into().expect("eight bytes")));
        }
    }

    /// The actor an event about `serial` is about: after a loss one of
    /// those there are, since a later life issues far larger serials
    /// than a log names (contract 06 §6.3).
    pub fn about(&self, serial: u64) -> u64 {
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

    /// Spawns `module:function` from outside, durable or not: the
    /// serial, if the shard took it.
    pub fn spawn_as(
        &mut self,
        module: &str,
        function: &str,
        arguments: &[Term],
        durable: bool,
    ) -> Option<u64> {
        self.sequence.push(7);
        let input = spawning_as(module, function, arguments, durable);
        let result = self.instance().spawn(&input);
        let (code, output, _) = self.gave(result);
        (code == 0).then(|| u64::from_le_bytes(output[..].try_into().expect("a serial")))
    }

    /// `ravm_send`: 0, or the number of the refusal.
    pub fn send(&mut self, serial: u64, message: &Term) -> i32 {
        self.sequence.push(8);
        let result = self.instance().send(&sending(serial, message));
        self.gave(result).0
    }

    /// `ravm_channels`: the shards this one has a batch for.
    pub fn channels(&mut self) -> Vec<u32> {
        self.sequence.push(9);
        let result = self.instance().channels();
        let (code, output, _) = self.gave(result);
        // Refused only by a shard that has stopped, which gives none.
        assert!(code == 0 || code == Refusal::Stopped.code(), "{code}");
        if code == 0 {
            peers(&output)
        } else {
            Vec::new()
        }
    }

    /// `ravm_batch`: the batch for the shard `peer`, or no bytes.
    pub fn batch(&mut self, peer: u32) -> Vec<u8> {
        self.sequence.push(10);
        let result = self.instance().batch(peer);
        self.gave(result).1
    }

    /// `ravm_deliver`: 0, or the number of the refusal.
    pub fn deliver(&mut self, batch: &[u8]) -> i32 {
        self.sequence.push(11);
        let result = self.instance().deliver(batch);
        self.gave(result).0
    }

    /// `ravm_acked`: 0, or the number of the refusal.
    pub fn acked(&mut self, peer: u32, mark: (u64, u64)) -> i32 {
        self.sequence.push(12);
        let result = self.instance().acked(&answering(peer, mark));
        self.gave(result).0
    }

    /// `ravm_persist`: 1 if nothing is left open.
    pub fn persist(&mut self) -> i32 {
        self.sequence.push(13);
        let result = self.instance().persist();
        self.counted(result).0
    }

    /// The request at `place` among those the host holds, in the order
    /// of their References.
    fn asked_at(&self, place: u64) -> Option<u64> {
        let place = usize::try_from(place).ok()? % self.asked.len().max(1);
        self.asked.keys().nth(place).copied()
    }

    /// Says that the host is about to make the request `reference`, and
    /// has that committed (contract 09 §9.4): the host may act on one of
    /// the class Once when nothing is left open after it.
    fn begin(&mut self, reference: u64) {
        let result = self.instance().begun(&reference.to_le_bytes());
        let (code, output, stopped) = self.gave(result);
        if stopped {
            return;
        }
        let result = self.instance().persist();
        if self.counted(result) == (1, false) && code == 0 && output == [1] {
            self.made.insert(reference);
        }
    }

    /// Does to the shard what a host can do of `event`:
    ///
    /// - a spawn whose first argument is a Pid is a spawn of a stand-in
    ///   ([`STAND_INS`]), which is that Pid; any other Pid is the number
    ///   of its serial;
    /// - a kill is `ravm_status`, a request to collect is
    ///   `ravm_persist`, and a name given is `ravm_whereis` of it;
    /// - a function that is started with resources is a `ravm_start`
    ///   with those of the world granted, and what the host of a request
    ///   does is done to one of those `ravm_take` gave.
    pub fn apply(&mut self, event: &Event) {
        self.sequence.push(0);
        match event {
            Event::Spawn(function, arguments) | Event::Adopt(function, arguments) => {
                let durable = matches!(event, Event::Adopt(..));
                if sim::GRANTED.contains(function) {
                    let arguments: Vec<Term> = arguments.iter().map(outside).collect();
                    let resources = sim::resources();
                    let names: Vec<&str> = resources.iter().map(|one| &*one.name).collect();
                    let input = starting("w", function, &arguments, durable, &names);
                    let result = self.instance().start(&input);
                    self.note_started(&result);
                    self.came_to(result);
                    return;
                }
                let input = match &arguments[..] {
                    [Term::Pid(_), rest @ ..] => {
                        let name = Term::atom(function).expect("an atom");
                        let rest = Term::list(rest.iter().map(outside).collect());
                        let stand_in = if durable { "durably" } else { "about" };
                        spawning("b", stand_in, &[name, rest])
                    }
                    arguments => {
                        let arguments: Vec<Term> = arguments.iter().map(outside).collect();
                        spawning_as("w", function, &arguments, durable)
                    }
                };
                let result = self.instance().spawn(&input);
                self.note_started(&result);
                self.came_to(result);
            }
            // The release is declared to the shard that runs, once, and
            // the actor asked by a message (specification §11). A shard
            // of another world has no release to go to.
            Event::Upgrade(serial) => {
                if self.next.is_empty() {
                    return;
                }
                if !self.upgraded {
                    let input = self.release_one();
                    let result = self.instance().release(&input);
                    let (code, _, _) = self.gave(result);
                    self.upgraded = code == 0;
                }
                let to = match serial {
                    0 => self.started,
                    serial => Some(self.about(*serial)),
                };
                if let (Some(to), true) = (to, self.upgraded) {
                    let message = Term::tuple(vec![
                        Term::atom("upgrade").expect("an atom"),
                        Term::Integer(1),
                    ])
                    .expect("a tuple");
                    let result = self.instance().send(&sending(to, &message));
                    self.came_to(result);
                }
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
                // What the shard says of its load, at a time it was told
                // (contract 10 §3.1).
                let result = self.instance().busy();
                self.came_to(result);
                // And what it and its first actor are (§4.5): an actor
                // that is in the store only is read for it.
                for serial in [0u64, 1] {
                    let result = self.instance().inspect(&serial.to_le_bytes());
                    self.came_to(result);
                }
                // And the trace since the last time (§5.2).
                let result = self.instance().trace();
                self.came_to(result);
            }
            Event::Run(slices) => {
                for _ in 0..*slices {
                    let result = self.instance().run();
                    if self.counted(result) != (1, false) {
                        break;
                    }
                }
            }
            Event::Deliver(batch) => {
                let result = self.instance().deliver(batch);
                self.came_to(result);
            }
            Event::Acked(peer, mark) => {
                let result = self.instance().acked(&answering(*peer, *mark));
                self.came_to(result);
            }
            Event::Crash => {
                self.activate();
            }
            Event::Fail(writes) => {
                self.fuse.fail_after(*writes);
                self.side.fused(*writes);
            }
            Event::Begin(place) => {
                if let Some(reference) = self.asked_at(*place) {
                    self.begin(reference);
                }
            }
            Event::Answer(place, value) => {
                let Some(reference) = self.asked_at(*place) else {
                    return;
                };
                // A request that is made once at most is made when the
                // host has said so and that is committed: until then it
                // has no result to give.
                if self.asked[&reference] == 2 && !self.made.contains(&reference) {
                    self.begin(reference);
                    return;
                }
                let atom = |name: &str| Term::atom(name).expect("an atom");
                let result = match value {
                    0 => vec![atom("error"), atom("not_found")],
                    value => vec![atom("ok"), Term::Integer(*value)],
                };
                let result = Term::tuple(result).expect("a tuple");
                let given = self.instance().result(&resulting(reference, &result));
                let (code, _, stopped) = self.gave(given);
                assert!(code == 0 || stopped, "a result was refused: {code}");
                self.asked.remove(&reference);
                self.made.remove(&reference);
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
        let busy = self.instance().busy().expect("is answered");
        self.output(&busy);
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
