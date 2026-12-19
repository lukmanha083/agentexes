//! Prints what a shard asks of its store, operation by operation, for the
//! workloads of persistence: a turn of a durable actor with little and
//! with much held (`turn_small`, `turn_list`, `turn_map`, `turn_binary`),
//! and a hundred actors that are spawned, dropped from memory, loaded and
//! recovered (`spawn_100`, `drop_100`, `load_100`, `recover_100`).
//!
//! ```sh
//! cargo run --release -p ravm-core --example writes \
//!     > cloudflare/experiments/src/experiments/writes.json
//! ```
//!
//! With `pending`, what is printed is what reaches the store below one
//! that keeps the open transaction in memory (`ravm_core::pending`), as
//! the store of a Durable Object will be asked:
//!
//! ```sh
//! cargo run --release -p ravm-core --example writes -- pending \
//!     > cloudflare/experiments/src/experiments/writes-pending.json
//! ```
//!
//! The experiments Worker replays these operations on a Durable Object
//! (`docs/ravm/platform.md`), which shows what the same turn writes, reads
//! and costs there. A key is given as it is, in hexadecimal; of a value
//! only its length, since no store looks into one. A change to what the
//! shard writes (contract 06 §5, §6) needs the file written again.

#[path = "../benches/workloads/mod.rs"]
mod workloads;

use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use ravm_core::pending::Pending;
use ravm_core::store::{Row, Store, StoreError};
use workloads::durable::{self, InMemory, Place, Programs, State};

/// Messages to the actor of a turn's trace: the last is the one measured.
const TURNS: u64 = 5;
/// Actors of the trace of a life.
const ACTORS: usize = 100;

/// The operations so far, each a JSON array.
type Log = Rc<RefCell<Vec<String>>>;

/// A store that writes down what it is asked.
#[derive(Debug)]
struct Watched {
    store: Box<dyn Store>,
    log: Log,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").expect("a string takes it");
        text
    })
}

fn quoted(key: Option<&[u8]>) -> String {
    key.map_or_else(|| "null".into(), |key| format!("\"{}\"", hex(key)))
}

impl Watched {
    fn note(&self, operation: String) {
        self.log.borrow_mut().push(operation);
    }
}

impl Store for Watched {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.note(format!("[\"get\",\"{table}\",\"{}\"]", hex(key)));
        self.store.get(table, key)
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.note(format!(
            "[\"put\",\"{table}\",\"{}\",{}]",
            hex(key),
            value.len()
        ));
        self.store.put(table, key, value)
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.note(format!("[\"delete\",\"{table}\",\"{}\"]", hex(key)));
        self.store.delete(table, key)
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.note(format!(
            "[\"delete_range\",\"{table}\",\"{}\",{}]",
            hex(from),
            quoted(to)
        ));
        self.store.delete_range(table, from, to)
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.note(format!("[\"next\",\"{table}\",\"{}\"]", hex(from)));
        self.store.next(table, from)
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.note(format!("[\"prev\",\"{table}\",{}]", quoted(before)));
        self.store.prev(table, before)
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        self.note("[\"commit\"]".into());
        self.store.commit()
    }
}

/// A place whose stores are watched.
#[derive(Default)]
struct Watching {
    place: InMemory,
    log: Log,
    /// Whether the shard's open transaction is kept in memory, above
    /// what is watched.
    pending: bool,
}

impl Watching {
    fn watched(&self, store: Box<dyn Store>) -> Box<dyn Store> {
        let watched = Watched {
            store,
            log: Rc::clone(&self.log),
        };
        if self.pending {
            Box::new(Pending::new(watched))
        } else {
            Box::new(watched)
        }
    }

    fn taken(&self) -> Vec<String> {
        self.log.take()
    }
}

impl Place for Watching {
    fn fresh(&self) -> Box<dyn Store> {
        self.watched(self.place.fresh())
    }

    fn again(&self) -> Box<dyn Store> {
        self.watched(self.place.again())
    }
}

/// One trace: what comes before, which the Worker only replays, and what
/// it measures.
fn trace(name: &str, before: &[String], measured: &[String], last: bool) {
    println!("  \"{name}\": {{");
    println!("    \"before\": [{}],", before.join(","));
    println!("    \"measured\": [{}]", measured.join(","));
    println!("  }}{}", if last { "" } else { "," });
}

fn main() {
    let pending = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("pending") => true,
        Some(other) => {
            eprintln!("writes: `{other}` is not `pending`");
            std::process::exit(2);
        }
    };
    let watching = || Watching {
        pending,
        ..Watching::default()
    };
    let programs = Programs::new();
    println!("{{");
    for state in State::ALL {
        let place = watching();
        durable::turns_of(&programs, &place, state, true, TURNS);
        let log = place.taken();
        // The last turn is what follows the last commit but one.
        let commits: Vec<usize> = (0..log.len())
            .filter(|at| log[*at] == "[\"commit\"]")
            .collect();
        let from = commits[commits.len() - 2] + 1;
        let held = match state {
            State::Small => "small",
            State::List => "list",
            State::Map => "map",
            State::Binary => "binary",
        };
        trace(&format!("turn_{held}"), &log[..from], &log[from..], false);
    }
    let place = watching();
    let steps: RefCell<Vec<(String, usize)>> = RefCell::default();
    durable::life(&programs, &place, ACTORS, &|step| {
        steps
            .borrow_mut()
            .push((step.into(), place.log.borrow().len()));
    });
    let (log, steps) = (place.taken(), steps.into_inner());
    for (at, (step, from)) in steps.iter().enumerate() {
        let to = steps.get(at + 1).map_or(log.len(), |(_, to)| *to);
        trace(
            &format!("{step}_{ACTORS}"),
            &log[..*from],
            &log[*from..to],
            at + 1 == steps.len(),
        );
    }
    println!("}}");
}
