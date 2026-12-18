//! The simulation of `ravm-core` over the store in a SQLite file: the
//! commit sequences, and the rows, are those of the same run over the
//! store in memory (contract 06 §2.4).

#[path = "../../ravm-core/tests/common/sim.rs"]
mod sim;

use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::path::PathBuf;

use ravm_core::shard::{Config, Shard};
use ravm_core::store::{Store, rows};
use ravm_format::term::Id;
use ravm_host::sqlite::{Durability, SqliteStore};

const SEEDS: u64 = 24;

/// A file of this name for one test, which is not there yet.
fn file(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("simulation-{name}.db"));
    for suffix in ["", "-journal"] {
        let mut side = path.clone().into_os_string();
        side.push(suffix);
        let _ = std::fs::remove_file(side);
    }
    path
}

fn open(path: &PathBuf) -> SqliteStore {
    SqliteStore::open_with(path, Durability::Off).expect("opens")
}

/// A shard that holds the world, activated over the file.
fn shard_over(config: Config, path: &PathBuf) -> Shard {
    let (atoms, release) = sim::world();
    Shard::open(sim::SHARD, config, atoms, release, Box::new(open(path))).expect("activates")
}

/// Every row of the tables a shard writes, by table and key.
fn stored(store: &dyn Store) -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let mut all = Vec::new();
    let mut tables = rows::ALL;
    tables.sort_unstable();
    for table in tables {
        let mut from = Vec::new();
        while let Some((key, value)) = store.next(table, &from).expect("reads") {
            from.clone_from(&key);
            from.push(0);
            all.push((String::from(table), key, value));
        }
    }
    all
}

/// The actors the rows know: the durable ones, and the volatile ones
/// that a recovery ends.
fn known(store: &dyn Store) -> BTreeSet<Id> {
    stored(store)
        .into_iter()
        .filter(|(table, _, _)| table == "actor" || table == "volatile")
        .filter_map(|(_, key, _)| rows::split(&key).and_then(|(serial, _)| NonZeroU64::new(serial)))
        .map(|serial| Id {
            shard: sim::SHARD,
            serial,
        })
        .collect()
}

#[test]
fn the_simulation_over_a_file_is_the_simulation_over_memory() {
    let mut compared = 0;
    for seed in 0..SEEDS {
        let log = sim::generate_durable(seed);
        let mut memory = sim::run(&log);
        let path = file(&format!("run-{seed}"));
        // The replay holds the store against the shard after every
        // event and every slice (`Shard::check_stored`), here too.
        let mut on_file = sim::run_in(shard_over(log.config, &path), &log);
        assert!(
            memory.sequence == on_file.sequence,
            "seed {seed}: the commit sequences differ"
        );
        // And the two stores hold the same bytes, where nothing is left
        // open.
        if memory.shard.persist() && on_file.shard.persist() {
            let expected = memory.store.as_ref().expect("a store").rows();
            drop(on_file);
            assert!(
                stored(&open(&path)) == expected,
                "seed {seed}: the rows differ"
            );
            compared += 1;
        }
    }
    assert!(compared > SEEDS / 2, "{compared}");
}

#[test]
fn a_shard_built_again_from_a_file_goes_on_as_one_built_again_from_memory() {
    let mut recovered = 0;
    for seed in 0..SEEDS {
        let log = sim::generate_durable(seed);
        let cut = log.events.len() / 2;
        let path = file(&format!("lives-{seed}"));
        // The first life, to the middle of the log.
        let mut memory = sim::Replay::new(log.config);
        let mut on_file = sim::Replay::bare(shard_over(log.config, &path));
        for event in &log.events[..cut] {
            memory.apply(event);
            on_file.apply(event);
        }
        assert!(
            memory.sequence == on_file.sequence,
            "seed {seed}: the first lives differ"
        );
        // Its memory is lost, and the open transaction with it.
        let store = memory.store.clone().expect("a store");
        drop(memory);
        drop(on_file);
        store.lose();
        assert!(
            stored(&open(&path)) == store.rows(),
            "seed {seed}: the rows a life left differ"
        );
        recovered += known(&store).len();
        // The second life, from what the first left.
        let mut memory = sim::Replay::recovering(sim::shard_over(log.config, &store), store);
        let actors = known(&open(&path));
        let mut on_file = sim::Replay::bare(shard_over(log.config, &path));
        on_file.spawned = actors;
        assert_eq!(on_file.shard.incarnation(), 2);
        for event in &log.events[cut..] {
            memory.apply(event);
            on_file.apply(event);
        }
        assert!(memory.settle() == on_file.settle());
        assert!(
            memory.sequence == on_file.sequence,
            "seed {seed}: the second lives differ"
        );
    }
    assert!(recovered > 20, "{recovered}");
}
