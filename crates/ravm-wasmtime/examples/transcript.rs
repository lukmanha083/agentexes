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
//! A step is `{"call": NAME, ...}`. With `"input"` and `"output"` the
//! bytes in hexadecimal; with `"result"` the number an export without
//! bytes gave. `rows` is no call of the boundary: it has how many rows
//! the store holds, and the SHA-256 of them (for each, in the order of
//! table and key: the table, the key and the value, each after its
//! length in four bytes, little-endian). `end` ends the instance as the
//! loss of its memory does; the calls after it are those of the next.

#[path = "../tests/common/mod.rs"]
mod common;

use common::{asking, opening, sending, spawning};
use ravm_core::store::MemoryStore;
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, hash};
use ravm_format::rasm::assemble;
use ravm_format::term::Term;
use ravm_wasmtime::native::Native;
use ravm_wasmtime::{Boundary, Error};

const COUNTER: &str = include_str!("../../ravm-host/examples/durable_counter.rasm");

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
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
    /// notes the rows.
    fn rest(&mut self) {
        loop {
            let ran = self.instance.run();
            if self.number("run", ran) == 0 {
                break;
            }
        }
        self.bytes("take", &[], |instance, _| instance.take());
        self.bytes("status", &[], |instance, _| instance.status());
        let rows = self.store.rows();
        let mut all = Vec::new();
        for (table, key, value) in &rows {
            for part in [table.as_bytes(), key, value] {
                all.extend_from_slice(&u32::try_from(part.len()).expect("small").to_le_bytes());
                all.extend_from_slice(part);
            }
        }
        self.steps.push(format!(
            r#"{{"call": "rows", "count": {}, "sha256": "{}"}}"#,
            rows.len(),
            hex(&hash(&all))
        ));
    }

    /// Loads the counter and activates the shard at `now`.
    fn activate(&mut self, now: u64) {
        let module = assemble(COUNTER, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
        self.bytes("load", module.as_bytes(), Native::load);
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
    let spinner = Term::atom("spinner").expect("an atom");
    let steps = [
        ("load", hex(world)),
        ("open", hex(&opening(1, 0, &config))),
        // Durable, so that the slice has rows to commit when it ends.
        (
            "spawn",
            hex(&spawning("w", "durable", &[spinner, Term::Nil])),
        ),
    ]
    .map(|(call, input)| format!(r#"{{"call": "{call}", "input": "{input}"}}"#));
    println!("[\n  {}\n]", steps.join(",\n  "));
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() == Some("spin") {
        let reductions = arguments.next().and_then(|text| text.parse().ok());
        return spin(reductions.expect("spin REDUCTIONS"));
    }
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
    println!("[\n  {}\n]", host.steps.join(",\n  "));
}
