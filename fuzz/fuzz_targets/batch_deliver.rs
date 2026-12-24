//! Any bytes, given to a shard as the batch of another shard (contract
//! 08 §5, §6).
//!
//! The first byte chooses the shard: its slice, and whether it has a
//! store. The rest is the batch. The decoder must return, never panic,
//! and what it reads must be read the same when it is written again. A
//! shard that takes the batch applies it under its checks, whatever its
//! records say and whomever they name, and holds what it then holds
//! when it is given the same batch again: every record is at or below
//! the mark. Over a store, the shard that is built again from the rows
//! agrees with itself too.
#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use ravm_core::atoms::AtomTable;
use ravm_core::channel::{self, Body};
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Priority, Progress, Record, Shard};
use ravm_core::store::MemoryStore;
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;

/// The shard the seeds' batches are for.
const SHARD: u32 = 1;
/// Shard slices one run takes, at most, besides one for each record of
/// the batch: the shortest slice applies one record.
const SLICES: usize = 1_000;

/// The actors a record may be for: the first three serials.
const SOURCE: &str = r"
module w abi 1

; Takes messages for ever.
func sink/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    POP
none:
    TAIL_CALL sink/0
end

; Traps exits and takes messages for ever.
func trapper/0 export locals 0 stack 1
    ATOM true
    SET_TRAP_EXIT
    TAIL_CALL sink/0
end

; Ends with the message that comes.
func prey/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end
";

static WORLD: LazyLock<(AtomTable, Release)> = LazyLock::new(|| {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let module = assemble(SOURCE, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
    release.add(loaded).expect("a new name");
    (atoms, release)
});

fn open(config: Config, store: Option<&MemoryStore>) -> Shard {
    let (atoms, release) = WORLD.clone();
    match store {
        Some(store) => {
            Shard::open(SHARD, config, atoms, release, Box::new(store.clone())).expect("activates")
        }
        None => Shard::new(SHARD, config, atoms, release),
    }
}

/// Runs the shard until it has nothing to do, under its checks: a
/// batch of so many records is applied by then. How many actor slices
/// were run.
fn rest(shard: &mut Shard, records: usize) -> usize {
    let mut slices = 0;
    for _ in 0..SLICES + 2 * records {
        let progress = shard.run();
        slices += shard
            .take_records()
            .iter()
            .filter(|record| matches!(record, Record::Slice { .. }))
            .count();
        if let Err(what) = shard.check() {
            panic!("the shard does not agree with itself: {what}");
        }
        if let Err(what) = shard.check_stored() {
            panic!("the store does not hold the shard: {what}");
        }
        if progress != Progress::More {
            return slices;
        }
    }
    panic!("a batch of {records} records is not applied");
}

/// What a batch that is given again must leave as it was.
fn held(shard: &Shard, from: u32) -> (usize, (u64, u64), (u64, u64), Option<Vec<u8>>) {
    (
        shard.actors(),
        shard.memory(),
        shard.dropped(),
        shard.batch(from),
    )
}

fuzz_target!(|data: &[u8]| {
    let Some((choice, batch)) = data.split_first() else {
        return;
    };
    // The decoder, and what it reads written again.
    let read = channel::read(batch);
    if let Ok(read) = &read {
        let mut again = channel::head(read.from, read.to, read.records.len());
        for (position, range) in &read.records {
            let body = &batch[range.clone()];
            assert!(channel::is_body(body) || Body::read(body).is_none());
            let _ = channel::term_bytes(body);
            if let Some(known) = Body::read(body) {
                let encoded = known.encode();
                assert_eq!(Body::read(&encoded), Some(known));
            }
            channel::push(&mut again, *position, body);
        }
        // A batch that is too long when its numbers are written in
        // their shortest form was read from longer ones.
        if let Ok(same) = channel::read(&again) {
            assert_eq!((same.from, same.to), (read.from, read.to));
            let positions = |batch: &channel::Batch| -> Vec<channel::Position> {
                batch.records.iter().map(|(position, _)| *position).collect()
            };
            assert_eq!(positions(&same), positions(read));
        }
    }
    let config = Config {
        // A record that is applied costs twelve reductions and more.
        shard_slice: [12, 40, 1_000, 150_000][usize::from(choice & 3)],
        ..Config::default()
    };
    let store = (choice & 4 != 0).then(MemoryStore::new);
    let mut shard = open(config, store.as_ref());
    shard.trace_slices(true);
    for (function, durable) in [("sink", false), ("trapper", true), ("prey", true)] {
        let module = shard.atoms().lookup("w").expect("an atom");
        let function = shard.atoms().lookup(function).expect("an atom");
        let durable = durable && store.is_some();
        shard
            .spawn_durable(module, function, &[], Priority::Normal, durable)
            .expect("spawns");
    }
    rest(&mut shard, 0);
    if shard.deliver(batch).is_err() {
        // What is refused changes nothing.
        assert!(shard.check().is_ok() && shard.check_stored().is_ok());
        return;
    }
    let read = read.expect("a batch that is taken was read");
    let (from, records) = (read.from, read.records.len());
    rest(&mut shard, records);
    // The same again: every record is at or below the mark.
    let before = held(&shard, from);
    shard.deliver(batch).expect("is taken as before");
    // No actor runs: one that took a message again and waits as before
    // would hold what it held.
    assert_eq!(rest(&mut shard, records), 0, "an actor ran again");
    assert_eq!(held(&shard, from), before, "a record was applied twice");
    // And the next life, from the rows.
    if let Some(store) = &store {
        drop(shard);
        store.lose();
        let mut shard = open(config, Some(store));
        rest(&mut shard, 0);
        shard.deliver(batch).expect("is taken by the next life");
        rest(&mut shard, records);
    }
});
