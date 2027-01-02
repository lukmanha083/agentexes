//! The module of `ravm-cf` in Wasmtime does what the runtime does
//! without Wasm (specification §12.4): over the store in memory and
//! over the one in a SQLite file, it passes the checks of a store, runs
//! the examples of durable actors, gives the commit sequences of the
//! simulation, and recovers from a loss at any write of a transaction.
//!
//! The test builds the module itself, with the profile `wasm-release`,
//! as a host's build does.

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use common::{
    News, Replay, Side, across, asking, conformance, net, news, opening, sending, sim, spawning,
};
use ravm_cf::runtime::Refusal;
use ravm_core::store::{MemoryStore, Store, TableRow, rows};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::Term;
use ravm_host::sqlite::{Durability, SqliteStore};
use ravm_wasmtime::native::Native;
use ravm_wasmtime::wasm::Module;
use ravm_wasmtime::{Boundary, Error};

const SEEDS: u64 = 24;

/// The module, built and compiled once.
fn module() -> &'static Module {
    static MODULE: OnceLock<Module> = OnceLock::new();
    MODULE.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = root.join("target");
        let built = Command::new(env!("CARGO"))
            .current_dir(&root)
            .args(["build", "--locked", "--profile", "wasm-release"])
            .args(["--target", "wasm32-unknown-unknown", "-p", "ravm-cf"])
            .arg("--target-dir")
            .arg(&target)
            .status()
            .expect("cargo runs");
        assert!(built.success(), "the module builds");
        let bytes = std::fs::read(target.join("wasm32-unknown-unknown/wasm-release/ravm_cf.wasm"))
            .expect("the module is there");
        Module::new(&bytes).expect("compiles")
    })
}

/// A file of this name for one test, which is not there yet.
fn file(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("wasm-{name}.db"));
    for suffix in ["", "-journal"] {
        let mut side = path.clone().into_os_string();
        side.push(suffix);
        let _ = std::fs::remove_file(side);
    }
    path
}

fn open(path: &PathBuf) -> Box<dyn Store> {
    Box::new(SqliteStore::open_with(path, Durability::Off).expect("opens"))
}

/// The rows of the file, which nothing has open.
fn rows_of(path: &PathBuf) -> Vec<TableRow> {
    sim::stored(&*open(path))
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

fn document(term: &Term) -> Vec<u8> {
    encode_document(term, Context::Storage, usize::MAX).expect("encodes")
}

/// Runs the shard until no actor is runnable, and gives what left it.
fn rest(instance: &mut dyn Boundary) -> Vec<News> {
    while instance.run().expect("runs") == 1 {}
    news(&instance.take().expect("is answered"))
}

/// The same, and then until the shard has dropped from memory what it
/// does not keep there: one run drops a bounded number (contract 06
/// §8.3), and a shard that only has that left to do is idle.
fn relieve(instance: &mut dyn Boundary) -> Vec<News> {
    let records = rest(instance);
    loop {
        let before = instance.status().expect("answers");
        assert_eq!(instance.run(), Ok(0));
        if instance.status().expect("answers") == before {
            return records;
        }
    }
}

#[test]
fn bytes_that_are_no_module_of_the_boundary_are_refused() {
    assert!(matches!(Module::new(b"RAVM"), Err(Error::Module(_))));
    // A module that Wasmtime takes, and that has none of the exports.
    let empty = Module::new(b"\0asm\x01\0\0\0").expect("compiles");
    let refused = empty.instantiate(Box::new(MemoryStore::new()));
    assert!(matches!(refused, Err(Error::Module(_))), "{refused:?}");
}

#[test]
fn both_stores_pass_the_checks_of_a_store_through_the_imports() {
    let path = file("conformance");
    let stores: [Box<dyn Store>; 2] = [Box::new(MemoryStore::new()), open(&path)];
    for store in stores {
        let mut instance = module().instantiate(store).expect("instantiates");
        let said = instance.check_store().expect("checks");
        assert!(said.is_empty(), "{}", String::from_utf8_lossy(&said));
        assert!(
            instance.asked().commits > 1 && instance.asked().reads > 50,
            "{:?}",
            instance.asked()
        );
        // The instance has no life after it (contract 07 §5).
        assert_eq!(
            instance.run(),
            Err(Error::Refused(Refusal::BadState.code()))
        );
        assert_eq!(instance.next_timer(), Ok(None));
    }
}

#[test]
fn what_a_call_refuses_it_refuses_in_wasm_as_without() {
    let sides = [Side::Native, Side::Wasm(module())];
    let answers = sides.map(|side| {
        let mut instance = side.instance(Box::new(MemoryStore::new()));
        let refusal = |result: Result<Vec<u8>, Error>| match result {
            Err(Error::Refused(code)) => code,
            other => panic!("{other:?}"),
        };
        let mut answers = vec![
            refusal(instance.status()),
            refusal(instance.take()),
            refusal(instance.load(b"RAVM")),
            refusal(instance.spawn(&spawning("w", "sink", &[]))),
        ];
        assert_eq!(instance.next_timer(), Ok(None));
        for bytes in common::modules() {
            instance.load(&bytes).expect("loads");
        }
        // A size beyond 32 bits is one no build takes (07 §3.2).
        let mut second = side.instance(Box::new(MemoryStore::new()));
        answers.push(refusal(second.open(&opening(1, 0, &[(3, 1 << 32)]))));
        assert_eq!(
            instance.open(&opening(1, 7, &[(3, u64::from(u32::MAX))])),
            Ok(vec![1, 0])
        );
        answers.extend([
            refusal(instance.open(&opening(1, 7, &[]))),
            refusal(instance.spawn(&spawning("w", "absent", &[]))),
            refusal(instance.spawn(&spawning("w", "sink", &[atom("never_seen")]))),
            refusal(instance.send(&sending(99, &atom("boom")))),
            refusal(instance.whereis(&[9])),
        ]);
        assert_eq!(instance.whereis(&asking("door")), Ok(vec![0; 8]));
        // The counts, and after them what is held against the shard, its
        // caps as it was opened, its number, and its volatile actors.
        assert_eq!(
            instance.status(),
            Ok(vec![
                0, 0, 0, 1, 0, 0, 0, 255, 255, 255, 255, 15, 128, 128, 128, 24, 1, 0
            ])
        );
        // A module is loaded into the shard that runs, and one of a name
        // that it has is refused.
        let fresh = assemble(
            "module fresh abi 1\nfunc f/0 export locals 0 stack 1\n    NIL\n    RETURN\nend\n",
            DEFAULT_MAX_MODULE_BYTES,
        )
        .expect("assembles");
        assert_eq!(instance.load(fresh.as_bytes()), Ok(fresh.hash().to_vec()));
        answers.push(refusal(instance.load(fresh.as_bytes())));
        assert!(instance.spawn(&spawning("fresh", "f", &[])).is_ok());
        answers
    });
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0], [-2, -2, -9, -2, -3, -2, -4, -8, -6, -3, -9]);
}

/// Actors of two releases run side by side, each with the `lib` of its
/// own, in the life that declared the second release and in the next
/// (specification §11): natively, and the same through the module.
#[test]
fn actors_of_two_releases_are_each_on_their_own_in_wasm_as_without() {
    let memory = MemoryStore::new();
    let native = common::releases(Side::Native, &memory);
    let (one, two) = (
        Some(document(&Term::Integer(1))),
        Some(document(&Term::Integer(2))),
    );
    assert_eq!(native.refused, [-13, -13, -3, -9, -13, -13, -13, -3, -3]);
    assert_eq!(native.lives[0], [one.clone(), two.clone()]);
    assert_eq!(native.lives[1], [one.clone(), two.clone(), two]);
    // Two actors waited for a module and were given it, and one was
    // told that there is none (contract 05 §10).
    let undef = Some(document(&Term::atom("undef").expect("an atom")));
    assert_eq!(native.waited, [one.clone(), one.clone(), undef]);
    // A shard that may read no row takes nothing away; one that may,
    // the release 1 and its module, and then the module again.
    assert_eq!(native.retired[0], [0, 0, 0]);
    assert_eq!(native.retired[1][..7], [1, 1, 1, 0, 0, 0, 1]);
    assert_eq!(native.retired[2][..3], [1, 0, 1]);
    let gone = ravm_format::module::hash(&common::assembled(&common::RELEASES)[1]);
    assert_eq!(native.retired[1][7..], gone);
    assert_eq!(native.retired[2][3..], gone);
    // A store with an actor of a release has the format 4.
    let format = |rows: &[TableRow]| {
        rows.iter()
            .find(|(table, key, _)| table == rows::META && key == rows::FORMAT.as_bytes())
            .map(|(_, _, value)| value.clone())
    };
    assert_eq!(format(&memory.rows()), Some(vec![4]));

    let over_memory = MemoryStore::new();
    assert_eq!(common::releases(Side::Wasm(module()), &over_memory), native);
    assert_eq!(over_memory.rows(), memory.rows());
}

/// The steps of the durable counter of `ravm-host`'s examples, through
/// the boundary. Gives the serial of the counter.
fn count(instance: &mut dyn Boundary) -> u64 {
    let counter = assemble(
        include_str!("../../ravm-host/examples/durable_counter.rasm"),
        DEFAULT_MAX_MODULE_BYTES,
    )
    .expect("assembles");
    assert_eq!(
        instance.load(counter.as_bytes()),
        Ok(counter.hash().to_vec())
    );
    assert_eq!(instance.open(&opening(1, 0, &[])), Ok(vec![1, 0]));
    instance
        .spawn(&spawning("durable_counter", "main", &[]))
        .expect("spawns");
    rest(instance);
    let found = instance.whereis(&asking("counter")).expect("answers");
    let serial = u64::from_le_bytes(found.try_into().expect("a serial"));
    assert_ne!(serial, 0);
    for time in [5, 10, 15] {
        assert_eq!(instance.send(&sending(serial, &atom("inc"))), Ok(vec![]));
        assert_eq!(instance.advance(time), Ok(0));
        rest(instance);
    }
    assert_eq!(
        instance.status(),
        Ok(vec![
            1, 1, 0, 1, 0, 80, 0, 128, 128, 1, 128, 128, 128, 24, 1, 0
        ])
    );
    serial
}

#[test]
fn a_durable_counter_leaves_the_rows_in_wasm_that_it_leaves_without() {
    let memory = MemoryStore::new();
    let mut native = Native::new(Box::new(memory.clone()));
    let serial = count(&mut native);
    let expected = memory.rows();
    assert!(expected.len() > 5, "{}", expected.len());

    let path = file("counter");
    let over_memory = MemoryStore::new();
    let stores: [Box<dyn Store>; 2] = [Box::new(over_memory.clone()), open(&path)];
    for store in stores {
        let mut instance = module().instantiate(store).expect("instantiates");
        assert_eq!(count(&mut instance), serial);
        assert_eq!(instance.asked(), native.asked());
        assert_eq!(sim::stored(instance.store()), expected);
    }
    assert_eq!(rows_of(&path), expected);

    // In the next instance the counter is there again, and waits in
    // the store until something is for it.
    for store in [Box::new(over_memory) as Box<dyn Store>, open(&path)] {
        let mut instance = module().instantiate(store).expect("instantiates");
        let counter = assemble(
            include_str!("../../ravm-host/examples/durable_counter.rasm"),
            DEFAULT_MAX_MODULE_BYTES,
        )
        .expect("assembles");
        instance.load(counter.as_bytes()).expect("loads");
        assert_eq!(instance.open(&opening(1, 20, &[])), Ok(vec![2, 1]));
        rest(&mut instance);
        assert_eq!(
            instance.status(),
            Ok(vec![
                1, 0, 0, 1, 0, 0, 0, 128, 128, 1, 128, 128, 128, 24, 1, 0
            ])
        );
        assert_eq!(
            instance.whereis(&asking("counter")),
            Ok(serial.to_le_bytes().to_vec())
        );
        assert_eq!(instance.send(&sending(serial, &atom("inc"))), Ok(vec![]));
        rest(&mut instance);
        assert_eq!(
            instance.status(),
            Ok(vec![
                1, 1, 0, 1, 0, 80, 0, 128, 128, 1, 128, 128, 128, 24, 1, 0
            ])
        );
    }
}

#[test]
fn of_many_idle_durable_actors_few_are_in_the_memory_of_the_module() {
    const ACTORS: u64 = 600;
    const LOADED: u64 = 8;
    const AFTER: i64 = 1_000;
    let idle = assemble(
        include_str!("../../ravm-host/examples/idle_actors.rasm"),
        DEFAULT_MAX_MODULE_BYTES,
    )
    .expect("assembles");
    // `actors` and `in_memory` of `ravm_status`: both fit a byte or two.
    let held = |instance: &mut dyn Boundary| {
        let status = instance.status().expect("answers");
        let mut input = ravm_format::wire::Reader::new(&status);
        (
            input.uleb64().expect("actors"),
            input.uleb64().expect("in memory"),
        )
    };
    let path = file("idle");
    let memory = MemoryStore::new();
    let stores = || -> [Box<dyn Store>; 2] { [Box::new(memory.clone()), open(&path)] };
    let config = [(13, LOADED), (14, AFTER.cast_unsigned())];
    let mut sleepers = Vec::new();
    for store in stores() {
        let mut instance = module().instantiate(store).expect("instantiates");
        instance.load(idle.as_bytes()).expect("loads");
        instance.open(&opening(1, 0, &config)).expect("opens");
        let count = Term::Integer(ACTORS.cast_signed());
        let spawned = instance
            .spawn(&spawning("idle_actors", "main", &[count]))
            .expect("spawns");
        let main = u64::from_le_bytes(spawned.try_into().expect("a serial"));
        sleepers = relieve(&mut instance)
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
        let (actors, in_memory) = held(&mut instance);
        assert!(actors == ACTORS && in_memory <= LOADED, "{in_memory}");
        for index in [0, 7, 99, 300, 500] {
            let poke = sending(sleepers[index], &atom("poke"));
            assert_eq!(instance.send(&poke), Ok(vec![]));
        }
        relieve(&mut instance);
        // When they have all waited long enough, none is in memory.
        instance.advance(AFTER).expect("advances");
        relieve(&mut instance);
        assert_eq!(held(&mut instance), (ACTORS, 0));
    }
    // An instance that is activated again has them all, and each is
    // what it was: the poked ones know it.
    for store in stores() {
        let mut instance = module().instantiate(store).expect("instantiates");
        instance.load(idle.as_bytes()).expect("loads");
        assert_eq!(
            instance.open(&opening(1, AFTER.cast_unsigned(), &config)),
            Ok(vec![2, 1])
        );
        relieve(&mut instance);
        let (actors, in_memory) = held(&mut instance);
        assert!(actors == ACTORS && in_memory <= LOADED, "{in_memory}");
        for (index, pokes) in [(0, 1), (1, 0), (99, 1), (599, 0)] {
            let stop = sending(sleepers[index], &atom("stop"));
            assert_eq!(instance.send(&stop), Ok(vec![]));
            let number = ACTORS.cast_signed() - i64::try_from(index).expect("small");
            let reason =
                Term::tuple(vec![Term::Integer(number), Term::Integer(pokes)]).expect("a tuple");
            let ended = relieve(&mut instance);
            assert!(
                ended.iter().any(|record| matches!(record, News::Ended {
                    serial, reason: Some(said), ..
                } if *serial == sleepers[index] && *said == document(&reason))),
                "{ended:?}"
            );
        }
        assert_eq!(held(&mut instance).0, ACTORS - 4);
    }
}

#[test]
fn the_simulation_through_the_module_is_the_simulation_without_wasm() {
    let mut ends = [0; 12];
    let (mut commits, mut over_files) = (0, 0);
    for seed in 0..SEEDS {
        let log = sim::generate_durable(seed);
        let stores = [MemoryStore::new(), MemoryStore::new()];
        let native = common::run(Side::Native, &log, &stores[0]);
        let wasm = common::run(Side::Wasm(module()), &log, &stores[1]);
        assert!(
            native.sequence == wasm.sequence,
            "seed {seed}: the commit sequences differ"
        );
        assert!(
            stores[0].rows() == stores[1].rows(),
            "seed {seed}: the rows differ"
        );
        for (sum, ended) in ends.iter_mut().zip(wasm.ends) {
            *sum += ended;
        }
        commits += stores[1].commits();
        // And over a file, for some: the same sequence, and the rows.
        if seed % 4 == 0 {
            let path = file(&format!("run-{seed}"));
            let mut replay =
                Replay::new(Side::Wasm(module()), log.config, &[], false, || open(&path));
            for event in &log.events {
                replay.apply(event);
            }
            let on_file = replay.finish();
            assert!(
                on_file.sequence == wasm.sequence,
                "seed {seed}: the commit sequence over a file differs"
            );
            drop(on_file);
            assert!(
                rows_of(&path) == stores[1].rows(),
                "seed {seed}: the file differs"
            );
            over_files += 1;
        }
    }
    // The logs did something: actors ended in most of the ways there
    // are, by signals among them, and much was committed.
    assert!(
        ends[0] > 50 && ends[8] > 20 && commits > 500,
        "{ends:?} {commits}"
    );
    assert!(
        ends.iter().filter(|ended| **ended > 0).count() >= 7,
        "{ends:?}"
    );
    assert_eq!(over_files, 6);
}

#[test]
fn a_log_with_losses_through_the_module_is_that_log_without_wasm() {
    let mut lost = 0;
    for seed in 0..SEEDS {
        let log = sim::generate_crashing(seed);
        let stores = [MemoryStore::new(), MemoryStore::new()];
        let replays = [Side::Native, Side::Wasm(module())]
            .into_iter()
            .zip(&stores)
            .map(|(side, store)| {
                let mut replay = Replay::in_memory(side, log.config, &[], store);
                for event in &log.events {
                    replay.apply(event);
                }
                replay.finish()
            })
            .collect::<Vec<_>>();
        let (native, wasm) = (&replays[0], &replays[1]);
        assert!(
            native.sequence == wasm.sequence,
            "seed {seed}: the commit sequences differ"
        );
        // What each loss left in the store is the same.
        assert_eq!(native.lives, wasm.lives, "seed {seed}");
        assert!(
            native.losses == wasm.losses,
            "seed {seed}: a loss left other rows"
        );
        assert!(
            stores[0].rows() == stores[1].rows(),
            "seed {seed}: the rows differ"
        );
        lost += wasm.losses.len();
    }
    assert!(lost > 100, "{lost}");
}

/// A replay of `events` whose first life fails at `write`, if the
/// events write that much: its sequence, the rows the loss left, and
/// the rows at the end. The replay itself holds what a loss left
/// against the last commit.
type Lost = (Vec<u8>, Vec<TableRow>, Vec<TableRow>);

fn lose(side: Side<'_>, log: &sim::Log, events: &[sim::Event], write: u64) -> Option<Lost> {
    let store = MemoryStore::new();
    let mut replay = Replay::in_memory(side, log.config, &[write], &store);
    for event in events {
        replay.apply(event);
    }
    let replay = replay.finish();
    let left = replay.losses.first()?.clone();
    assert!(replay.lives >= 2);
    Some((replay.sequence, left, store.rows()))
}

#[test]
fn an_instance_lost_at_any_write_recovers_as_the_runtime_does_without_wasm() {
    let log = sim::generate_durable(3);
    let events = sim::steps(&log);
    let (mut losses, mut cut) = (0, 0);
    let mut last = None;
    for write in 0.. {
        let Some(wasm) = lose(Side::Wasm(module()), &log, &events, write) else {
            break;
        };
        // Held against the runtime without Wasm: the same sequence,
        // and the same rows.
        let native = lose(Side::Native, &log, &events, write).expect("as many writes");
        assert!(native.0 == wasm.0, "a loss at write {write} led elsewhere");
        assert!(native.1 == wasm.1 && native.2 == wasm.2, "write {write}");
        // Losses within one transaction leave the same rows.
        cut += u32::from(last.as_ref() == Some(&wasm.1));
        last = Some(wasm.1);
        losses += 1;
    }
    assert!(losses > 100 && cut > losses / 2, "{losses} {cut}");
}

/// Specification §11: an actor behind the boundary goes to a release
/// that was declared to the shard that runs, by a message, and counts
/// every step once, those before in the release it was of; the same
/// through the module as without Wasm, in memory and over the file.
#[test]
fn an_upgrade_through_the_module_is_that_of_the_runtime_without_wasm() {
    let log = sim::upgrades();
    let stores = [MemoryStore::new(), MemoryStore::new()];
    let native = common::run(Side::Native, &log, &stores[0]);
    let wasm = common::run(Side::Wasm(module()), &log, &stores[1]);
    assert!(native.sequence == wasm.sequence, "the sequences differ");
    assert!(stores[0].rows() == stores[1].rows(), "the rows differ");
    let (old, new) = sim::UPGRADED;
    let counts = Term::tuple(vec![Term::Integer(old), Term::Integer(new)]).expect("a pair");
    let said = wasm
        .reasons
        .iter()
        .filter(|reason| **reason == document(&counts))
        .count();
    // The durable actor counted these; the other one, which had fewer
    // steps, ended too.
    assert_eq!((said, wasm.reasons.len()), (1, 2), "{:?}", wasm.reasons);
}

/// Contract 09 §9: a shard behind the boundary is given its resources,
/// its actors are started with them, and what they ask of the host
/// leaves in `ravm_take` and is answered by `ravm_begun` and
/// `ravm_result`, the same through the module as without Wasm, and so
/// at every write the instance can be lost at.
#[test]
fn requests_through_the_module_are_those_of_the_runtime_without_wasm() {
    let log = sim::requests();
    let events = sim::steps(&log);
    let stores = [MemoryStore::new(), MemoryStore::new()];
    let native = common::run(Side::Native, &log, &stores[0]);
    let wasm = common::run(Side::Wasm(module()), &log, &stores[1]);
    assert!(native.sequence == wasm.sequence, "the sequences differ");
    assert!(stores[0].rows() == stores[1].rows(), "the rows differ");
    // The log does what it is there for: requests were answered, timed
    // out and made once, and none is left.
    let pair = |tag: &str, value: Term| Term::tuple(vec![atom(tag), value]).expect("a pair");
    let said = |reasons: &[Vec<u8>], reason: &Term| reasons.contains(&document(reason));
    for reason in [
        pair("asked", pair("ok", Term::Integer(41))),
        pair("asked", pair("error", atom("timeout"))),
        pair("wrote", pair("ok", Term::Integer(5))),
        pair("wrote", pair("ok", Term::Integer(9))),
    ] {
        assert!(said(&wasm.reasons, &reason), "{reason:?}");
    }
    assert!(wasm.asked.is_empty(), "{:?}", wasm.asked);
    let count = |table: &str| {
        let rows = stores[1].rows();
        rows.iter().filter(|(name, _, _)| name == table).count()
    };
    assert_eq!((count("host_call"), count("capability")), (0, 5));

    let (mut losses, mut interrupted) = (0, 0);
    let unknown = pair("wrote", pair("error", atom("interrupted")));
    for write in 0.. {
        let store = MemoryStore::new();
        let mut replay = Replay::in_memory(Side::Wasm(module()), log.config, &[write], &store);
        for event in &events {
            replay.apply(event);
        }
        let replay = replay.finish();
        if replay.losses.is_empty() {
            break;
        }
        let native = lose(Side::Native, &log, &events, write).expect("as many writes");
        assert!(
            native.0 == replay.sequence,
            "a loss at write {write} led elsewhere"
        );
        assert!(native.2 == store.rows(), "write {write}");
        interrupted += u32::from(said(&replay.reasons, &unknown));
        losses += 1;
    }
    // A statement that was begun when the instance was lost is answered
    // by the shard itself, in some of the losses.
    assert!(losses > 80 && interrupted > 0, "{losses} {interrupted}");
}

/// The module the remote test of the channels gives its shards
/// (`cloudflare/runtime/scripts/channels.mjs`) is one the runtime takes.
#[test]
fn the_actors_of_the_remote_test_of_the_channels_are_a_module() {
    let source = include_str!("../../../cloudflare/runtime/modules/far.rasm");
    let module = assemble(source, DEFAULT_MAX_MODULE_BYTES)
        .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind));
    let mut instance = Native::new(Box::new(MemoryStore::new()));
    assert!(instance.load(module.as_bytes()).is_ok());
}

/// The plans of a seed: tied and wild, of two shards and of more.
fn plans(seed: u64) -> [net::Plan; 4] {
    [
        net::tied(seed, 2),
        net::tied(seed, 5),
        net::wild(seed, 2),
        net::wild(seed, 4),
    ]
}

fn stores(count: usize) -> Vec<MemoryStore> {
    (0..count).map(|_| MemoryStore::new()).collect()
}

/// Contract 08 §10: several shards behind the boundary, with a network
/// between them that loses, repeats and delays their batches and
/// answers, and instances that are lost, come to what they come to
/// without Wasm.
#[test]
fn plans_of_several_shards_through_the_module_are_those_without_wasm() {
    let mut sum = across::Tally::default();
    let (mut rested, mut full) = (0, 0);
    for seed in 0..SEEDS {
        for (which, plan) in plans(seed).iter().enumerate() {
            let memory = [stores(plan.shards), stores(plan.shards)];
            let native = across::run(Side::Native, plan, &memory[0]);
            let wasm = across::run(Side::Wasm(module()), plan, &memory[1]);
            assert!(
                native.sequence() == wasm.sequence(),
                "seed {seed}, plan {which}: the commit sequences differ"
            );
            assert_eq!(native.tally, wasm.tally, "seed {seed}, plan {which}");
            for (place, (native, wasm)) in native.shards.iter().zip(&wasm.shards).enumerate() {
                assert!(
                    native.lives == wasm.lives && native.losses == wasm.losses,
                    "seed {seed}, plan {which}: a loss of the shard at {place} left other rows"
                );
                assert!(
                    memory[0][place].rows() == memory[1][place].rows(),
                    "seed {seed}, plan {which}: the rows of the shard at {place} differ"
                );
                full += wasm.ends[11];
            }
            let tally = wasm.tally;
            sum.carried += tally.carried;
            sum.busy += tally.busy;
            sum.answered += tally.answered;
            sum.heralded += tally.heralded;
            sum.got += tally.got;
            sum.losses += tally.losses;
            sum.severed += tally.severed;
            // A tied plan always rests, or its run ends.
            rested += u64::from(plan.wild && tally.rested);
        }
    }
    // The plans did what they are for: batches and answers crossed,
    // instances were lost, a batch met another, and a channel was full.
    assert!(
        sum.carried > 500 && sum.answered > 500 && sum.heralded > 300 && sum.losses > 100,
        "{sum:?}"
    );
    // And the numbers of a tied plan arrived, each the next.
    assert!(
        sum.busy > 20 && full >= 3 && sum.got > 300 && sum.severed >= 5,
        "{sum:?} {full}"
    );
    assert!(rested >= SEEDS, "{rested}");
}

#[test]
fn a_plan_of_several_shards_over_files_is_the_plan_over_memory() {
    for seed in [1, 6, 11] {
        for (which, plan) in [net::tied(seed, 2), net::wild(seed, 3)].iter().enumerate() {
            let memory = stores(plan.shards);
            let in_memory = across::run(Side::Wasm(module()), plan, &memory);
            let paths: Vec<PathBuf> = (0..plan.shards)
                .map(|place| file(&format!("plan-{seed}-{which}-{place}")))
                .collect();
            let mut on_files = across::Net::new(Side::Wasm(module()), plan, |place| {
                let path = paths[place].clone();
                (Box::new(move || open(&path)), None)
            });
            for step in &plan.steps {
                on_files.apply(step);
            }
            let on_files = on_files.finish();
            assert!(
                on_files.sequence() == in_memory.sequence(),
                "seed {seed}, plan {which}: the commit sequence over files differs"
            );
            assert!(on_files.tally.losses == in_memory.tally.losses);
            drop(on_files);
            for (path, store) in paths.iter().zip(&memory) {
                assert!(
                    rows_of(path) == store.rows(),
                    "seed {seed}, plan {which}: a file differs"
                );
            }
        }
    }
}

/// The exit criterion of M6 (specification §15): every case of the
/// semantic suite and of the suite of the standard library ends as its
/// line says when a host of the boundary runs it, and the module in
/// Wasmtime answers every call of it as the runtime without Wasm does.
#[test]
fn the_conformance_suites_are_the_same_through_the_module_as_without_wasm() {
    let mut cases = 0;
    let mut wrong = Vec::new();
    for suite in conformance::suites() {
        for case in &suite.cases {
            cases += 1;
            let native = conformance::run(Side::Native, &suite, case);
            if native.ended.as_ref() != Some(&case.expected) {
                wrong.push(format!(
                    "{} {}: {:?}, and not {:?}",
                    suite.name, case.name, native.ended, case.expected
                ));
            }
            let wasm = conformance::run(Side::Wasm(module()), &suite, case);
            assert!(
                wasm == native,
                "{} {} differs in Wasm",
                suite.name,
                case.name
            );
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(cases >= 483, "{cases} cases");
}

/// The cases across shards end as their lines say, and every answer of
/// every call of both shards is the same through the module.
#[test]
fn the_cases_across_shards_are_the_same_through_the_module_as_without_wasm() {
    let suite = conformance::across();
    let mut wrong = Vec::new();
    for case in &suite.cases {
        let native = conformance::run_across(Side::Native, &suite, case);
        if native.ended.as_ref() != Some(&case.expected) {
            wrong.push(format!(
                "{}: {:?}, and not {:?}",
                case.name, native.ended, case.expected
            ));
        }
        let wasm = conformance::run_across(Side::Wasm(module()), &suite, case);
        assert!(wasm == native, "{} differs in Wasm", case.name);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(suite.cases.len() >= 25, "{} cases", suite.cases.len());
}
