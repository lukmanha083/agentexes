//! The examples of durable actors in `examples/` do what they say, over
//! the store in memory and over the one in a SQLite file (specification
//! §15): a counter server keeps its count when its shard is dropped and
//! activated again, and of many durable actors that wait few are in
//! memory.

use std::path::PathBuf;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_core::store::{MemoryStore, Store};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};
use ravm_host::sqlite::{Durability, SqliteStore};

const SHARD: u32 = 1;

const EXAMPLES: [(&str, &str); 2] = [
    (
        "durable_counter",
        include_str!("../examples/durable_counter.rasm"),
    ),
    ("idle_actors", include_str!("../examples/idle_actors.rasm")),
];

/// Where a shard's rows are, which outlives the shard.
enum Place {
    Memory(MemoryStore),
    File(PathBuf),
}

impl Place {
    /// Both kinds, new, for the test `name`.
    fn both(name: &str) -> [Self; 2] {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("examples-{name}.db"));
        for suffix in ["", "-journal"] {
            let mut side = path.clone().into_os_string();
            side.push(suffix);
            let _ = std::fs::remove_file(side);
        }
        [Self::Memory(MemoryStore::new()), Self::File(path)]
    }

    /// A shard activated over it. The one before must be dropped: a
    /// file is the store of one shard at a time.
    fn open(&self, config: Config) -> Shard {
        let store: Box<dyn Store> = match self {
            Self::Memory(store) => Box::new(store.clone()),
            Self::File(path) => {
                Box::new(SqliteStore::open_with(path, Durability::Off).expect("opens"))
            }
        };
        let mut atoms = AtomTable::default();
        let mut release = Release::new();
        for (file, source) in EXAMPLES {
            let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).unwrap_or_else(|error| {
                panic!("{file}.rasm:{}: {error} ({:?})", error.line, error.kind)
            });
            assert_eq!(module.name(), file);
            let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
            release.add(loaded).expect("a new name");
        }
        Shard::open(SHARD, config, atoms, release, store).expect("activates")
    }
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

fn pair(first: Term, second: i64) -> Term {
    Term::tuple(vec![first, Term::Integer(second)]).expect("a tuple")
}

/// Runs the shard until nothing is runnable, under its checks.
fn settle(shard: &mut Shard) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..1_000_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
        match progress {
            Progress::Idle => return records,
            Progress::More => {}
            Progress::Stopped => panic!("the store failed"),
        }
    }
    panic!("still runnable");
}

/// The same, and then until the shard has dropped from memory what it
/// does not keep there: one call drops a bounded number (contract 06
/// §8.3), and a shard that only has that left to do is idle.
fn rest(shard: &mut Shard) -> Vec<Record> {
    let records = settle(shard);
    loop {
        let before = shard.in_memory();
        assert_eq!(shard.run(), Progress::Idle);
        if shard.in_memory() == before {
            break;
        }
    }
    shard.check_stored().expect("is what the store holds");
    records
}

/// Starts `module:function` on `arguments` from outside.
fn spawn(shard: &mut Shard, module: &str, function: &str, arguments: &[Term]) -> Id {
    let atom = |name| shard.atoms().lookup(name).expect("an atom");
    let (module, function) = (atom(module), atom(function));
    shard
        .spawn(module, function, arguments, Priority::Normal)
        .expect("spawns")
}

/// The reason `pid` raised `exit` with, among `records`.
fn reason(shard: &Shard, records: &[Record], pid: Id) -> Term {
    records
        .iter()
        .find_map(|record| match record {
            Record::Exited {
                pid: ended,
                exit: Exit::Raised { reason, .. },
                remains,
            } if *ended == pid => Some(
                remains
                    .arena()
                    .export(*reason, shard.atoms())
                    .expect("a term"),
            ),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{pid:?} did not raise an exit"))
}

/// What the counter says its count is: an actor asks it.
fn asked(shard: &mut Shard) -> Term {
    let ask = spawn(shard, "durable_counter", "ask", &[]);
    let records = settle(shard);
    reason(shard, &records, ask)
}

#[test]
fn a_durable_counter_keeps_its_count_over_a_restart_of_the_shard() {
    for place in Place::both("counter") {
        let config = Config::default();
        let mut shard = place.open(config);
        spawn(&mut shard, "durable_counter", "main", &[]);
        settle(&mut shard);
        let counter = shard.whereis("counter").expect("it has the name");
        for _ in 0..3 {
            shard.send(counter, &atom("inc")).expect("sent");
        }
        settle(&mut shard);
        assert_eq!(asked(&mut shard), pair(atom("count"), 3));
        let incarnation = shard.incarnation();
        drop(shard);

        // The same actor, with its name and its count.
        let mut shard = place.open(config);
        settle(&mut shard);
        assert_eq!(shard.incarnation(), incarnation + 1);
        assert_eq!(shard.whereis("counter"), Some(counter));
        assert_eq!(asked(&mut shard), pair(atom("count"), 3));
        // Messages that were taken in and not yet looked at are kept
        // too: the shard is dropped before it has run.
        for _ in 0..2 {
            shard.send(counter, &atom("inc")).expect("sent");
        }
        assert!(shard.persist(), "the inputs are committed");
        drop(shard);

        let mut shard = place.open(config);
        settle(&mut shard);
        assert_eq!(asked(&mut shard), pair(atom("count"), 5));
        shard.send(counter, &atom("stop")).expect("sent");
        let records = settle(&mut shard);
        assert_eq!(reason(&shard, &records, counter), pair(atom("count"), 5));
        assert_eq!(shard.actors(), 0);
        drop(shard);

        // And an actor that has ended is not there again.
        let mut shard = place.open(config);
        settle(&mut shard);
        assert_eq!(shard.actors(), 0);
        assert_eq!(asked(&mut shard), atom("no_counter"));
    }
}

#[test]
fn of_many_idle_durable_actors_few_are_loaded() {
    const ACTORS: usize = 600;
    const LOADED: usize = 8;
    const AFTER: u64 = 1_000;
    for place in Place::both("idle") {
        let config = Config {
            max_loaded: LOADED,
            passivate_after: AFTER,
            ..Config::default()
        };
        let mut shard = place.open(config);
        let count = i64::try_from(ACTORS).expect("small");
        let main = spawn(&mut shard, "idle_actors", "main", &[Term::Integer(count)]);
        // Sleeper `count - i` is the i-th that was spawned.
        let sleepers: Vec<Id> = rest(&mut shard)
            .iter()
            .filter_map(|record| match record {
                Record::Spawned {
                    pid,
                    parent: Some(parent),
                    durable: true,
                    ..
                } if *parent == main => Some(*pid),
                _ => None,
            })
            .collect();
        assert_eq!(sleepers.len(), ACTORS);
        let number = |index: usize| count - i64::try_from(index).expect("small");

        // All of them are actors of the shard; few are in its memory.
        assert_eq!(shard.actors(), ACTORS);
        assert!(shard.in_memory() <= LOADED, "{}", shard.in_memory());

        // One that is poked is loaded for it, and the shard still holds
        // no more than it is to.
        let poked = [0, 7, 99, 300, 500];
        let (_, loaded) = shard.moved();
        for index in poked {
            shard.send(sleepers[index], &atom("poke")).expect("sent");
        }
        rest(&mut shard);
        assert_eq!(shard.moved().1 - loaded, 5);
        assert!(shard.in_memory() <= LOADED);
        assert_eq!(shard.actors(), ACTORS);

        // When they have all waited long enough, none is in memory.
        shard.advance(shard.now() + AFTER);
        rest(&mut shard);
        assert_eq!((shard.actors(), shard.in_memory()), (ACTORS, 0));
        drop(shard);

        // A shard that is activated again has them all, and again few
        // in memory once it has recovered.
        let mut shard = place.open(config);
        rest(&mut shard);
        assert_eq!(shard.actors(), ACTORS);
        assert!(shard.in_memory() <= LOADED, "{}", shard.in_memory());

        // Each is what it was: the poked ones know it.
        for index in [0, 1, 99, 100, 300, ACTORS - 1] {
            shard.send(sleepers[index], &atom("stop")).expect("sent");
            let records = settle(&mut shard);
            let pokes = i64::from(poked.contains(&index));
            assert_eq!(
                reason(&shard, &records, sleepers[index]),
                Term::tuple(vec![Term::Integer(number(index)), Term::Integer(pokes)])
                    .expect("a tuple"),
            );
        }
        assert_eq!(shard.actors(), ACTORS - 6);
    }
}
