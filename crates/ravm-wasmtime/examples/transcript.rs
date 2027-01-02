//! Prints what a host of contract 07 does to run the durable counter of
//! `ravm-host`'s examples, and what the runtime answers: every call
//! with its input, its result or output, and the rows the store holds
//! after it, as JSON.
//!
//! It is made by the runtime without Wasm over a store in memory. Any
//! other host that is given the same calls must give the same answers
//! and hold the same rows (contract 07 §5): the Durable Object of
//! `cloudflare/runtime/` replays this (`npm run replay`).
//!
//! ```sh
//! cargo run -p ravm-wasmtime --example transcript > transcript.json
//! ```
//!
//! With `-- spin REDUCTIONS` it prints instead the calls that make a
//! shard compute for that many reductions in one turn before it
//! commits, without making them: for a host that is to lose its store
//! meanwhile (`npm run moved`).
//!
//! With `-- sim durable SEED` or `-- sim crashing SEED` it prints the
//! log of the simulation of that seed as a host of the boundary can
//! give it (`tests/common/mod.rs`), with the loss of instances and a
//! store that fails in the second: every call and its answer
//! ([`common::Tape`]), and the rows at the end. With `-- pump` it
//! prints the inputs of a shard that has the durable counter, actors
//! that ask it and one that is busy, for a host that runs the shard by
//! itself (`npm run pump`). With `-- timers` it prints the inputs of a
//! shard whose actors wait for a time: a request that ends after that
//! many milliseconds, and a durable actor that adds one to the counter
//! after them (`npm run timers`). With `-- memory` it prints the inputs
//! of a shard whose actors hold large lists: one that builds a list and
//! waits with it until a message comes, or for a time (`npm run
//! memory`). With `-- releases` it prints the inputs of a shard with
//! actors of two releases (`npm run releases`).
//! With `-- assemble FILE…` it prints the module files of those RASM
//! sources, for a deployment that gives them to its shards (`npm run
//! bootstrap`). With `-- conformance` it prints the semantic suite and
//! the suite of the standard library as a host of the boundary runs
//! them, each case in a shard of its own, with every answer, and the
//! examples of durable actors (`npm run conformance`). With `-- measure`
//! it prints the inputs of the workloads that are measured in a Durable
//! Object (`npm run measure`): those of `ravm-core`'s
//! `benches/workloads/durable.rs`, and the actor examples.
//!
//! With `-- channels COUNT` it prints the inputs of shards that send to
//! each other (`cloudflare/runtime/modules/far.rasm`), and what their
//! actors say when everything has arrived, as the runtime without Wasm
//! gives it; and with `-- herald TO NUMBER SERIAL SHARD OF` the batch in
//! which the shard of the test tells the actor `SERIAL` of the shard `TO`
//! the Pid of the actor `OF` of `SHARD`, as its record `NUMBER` (`npm
//! run channels`).
//!
//! A step is `{"call": NAME, ...}`. With `"input"` and `"output"` the
//! bytes in hexadecimal; with `"result"` the number an export without
//! bytes gave. `rows` is no call of the boundary: it has how many rows
//! the store holds, and the SHA-256 of them (for each, in the order of
//! table and key: the table, the key and the value, each after its
//! length in four bytes, little-endian). `end` ends the instance as the
//! loss of its memory does; the calls after it are those of the next.

#[path = "../tests/common/mod.rs"]
mod common;
#[path = "../../ravm-core/benches/workloads/durable.rs"]
mod durable;

use common::{
    News, Replay, Side, Tape, across, asking, hex, net, news, opening, sending, sim, spawning,
    spawning_as,
};
use ravm_core::channel;
use ravm_core::store::MemoryStore;
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, hash};
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::{Id, Term};
use ravm_format::wire::Reader;
use ravm_wasmtime::native::Native;
use ravm_wasmtime::{Boundary, Error};

const FAR: &str = include_str!("../../../cloudflare/runtime/modules/far.rasm");
/// The index of the shard of a test that tells actors the Pids of
/// other shards.
const HERALD: u32 = 9;
const COUNTER: &str = include_str!("../../ravm-host/examples/durable_counter.rasm");
const IDLE: &str = include_str!("../../ravm-host/examples/idle_actors.rasm");

/// An actor that is a request to the counter: it adds one, asks for the
/// count and ends with the answer, `{count, N}`; with `no_counter` if
/// there is none.
const ASKER: &str = "
module asker abi 1

func bump/0 export locals 1 stack 3
    ATOM counter
    WHEREIS
    STORE_LOCAL 0
    LOAD_LOCAL 0
    ATOM undefined
    EQ
    JUMP_IF_TRUE @none
    LOAD_LOCAL 0
    ATOM inc
    SEND
    LOAD_LOCAL 0
    ATOM get
    SELF
    MAKE_TUPLE 2
    SEND
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM no_counter
    RAISE exit
end
";

/// Actors that wait: `wait/1` is a request that ends with `timeout`
/// after that many milliseconds, and `later/1` starts a durable actor
/// that adds one to the counter after the milliseconds its list holds,
/// and then ends.
const SLEEPER: &str = "
module sleeper abi 1
const #{durable => true}

func wait/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RECEIVE @none
    RAISE exit
none:
    ATOM timeout
    RAISE exit
end

func later/1 export locals 1 stack 4
    ATOM sleeper
    ATOM then_inc
    LOAD_LOCAL 0
    CONST 0
    SPAWN
    RETURN
end

func then_inc/1 export locals 1 stack 2
    LOAD_LOCAL 0
    RECEIVE @none
    RAISE exit
none:
    ATOM counter
    WHEREIS
    ATOM inc
    SEND
    ATOM done
    RAISE exit
end
";

/// An actor that holds memory: `hold/2` builds a list of that many
/// integers and waits with it until a message comes or the timeout it
/// was given expires, and then ends.
const HOG: &str = "
module hog abi 1

func hold/2 export locals 3 stack 2
    NIL
    STORE_LOCAL 2
more:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @wait
    LOAD_LOCAL 0
    LOAD_LOCAL 2
    CONS
    STORE_LOCAL 2
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @more
wait:
    LOAD_LOCAL 1
    RECEIVE @gone
    RAISE exit
gone:
    ATOM timeout
    RAISE exit
end

; Doubles the binary it is given Times times, and waits with it as
; `hold` does.
func swell/3 export locals 3 stack 2
more:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @wait
    LOAD_LOCAL 0
    LOAD_LOCAL 0
    BINARY_CONCAT
    STORE_LOCAL 0
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @more
wait:
    LOAD_LOCAL 2
    RECEIVE @gone
    RAISE exit
gone:
    ATOM timeout
    RAISE exit
end
";

/// The length of the list of a hog: some 80,000 words, within what an
/// actor may hold by default.
const HOG_LENGTH: i64 = 40_000;

/// The timeouts that `timers` prints inputs for, in milliseconds.
const TIMEOUTS: [i64; 11] = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 60_000];

/// The bytes of the module that `source` assembles to.
fn assembled(source: &str) -> Vec<u8> {
    let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    module.as_bytes().to_vec()
}

/// The plan of `seed` for `shards` shards, replayed through the boundary
/// with every shard an instance, and written down: each step with its
/// shard, and at the end the rows of each.
fn planned(wild: bool, seed: u64, shards: usize) {
    let plan = if wild {
        net::wild(seed, shards)
    } else {
        net::tied(seed, shards)
    };
    let tape = Tape::default();
    let stores: Vec<MemoryStore> = (0..plan.shards).map(|_| MemoryStore::new()).collect();
    across::run(Side::Taped(&tape), &plan, &stores);
    let mut steps = tape.steps();
    for (place, store) in stores.iter().enumerate() {
        let rows = rows(store);
        steps.push(format!(r#"{{"shard": {}, {}"#, place + 1, &rows[1..]));
    }
    println!("[\n  {}\n]", steps.join(",\n  "));
}

/// The rows of a store as the step `rows`.
fn rows(store: &MemoryStore) -> String {
    let rows = store.rows();
    let mut all = Vec::new();
    for (table, key, value) in &rows {
        for part in [table.as_bytes(), key, value] {
            all.extend_from_slice(&u32::try_from(part.len()).expect("small").to_le_bytes());
            all.extend_from_slice(part);
        }
    }
    format!(
        r#"{{"call": "rows", "count": {}, "sha256": "{}"}}"#,
        rows.len(),
        hex(&hash(&all))
    )
}

/// A host that writes down what it does.
struct Recorder {
    store: MemoryStore,
    instance: Native,
    steps: Vec<String>,
}

impl Recorder {
    fn new() -> Self {
        let store = MemoryStore::new();
        Self {
            instance: Native::new(Box::new(store.clone())),
            store,
            steps: Vec::new(),
        }
    }

    /// A call that takes bytes and gives bytes.
    fn bytes(
        &mut self,
        call: &str,
        input: &[u8],
        with: impl FnOnce(&mut Native, &[u8]) -> Result<Vec<u8>, Error>,
    ) -> Vec<u8> {
        let output =
            with(&mut self.instance, input).unwrap_or_else(|error| panic!("{call}: {error}"));
        self.steps.push(format!(
            r#"{{"call": "{call}", "input": "{}", "output": "{}"}}"#,
            hex(input),
            hex(&output)
        ));
        output
    }

    /// A call that gives a number.
    fn number(&mut self, call: &str, result: Result<i32, Error>) -> i32 {
        let result = result.unwrap_or_else(|error| panic!("{call}: {error}"));
        self.steps
            .push(format!(r#"{{"call": "{call}", "result": {result}}}"#));
        result
    }

    fn advance(&mut self, now: i64) {
        let result = self.instance.advance(now).expect("advances");
        self.steps.push(format!(
            r#"{{"call": "advance", "now": {now}, "result": {result}}}"#
        ));
    }

    /// Runs until no actor is runnable, takes what left the shard, and
    /// notes the rows. Gives what left the shard.
    fn rest(&mut self) -> Vec<News> {
        loop {
            let ran = self.instance.run();
            if self.number("run", ran) == 0 {
                break;
            }
        }
        let taken = self.bytes("take", &[], |instance, _| instance.take());
        self.bytes("status", &[], |instance, _| instance.status());
        self.steps.push(rows(&self.store));
        news(&taken)
    }

    /// `actors` and `in_memory` of `ravm_status`.
    fn held(&mut self) -> (u64, u64) {
        let status = self.bytes("status", &[], |instance, _| instance.status());
        let mut input = Reader::new(&status);
        (
            input.uleb64().expect("actors"),
            input.uleb64().expect("in memory"),
        )
    }

    /// The same as [`Recorder::rest`], and then until the shard has
    /// dropped from memory what it does not keep there: one run drops a
    /// bounded number (contract 06 §8.3).
    fn relieve(&mut self) -> Vec<News> {
        let records = self.rest();
        loop {
            let before = self.held();
            let ran = self.instance.run();
            assert_eq!(self.number("run", ran), 0);
            if self.held() == before {
                self.steps.push(rows(&self.store));
                return records;
            }
        }
    }

    /// Loads the counter and activates the shard at `now`.
    fn activate(&mut self, now: u64) {
        self.bytes("load", &assembled(COUNTER), Native::load);
        self.bytes("open", &opening(1, now, &[]), Native::open);
    }

    /// The instance is lost, and the next is made over the store.
    fn end(&mut self) {
        self.store.lose();
        self.instance = Native::new(Box::new(self.store.clone()));
        self.steps.push(String::from(r#"{"call": "end"}"#));
    }

    fn inc(&mut self, counter: u64, now: i64) {
        let inc = Term::atom("inc").expect("an atom");
        self.bytes("send", &sending(counter, &inc), Native::send);
        self.advance(now);
        self.rest();
    }
}

/// The calls that make a shard compute for `reductions` in one turn
/// and then commit: the world of the simulation, a turn that may take
/// that long, and a durable actor that never ends its turn. They are not made
/// here, and have no answers.
fn spin(reductions: u64) {
    let world = &common::modules()[0];
    let config = [(5, reductions)];
    let steps = [
        ("load", hex(world)),
        ("open", hex(&opening(1, 0, &config))),
        // Durable, so that the slice has rows to commit when it ends.
        ("spawn", hex(&spawning_as("w", "spinner", &[], true))),
    ]
    .map(|(call, input)| format!(r#"{{"call": "{call}", "input": "{input}"}}"#));
    println!("[\n  {}\n]", steps.join(",\n  "));
}

/// The log of the simulation of `seed`, replayed through the boundary
/// and written down.
fn simulated(crashing: bool, seed: u64) {
    let log = if crashing {
        sim::generate_crashing(seed)
    } else {
        sim::generate_durable(seed)
    };
    let tape = Tape::default();
    let store = MemoryStore::new();
    let mut replay = Replay::new(
        Side::Taped(&tape),
        log.config,
        &[],
        false,
        sim::memory(&store),
    );
    for event in &log.events {
        replay.apply(event);
    }
    replay.finish();
    let mut steps = tape.steps();
    steps.push(rows(&store));
    println!("[\n  {}\n]", steps.join(",\n  "));
}

/// The inputs of a shard that a host runs by itself: the modules, an
/// opening whose turns may take long, and the spawns of the counter, of
/// a request that adds one to it, of one that asks it, and of an actor
/// that never ends its turn.
fn pump() {
    let world = common::modules().swap_remove(0);
    let modules = [assembled(COUNTER), assembled(ASKER), world]
        .map(|module| format!(r#""{}""#, hex(&module)));
    let spawns = [
        ("counter", spawning("durable_counter", "main", &[])),
        ("bump", spawning("asker", "bump", &[])),
        ("ask", spawning("durable_counter", "ask", &[])),
        ("spinner", spawning("w", "spinner", &[])),
    ]
    .map(|(name, input)| format!(r#""{name}": "{}""#, hex(&input)));
    println!(
        r#"{{"load": [{}], "open": "{}", {}}}"#,
        modules.join(", "),
        hex(&opening(1, 0, &[(5, u64::MAX >> 1)])),
        spawns.join(", ")
    );
}

/// The inputs of a shard whose actors wait for a time: the modules, an
/// opening, the counter and a request that asks it, and for each of
/// [`TIMEOUTS`] a request that waits that long and the start of a
/// durable actor that adds one to the counter after it.
fn timers() {
    let modules =
        [assembled(COUNTER), assembled(SLEEPER)].map(|module| format!(r#""{}""#, hex(&module)));
    let each = |function: &str, argument: fn(i64) -> Term| {
        TIMEOUTS
            .map(|ms| {
                let input = spawning("sleeper", function, &[argument(ms)]);
                format!(r#""{ms}": "{}""#, hex(&input))
            })
            .join(", ")
    };
    println!(
        r#"{{"load": [{}], "open": "{}", "counter": "{}", "ask": "{}", "wait": {{{}}}, "later": {{{}}}}}"#,
        modules.join(", "),
        hex(&opening(1, 0, &[])),
        hex(&spawning("durable_counter", "main", &[])),
        hex(&spawning("durable_counter", "ask", &[])),
        each("wait", Term::Integer),
        each("later", |ms| Term::list(vec![Term::Integer(ms)])),
    );
}

/// The inputs of a shard whose actors hold memory: the modules, an
/// opening, the counter, where its name is and a request that asks it, a
/// hog that waits for
/// a message and one that waits for ten seconds, and the messages that
/// count one more and that end a hog, after the serial that the input of
/// a send begins with.
fn memory() {
    let modules =
        [assembled(COUNTER), assembled(HOG)].map(|module| format!(r#""{}""#, hex(&module)));
    let stop = sending(0, &Term::atom("stop").expect("an atom"));
    let inc = sending(0, &Term::atom("inc").expect("an atom"));
    let infinity = Term::atom("infinity").expect("an atom");
    println!(
        r#"{{"load": [{}], "open": "{}", "open_soon": "{}", "keep": "{}", "swell": "{}", "counter": "{}", "start": "{}", "where": "{}", "ask": "{}", "hold": "{}", "hold_for": "{}", "inc": "{}", "stop": "{}"}}"#,
        modules.join(", "),
        hex(&opening(1, 0, &[])),
        // A shard that drops a durable actor from memory when it has
        // waited for ten seconds (`passivate_after`, contract 07 §3.2).
        hex(&opening(1, 0, &[(14, 10_000)])),
        // A durable actor that waits with a list of half the length.
        hex(&spawning_as(
            "hog",
            "hold",
            &[Term::Integer(HOG_LENGTH / 2), infinity.clone()],
            true
        )),
        // A volatile one that waits with a binary of 512 KiB.
        hex(&spawning(
            "hog",
            "swell",
            &[
                Term::binary(vec![7; 1 << 10]).expect("a binary"),
                Term::Integer(9),
                infinity.clone()
            ]
        )),
        hex(&spawning("durable_counter", "main", &[])),
        hex(&spawning_as("durable_counter", "start", &[], true)),
        hex(&asking("counter")),
        hex(&spawning("durable_counter", "ask", &[])),
        hex(&spawning(
            "hog",
            "hold",
            &[Term::Integer(HOG_LENGTH), infinity]
        )),
        hex(&spawning(
            "hog",
            "hold",
            &[Term::Integer(HOG_LENGTH), Term::Integer(10_000)]
        )),
        hex(&inc[8..]),
        hex(&stop[8..]),
    );
}

/// The inputs of a shard with actors of two releases (specification
/// §11; `npm run releases`): the module of
/// `cloudflare/runtime/modules/versions.rasm` and two modules `lib`
/// that say 1 and 2, an opening, the starts of a durable keeper with a
/// child under the names `old` and `new`, a request that asks each of
/// the four and one that asks the `lib` of a new root actor, and what
/// an actor of the first release and of the second ends with. The
/// runtime without Wasm is put through it first: the first release is
/// declared before the keepers `old`, the second before `new`, and each
/// answers with its own, in that life and the next.
fn releases() {
    let files = [
        assembled(include_str!(
            "../../../cloudflare/runtime/modules/versions.rasm"
        )),
        assembled(common::RELEASES[1]),
        assembled(common::RELEASES[2]),
    ];
    let atom = |name: &str| Term::atom(name).expect("an atom");
    let family = |name: &str| {
        let child = format!("{name}_child");
        spawning_as("versions", "family", &[atom(name), atom(&child)], true)
    };
    let names = ["old", "old_child", "new", "new_child"];
    let ask = names.map(|name| spawning("versions", "ask", &[atom(name)]));
    let which = spawning("versions", "which", &[]);
    let answers = [1, 2].map(|number| {
        encode_document(&Term::Integer(number), Context::Storage, usize::MAX).expect("encodes")
    });

    // What a request ends with.
    fn ended(shard: &mut Native, input: &[u8]) -> Vec<u8> {
        let output = shard.spawn(input).expect("spawns");
        let serial = u64::from_le_bytes(output.try_into().expect("a serial"));
        while shard.run().expect("runs") == 1 {}
        news(&shard.take().expect("gives"))
            .into_iter()
            .find_map(|record| match record {
                News::Ended {
                    serial: of, reason, ..
                } if of == serial => reason,
                _ => None,
            })
            .expect("it ended with a reason")
    }
    let store = MemoryStore::new();
    let mut shard = Native::new(Box::new(store.clone()));
    shard.open(&opening(1, 0, &[])).expect("opens");
    let held: Vec<Vec<u8>> = files
        .iter()
        .map(|file| shard.hold(file).expect("is held"))
        .collect();
    let release = |shard: &mut Native, number: u32, lib: usize| {
        let input = common::releasing(number, &[&held[0], &held[lib]]);
        shard.release(&input).expect("is declared");
    };
    release(&mut shard, 1, 1);
    // A keeper has its name once it has run.
    let rest = |shard: &mut Native| while shard.run().expect("runs") == 1 {};
    shard.spawn(&family("old")).expect("spawns");
    rest(&mut shard);
    release(&mut shard, 2, 2);
    shard.spawn(&family("new")).expect("spawns");
    rest(&mut shard);
    let expected = [0, 0, 1, 1];
    for (input, of) in ask.iter().zip(expected) {
        assert_eq!(ended(&mut shard, input), answers[of]);
    }
    assert_eq!(ended(&mut shard, &which), answers[1]);
    drop(shard);
    let mut shard = Native::new(Box::new(store));
    for file in &files {
        shard.hold(file).expect("is held");
    }
    release(&mut shard, 1, 1);
    release(&mut shard, 2, 2);
    shard.open(&opening(1, 10, &[])).expect("opens");
    for (input, of) in ask.iter().zip(expected) {
        assert_eq!(ended(&mut shard, input), answers[of]);
    }

    // A module that is forgotten and waited for (contract 05 §10): a
    // lender of the first release sends two holders of the second a
    // closure of its `lib` and ends, the release and the module are
    // taken away, and a holder that is asked waits for the module,
    // which the host holds again.
    let lend = spawning_as("versions", "lend", &[atom("old")], true);
    let holders = ["new", "new_child"];
    let hold = holders.map(|name| spawning_as("versions", "hold", &[atom(name)], true));
    let nudge = ["new", "new_child", "stop"]
        .map(|word| spawning("versions", "nudge", &[atom("old"), atom(word)]));
    let sent = encode_document(&atom("sent"), Context::Storage, usize::MAX).expect("encodes");
    let mut shard = Native::new(Box::new(MemoryStore::new()));
    shard.open(&opening(1, 0, &[])).expect("opens");
    for file in &files {
        shard.hold(file).expect("is held");
    }
    release(&mut shard, 1, 1);
    shard.spawn(&lend).expect("spawns");
    rest(&mut shard);
    release(&mut shard, 2, 2);
    for input in &hold {
        shard.spawn(input).expect("spawns");
        rest(&mut shard);
    }
    for input in &nudge {
        assert_eq!(ended(&mut shard, input), sent);
    }
    shard.fetching(&[1]).expect("is taken");
    let mut most = Vec::new();
    ravm_format::wire::write_uleb(&mut most, 1000);
    for holder in 0..2 {
        // The release 1, the first time, and its `lib` both times.
        let retired = shard.retire(&most).expect("is answered");
        let head: &[u8] = if holder == 0 {
            &[1, 1, 1, 0, 0, 0, 1]
        } else {
            &[1, 0, 1]
        };
        assert_eq!(retired, [head, &held[1]].concat());
        let output = shard.spawn(&ask[2 + holder]).expect("spawns");
        let asker = u64::from_le_bytes(output.try_into().expect("a serial"));
        rest(&mut shard);
        let wanted = news(&shard.take().expect("gives"));
        assert!(
            wanted
                .iter()
                .any(|record| matches!(record, News::Wanted { hash } if hash[..] == held[1][..])),
            "the holder waits for the module"
        );
        shard.hold(&files[1]).expect("is held");
        rest(&mut shard);
        let answered = news(&shard.take().expect("gives"))
            .into_iter()
            .find_map(|record| match record {
                News::Ended { serial, reason, .. } if serial == asker => reason,
                _ => None,
            });
        assert_eq!(answered.as_ref(), Some(&answers[0]));
    }

    let quoted = |all: &[Vec<u8>]| {
        all.iter()
            .map(|bytes| format!(r#""{}""#, hex(bytes)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let asks = names
        .iter()
        .zip(&ask)
        .map(|(name, input)| format!(r#""{name}": "{}""#, hex(input)))
        .collect::<Vec<_>>()
        .join(", ");
    println!(
        r#"{{"modules": [{}], "open": "{}", "family": {{"old": "{}", "new": "{}"}}, "ask": {{{asks}}}, "which": "{}", "answers": [{}], "lend": "{}", "hold": [{}], "nudge": [{}], "sent": "{}"}}"#,
        quoted(&files),
        hex(&opening(1, 0, &[])),
        hex(&family("old")),
        hex(&family("new")),
        hex(&which),
        quoted(&answers),
        hex(&lend),
        quoted(&hold),
        quoted(&nudge),
        hex(&sent),
    );
}

/// The actor of `cloudflare/runtime/modules/calls.rasm` in the runtime
/// without Wasm, with the results a Durable Object gave its own
/// (`scripts/hosts.mjs`): the resources, the start of the actor, the
/// request that reads its replies, and a result for each of its
/// requests in their order, all in hexadecimal. Prints what was asked
/// for, each as its class and the name of its resource, and what the
/// reader ended with.
fn hosts(mut words: impl Iterator<Item = String>) {
    let unhex = |text: &str| -> Vec<u8> {
        (0..text.len() / 2)
            .map(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).expect("hexadecimal"))
            .collect()
    };
    let mut word = || {
        unhex(
            &words
                .next()
                .expect("usage: hosts RESOURCES START READ RESULT…"),
        )
    };
    let (resources, start, read) = (word(), word(), word());
    let results: Vec<Vec<u8>> = words.map(|word| unhex(&word)).collect();
    let mut shard = Native::new(Box::new(MemoryStore::new()));
    shard
        .load(&assembled(include_str!(
            "../../../cloudflare/runtime/modules/calls.rasm"
        )))
        .expect("loads");
    shard.resources(&resources).expect("takes the resources");
    shard.open(&opening(1, 0, &[])).expect("opens");
    shard.start(&start).expect("starts");
    let mut asked = Vec::new();
    let mut results = results.iter();
    let mut ended = None;
    let mut reading = false;
    while ended.is_none() {
        while shard.run().expect("runs") > 0 {}
        shard.persist().expect("persists");
        let mut given = false;
        for news in news(&shard.take().expect("takes")) {
            match news {
                News::Requested {
                    reference,
                    class,
                    name,
                } => {
                    asked.push(format!(r#""{class}:{name}""#));
                    let reference = reference.to_le_bytes();
                    if class == 2 {
                        shard.begun(&reference).expect("begins");
                        shard.persist().expect("persists");
                    }
                    let result = results.next().expect("a result for every request");
                    let mut input = reference.to_vec();
                    ravm_format::wire::write_uleb(&mut input, result.len() as u64);
                    input.extend_from_slice(result);
                    shard.result(&input).expect("takes the result");
                    given = true;
                }
                News::Ended { reason, .. } if reading => ended = reason,
                _ => {}
            }
        }
        if !given && !reading {
            shard.spawn(&read).expect("spawns the reader");
            reading = true;
        }
    }
    println!(
        r#"{{"asked": [{}], "replies": "{}"}}"#,
        asked.join(", "),
        hex(&ended.expect("a reason"))
    );
}

/// The inputs of the workloads that are measured in a Durable Object:
/// the modules; an opening, and one with room for a million actors; for
/// each state of `durable.rs` an actor that holds it and counts its
/// messages, durable and volatile; a message for it, and one of 64 KiB;
/// and the actor examples, which send among themselves.
fn measure() {
    let modules = [
        durable::PERSIST,
        include_str!("../../ravm-core/examples/actors/ping_pong.rasm"),
        include_str!("../../ravm-core/examples/actors/fan_out.rasm"),
        MEASURED,
    ]
    .map(|source| format!(r#""{}""#, hex(&assembled(source))));
    let holders = durable::State::ALL.map(|state| {
        let holder = |durable| {
            spawning_as(
                "persist",
                "holder",
                &[state.term(), Term::Integer(0)],
                durable,
            )
        };
        format!(
            r#"{{"holds": "{}", "durable": "{}", "volatile": "{}"}}"#,
            state.name(),
            hex(&holder(true)),
            hex(&holder(false))
        )
    });
    let large = Term::binary(vec![7; 64 << 10]).expect("a binary");
    println!(
        r#"{{"load": [{}], "open": "{}", "open_wide": "{}", "holders": [{}], "message": "{}", "large": "{}", "ping": "{}", "fan_out": "{}"}}"#,
        modules.join(", "),
        hex(&opening(1, 0, &[])),
        hex(&opening(1, 0, &[(3, 1 << 20)])),
        holders.join(", "),
        hex(&sending(0, &Term::Integer(1))[8..]),
        hex(&sending(0, &large)[8..]),
        hex(&spawning(
            "ping_pong",
            "ping",
            &[Term::Integer(PING_ROUNDS)]
        )),
        hex(&spawning("fan_out", "fan_out", &[Term::Integer(FAN_OUT)])),
    );
}

/// The atoms of the states an actor is given from outside: an input
/// holds no atom that the shard does not know (contract 02 §5).
const MEASURED: &str = "module measured abi 1
const [user, active]

func none/0 export locals 0 stack 1
    NIL
    RETURN
end
";

/// The calls one ping makes and the workers one parent has, in the
/// workloads of [`measure`].
const PING_ROUNDS: i64 = 100_000;
const FAN_OUT: i64 = 10_000;

/// The module files of the RASM sources at `paths`, in their order: what
/// a deployment gives its shards (`cloudflare/runtime/deployment.json`).
fn assembling(paths: impl Iterator<Item = String>) {
    let modules: Vec<String> = paths
        .map(|path| {
            let source = std::fs::read_to_string(&path).expect("a source that can be read");
            format!(r#""{}""#, hex(&assembled(&source)))
        })
        .collect();
    println!(r#"{{"modules": [{}]}}"#, modules.join(", "));
}

/// The calls of a host that runs the durable counter, and what it was
/// answered: it counts, its object is ended, and it counts on.
fn counter() -> Vec<String> {
    let mut host = Recorder::new();
    host.activate(0);
    host.bytes(
        "spawn",
        &spawning("durable_counter", "main", &[]),
        Native::spawn,
    );
    host.rest();
    let found = host.bytes("whereis", &asking("counter"), Native::whereis);
    let counter = u64::from_le_bytes(found.try_into().expect("a serial"));
    for now in [5, 10, 15] {
        host.inc(counter, now);
    }
    // The object is ended, and goes on at its last commit.
    host.end();
    host.activate(20);
    host.rest();
    host.bytes("whereis", &asking("counter"), Native::whereis);
    host.inc(counter, 25);
    host.steps
}

/// The calls of a host that runs the example of many durable actors
/// that wait (`ravm-host`'s `idle_actors.rasm`), and what it was
/// answered: of 600 at most eight are in memory, and none once they
/// have waited long enough; the next life has them all, each as it was.
fn idle_actors() -> Vec<String> {
    const ACTORS: u64 = 600;
    const LOADED: u64 = 8;
    const AFTER: u64 = 1_000;
    let config = [(13, LOADED), (14, AFTER)];
    let atom = |name| Term::atom(name).expect("an atom");
    let mut host = Recorder::new();
    host.bytes("load", &assembled(IDLE), Native::load);
    host.bytes("open", &opening(1, 0, &config), Native::open);
    let count = Term::Integer(ACTORS.cast_signed());
    let spawned = host.bytes(
        "spawn",
        &spawning("idle_actors", "main", &[count]),
        Native::spawn,
    );
    let main = u64::from_le_bytes(spawned.try_into().expect("a serial"));
    let sleepers: Vec<u64> = host
        .relieve()
        .iter()
        .filter_map(|record| match record {
            News::Began {
                serial,
                parent,
                durable: true,
            } if *parent == main => Some(*serial),
            _ => None,
        })
        .collect();
    assert_eq!(sleepers.len() as u64, ACTORS);
    let (actors, in_memory) = host.held();
    assert!(actors == ACTORS && in_memory <= LOADED, "{in_memory}");
    for index in [0, 7, 99, 300, 500] {
        host.bytes(
            "send",
            &sending(sleepers[index], &atom("poke")),
            Native::send,
        );
    }
    host.relieve();
    host.advance(AFTER.cast_signed());
    host.relieve();
    assert_eq!(host.held(), (ACTORS, 0));

    host.end();
    host.bytes("load", &assembled(IDLE), Native::load);
    host.bytes("open", &opening(1, AFTER, &config), Native::open);
    host.relieve();
    let (actors, in_memory) = host.held();
    assert!(actors == ACTORS && in_memory <= LOADED, "{in_memory}");
    for (index, pokes) in [(0, 1), (1, 0), (99, 1), (599, 0)] {
        host.bytes(
            "send",
            &sending(sleepers[index], &atom("stop")),
            Native::send,
        );
        let number = ACTORS.cast_signed() - i64::try_from(index).expect("small");
        let reason =
            Term::tuple(vec![Term::Integer(number), Term::Integer(pokes)]).expect("a tuple");
        let said = encode_document(&reason, Context::Storage, usize::MAX).expect("encodes");
        let ended = host.relieve();
        assert!(
            ended.iter().any(|record| matches!(record, News::Ended {
                serial, how: 2, reason: Some(reason),
            } if *serial == sleepers[index] && *reason == said)),
            "{ended:?}"
        );
    }
    assert_eq!(host.held().0, ACTORS - 4);
    host.steps
}

/// The conformance suites as a host of the boundary runs them
/// (`tests/common/conformance.rs`): the module files, and for every
/// case the calls of a shard of its own with what the runtime without
/// Wasm answered. A step `load` names its module by its place among
/// the files. A case that did not end as its line says is no tape for
/// another host, and ends this. After them the examples of durable
/// actors of `ravm-host`, each a tape of the lives of one shard, one of
/// a shard with actors of two releases, and one of an actor that goes
/// from one to the other.
fn conformance() {
    let mut files: Vec<String> = Vec::new();
    let mut suites = Vec::new();
    for suite in common::conformance::suites() {
        let first = files.len();
        files.extend(suite.modules.iter().map(|module| hex(module)));
        let mut cases = Vec::new();
        for case in &suite.cases {
            let tape = Tape::default();
            let run = common::conformance::run(Side::Taped(&tape), &suite, case);
            assert!(
                run.ended.as_ref() == Some(&case.expected),
                "{} {}: {:?}, and not {:?}",
                suite.name,
                case.name,
                run.ended,
                case.expected
            );
            let mut steps = tape.steps();
            for (nth, step) in steps.iter_mut().take(suite.modules.len()).enumerate() {
                let input = format!(r#""input": "{}""#, files[first + nth]);
                assert!(step.contains(&input), "a case begins with its modules");
                *step = step.replace(&input, &format!(r#""module": {}"#, first + nth));
            }
            cases.push(format!(
                r#"{{"name": "{}", "how": {}, "steps": [{}]}}"#,
                case.name,
                case.expected.how,
                steps.join(", ")
            ));
        }
        suites.push(format!(
            "{{\"name\": \"{}\", \"cases\": [\n  {}\n]}}",
            suite.name,
            cases.join(",\n  ")
        ));
    }
    // The cases across shards: the steps of two shards, each with its
    // shard, and a module wherever a life of either loads it.
    let suite = common::conformance::across();
    let first = files.len();
    files.extend(suite.modules.iter().map(|module| hex(module)));
    let mut cases = Vec::new();
    for case in &suite.cases {
        let tape = Tape::default();
        let run = common::conformance::run_across(Side::Taped(&tape), &suite, case);
        assert!(
            run.ended.as_ref() == Some(&case.expected),
            "across {}: {:?}, and not {:?}",
            case.name,
            run.ended,
            case.expected
        );
        let mut steps = tape.steps();
        for step in steps
            .iter_mut()
            .filter(|step| step.contains(r#""call": "load""#))
        {
            for (nth, file) in files[first..].iter().enumerate() {
                let input = format!(r#""input": "{file}""#);
                *step = step.replace(&input, &format!(r#""module": {}"#, first + nth));
            }
        }
        cases.push(format!(
            r#"{{"name": "{}", "how": {}, "steps": [{}]}}"#,
            case.name,
            case.expected.how,
            steps.join(", ")
        ));
    }
    let across = cases.join(",\n  ");
    let files: Vec<String> = files.iter().map(|file| format!(r#""{file}""#)).collect();
    // Actors of two releases side by side, in two lives of one shard
    // (specification §11).
    let releases = Tape::default();
    common::releases(Side::Taped(&releases), &MemoryStore::new());
    // An actor that goes to a release by a message, between the steps
    // it counts (specification §11; the log of `sim::upgrades`).
    let upgrades = Tape::default();
    common::run(
        Side::Taped(&upgrades),
        &sim::upgrades(),
        &MemoryStore::new(),
    );
    let examples = [
        ("durable_counter", counter()),
        ("idle_actors", idle_actors()),
        ("releases", releases.steps()),
        ("upgrades", upgrades.steps()),
    ]
    .map(|(name, steps)| {
        format!(
            "{{\"name\": \"{name}\", \"steps\": [{}]}}",
            steps.join(", ")
        )
    });
    println!(
        "{{\"modules\": [{}],\n\"suites\": [{}],\n\"across\": [\n  {across}\n],\n\"examples\": [{}]}}",
        files.join(", "),
        suites.join(",\n"),
        examples.join(",\n")
    );
}

/// The batch in which the herald tells the actor `serial` of the shard
/// `to` this Pid, as its record `number`.
fn heralding(to: u32, number: u64, serial: u64, pid: (u32, u64)) -> Vec<u8> {
    let pid = Term::Pid(Id::new(pid.0, pid.1).expect("a serial"));
    let document = encode_document(&pid, Context::Channel, usize::MAX).expect("encodes");
    let mut batch = channel::head(HERALD, to, 1);
    channel::push(
        &mut batch,
        (1, number),
        &channel::message(serial, &document),
    );
    batch
}

/// Shards without Wasm that send to each other, with everything
/// carried at once.
struct Far {
    shards: Vec<Native>,
    /// The number of the herald's last record for each.
    told: Vec<u64>,
}

impl Far {
    fn new(count: u32) -> Self {
        let shards = (1..=count)
            .map(|index| {
                let mut shard = Native::new(Box::new(MemoryStore::new()));
                shard.load(&assembled(FAR)).expect("loads");
                shard.open(&opening(index, 0, &[])).expect("opens");
                shard
            })
            .collect();
        Self {
            shards,
            told: vec![0; count as usize],
        }
    }

    fn spawn(&mut self, at: usize, input: &[u8]) -> u64 {
        let output = self.shards[at].spawn(input).expect("spawns");
        u64::from_le_bytes(output[..].try_into().expect("a serial"))
    }

    /// Tells the actor `serial` of the shard at `at` the Pid of the
    /// actor `of` of the shard at `shard`.
    fn tell(&mut self, at: usize, serial: u64, shard: usize, of: u64) {
        self.told[at] += 1;
        let batch = heralding(index(at), self.told[at], serial, (index(shard), of));
        self.shards[at].deliver(&batch).expect("is taken");
        self.rest();
    }

    /// Runs every shard and carries every batch and answer, until none
    /// has anything for another.
    fn rest(&mut self) {
        loop {
            let mut moved = false;
            for at in 0..self.shards.len() {
                while self.shards[at].run().expect("runs") == 1 {}
                let taken = self.shards[at].take().expect("gives");
                for record in news(&taken) {
                    let News::Applied { peer, mark } = record else {
                        continue;
                    };
                    if peer != HERALD {
                        let answer = common::answering(index(at), mark);
                        self.shards[peer as usize - 1]
                            .acked(&answer)
                            .expect("is taken");
                        self.shards[peer as usize - 1].persist().expect("commits");
                        moved = true;
                    }
                }
                let named = self.shards[at].channels().expect("gives");
                for peer in common::peers(&named) {
                    let batch = self.shards[at].batch(peer).expect("gives");
                    // One that has a batch not yet applied takes it in
                    // the next round.
                    let _ = self.shards[peer as usize - 1].deliver(&batch);
                    moved = true;
                }
            }
            if !moved {
                return;
            }
        }
    }

    /// What a request that asks the actor under `name` ends with.
    fn said(&mut self, at: usize, name: &str) -> Vec<u8> {
        let asker = self.spawn(at, &spawning("far", "said", &[atom(name)]));
        while self.shards[at].run().expect("runs") == 1 {}
        let taken = self.shards[at].take().expect("gives");
        news(&taken)
            .into_iter()
            .find_map(|record| match record {
                News::Ended { serial, reason, .. } if serial == asker => reason,
                _ => None,
            })
            .expect("the request ended with a reason")
    }
}

fn index(at: usize) -> u32 {
    u32::try_from(at + 1).expect("few")
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

/// The names of the gathers and of those that count: for each, the
/// shard it is in and the one its feed or its prey is in, from 0.
const GATHERS: [(&str, usize, usize); 4] = [("g0", 1, 0), ("g1", 0, 1), ("g2", 2, 0), ("g3", 0, 2)];
const COUNTERS: [(&str, &str, usize, usize); 2] = [("w0", "watcher", 0, 2), ("w1", "hunter", 1, 2)];

/// The inputs of three shards that send to each other, and what their
/// actors say at the end, by the runtime without Wasm: a gather for
/// each of [`GATHERS`], fed `count` numbers from another shard, and
/// for each of [`COUNTERS`] an actor that monitors a prey of another
/// shard or is linked with it, which is then ended.
fn channels(count: i64) {
    let mut far = Far::new(3);
    let field = |name: &str, input: &[u8]| format!(r#""{name}": "{}""#, hex(input));
    let feed = spawning_as("far", "feed", &[Term::Integer(count)], true);
    let burst = spawning_as("far", "burst", &[Term::Integer(count)], true);
    // A number every quarter of a second: for a sender that goes on.
    let drip = spawning_as(
        "far",
        "drip",
        &[Term::Integer(count), Term::Integer(250)],
        true,
    );
    let prey = spawning_as("far", "prey", &[], true);
    let stop = sending(0, &Term::Integer(1));
    let mut actors = Vec::new();
    let mut expected = Vec::new();
    for (nth, (name, at, from)) in GATHERS.into_iter().enumerate() {
        let input = spawning_as("far", "gather", &[atom(name)], true);
        let gather = far.spawn(at, &input);
        let feeder = far.spawn(from, if nth % 2 == 0 { &feed } else { &burst });
        far.tell(from, feeder, at, gather);
        actors.push(format!(
            r#"{{"name": "{name}", "at": {at}, "from": {from}, "spawn": "{}", "said": "{}"}}"#,
            hex(&input),
            hex(&spawning("far", "said", &[atom(name)]))
        ));
    }
    for (name, function, at, from) in COUNTERS {
        let input = spawning_as("far", function, &[atom(name)], true);
        let counter = far.spawn(at, &input);
        let victim = far.spawn(from, &prey);
        far.tell(at, counter, from, victim);
        let mut end = stop.clone();
        end[..8].copy_from_slice(&victim.to_le_bytes());
        far.shards[from].send(&end).expect("is sent");
        actors.push(format!(
            r#"{{"name": "{name}", "at": {at}, "from": {from}, "spawn": "{}", "said": "{}"}}"#,
            hex(&input),
            hex(&spawning("far", "said", &[atom(name)]))
        ));
    }
    far.rest();
    for (name, at) in GATHERS
        .iter()
        .map(|(name, at, _)| (*name, *at))
        .chain(COUNTERS.iter().map(|(name, _, at, _)| (*name, *at)))
    {
        expected.push(field(name, &far.said(at, name)));
    }
    let opens: Vec<String> = (1..=3)
        .map(|shard| format!(r#""{}""#, hex(&opening(shard, 0, &[]))))
        .collect();
    println!(
        r#"{{"load": ["{}"], "open": [{}], "herald": {HERALD}, {}, {}, {}, {}, {}, {}, "actors": [{}], "expected": {{{}}}}}"#,
        hex(&assembled(FAR)),
        opens.join(", "),
        field("feed", &feed),
        field("burst", &burst),
        field("drip", &drip),
        field("spin", &spawning("far", "spin", &[Term::Integer(40)])),
        field("prey", &prey),
        field("stop", &stop[8..]),
        actors.join(", "),
        expected.join(", ")
    );
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    match arguments.next().as_deref() {
        Some("spin") => {
            let reductions = arguments.next().and_then(|text| text.parse().ok());
            return spin(reductions.expect("spin REDUCTIONS"));
        }
        Some("sim") => {
            let crashing = match arguments.next().as_deref() {
                Some("durable") => false,
                Some("crashing") => true,
                _ => panic!("sim durable SEED, or sim crashing SEED"),
            };
            let seed = arguments.next().and_then(|text| text.parse().ok());
            return simulated(crashing, seed.expect("a seed"));
        }
        Some("plan") => {
            let wild = match arguments.next().as_deref() {
                Some("tied") => false,
                Some("wild") => true,
                _ => panic!("plan tied SEED SHARDS, or plan wild SEED SHARDS"),
            };
            let seed = arguments.next().and_then(|word| word.parse().ok());
            let shards = arguments.next().map_or(Some(2), |word| word.parse().ok());
            let (seed, shards) = seed.zip(shards).expect("a seed, and how many shards");
            return planned(wild, seed, shards);
        }
        Some("pump") => return pump(),
        Some("timers") => return timers(),
        Some("memory") => return memory(),
        Some("releases") => return releases(),
        Some("assemble") => return assembling(arguments),
        Some("measure") => return measure(),
        Some("hosts") => return hosts(arguments),
        Some("conformance") => return conformance(),
        Some("channels") => {
            let count = arguments.next().and_then(|text| text.parse().ok());
            return channels(count.expect("channels COUNT"));
        }
        Some("herald") => {
            let mut numbers = arguments.map(|text| text.parse::<u64>().expect("a number"));
            let mut next = || numbers.next().expect("herald TO NUMBER SERIAL SHARD OF");
            let (to, number, serial, shard, of) = (next(), next(), next(), next(), next());
            let narrow = |index: u64| u32::try_from(index).expect("the index of a shard");
            let batch = heralding(narrow(to), number, serial, (narrow(shard), of));
            return println!(r#"{{"batch": "{}"}}"#, hex(&batch));
        }
        Some(other) => {
            panic!(
                "no {other}: spin, sim, pump, timers, memory, releases, assemble, measure, conformance, \
                 channels or herald"
            )
        }
        None => {}
    }
    println!("[\n  {}\n]", counter().join(",\n  "));
}
