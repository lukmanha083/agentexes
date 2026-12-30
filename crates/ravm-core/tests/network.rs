//! Several shards and a network between them that loses, repeats and
//! delays (specification §15; contract 08): `tests/common/net.rs` has
//! the plans and what is held of them.

#[path = "common/net.rs"]
mod net;
#[path = "common/sim.rs"]
mod sim;

use net::{Plan, Tally};
use ravm_core::shard::{Config, Priority, Progress, Shard};
use ravm_core::store::{MemoryStore, rows};
use ravm_format::term::{Id, Term};

/// Seeds of each kind of plan.
const SEEDS: u64 = 60;

fn plans(seed: u64) -> [Plan; 4] {
    [
        net::tied(seed, 2),
        net::tied(seed, 5),
        net::wild(seed, 2),
        net::wild(seed, 4),
    ]
}

#[test]
fn a_plan_gives_the_same_commit_sequence_each_time() {
    for seed in 0..SEEDS {
        for plan in plans(seed) {
            let first = net::sequence(&net::run(&plan));
            assert_eq!(first, net::sequence(&net::run(&plan)), "seed {seed}");
        }
    }
}

/// The plans do what they are for: a network that never lost a batch, or
/// actors that never had to have a message, would hold nothing.
#[test]
fn the_plans_lose_repeat_and_delay_and_their_actors_are_asked() {
    let mut all = [Tally::default(); 2];
    for seed in 0..SEEDS {
        for plan in plans(seed) {
            let tally = net::run(&plan).tally;
            let sum = &mut all[usize::from(plan.wild)];
            for (sum, more) in fields(sum).into_iter().zip(fields(&mut { tally })) {
                *sum += *more;
            }
        }
    }
    for (kind, tally) in ["tied", "wild"].into_iter().zip(all) {
        for (name, count) in [
            ("carried", tally.carried),
            ("twice", tally.twice),
            ("lost", tally.lost),
            ("answered", tally.answered),
            ("forgotten", tally.forgotten),
            ("severed", tally.severed),
            ("losses", tally.losses),
            ("rested", tally.rested),
        ] {
            assert!(count >= 5, "{kind}: {name} {count}");
        }
    }
    assert!(all[1].full >= 10, "wild: outbox_full {}", all[1].full);
    let tied = all[0];
    for (name, count) in [
        // A wild plan sends too little for an older batch to be under
        // way behind a newer one often.
        ("late", tied.late),
        ("whole", tied.whole),
        ("partial", tied.partial),
        ("gone", tied.gone),
        ("there", tied.there),
        ("shot", tied.shot),
    ] {
        assert!(count > 15, "tied: {name} {count}");
    }
}

/// The hunters that link and monitor in steps do each step in a turn of
/// its own, so that a plan cuts a batch and loses a shard between them:
/// the records for the prey's shard are committed one after the other.
/// A `YIELD` between the steps ends no turn (contract 05 §2.1), and the
/// plans held as much with the three in one commit (issue #205).
#[test]
fn a_step_of_a_hunter_that_links_twice_is_a_turn() {
    for function in ["fickle", "peeker"] {
        let store = MemoryStore::new();
        let (atoms, release) = sim::world_of(1, net::TIED);
        // A slice of the shard is one of the actor.
        let config = Config {
            shard_slice: 1,
            ..Config::default()
        };
        let stored = Box::new(store.clone());
        let mut shard = Shard::open(1, config, atoms, release, stored).expect("opens");
        let module = shard.atoms().lookup("w").expect("module atom");
        let entry = shard.atoms().lookup(function).expect("function atom");
        let prey = Term::Pid(Id::new(2, 1).expect("a serial"));
        shard
            .spawn_durable(module, entry, &[prey], Priority::Normal, true)
            .expect("spawns");
        // How many records the store has for the other shard, after each
        // slice.
        let mut held = Vec::new();
        loop {
            let progress = shard.run();
            let records = store
                .rows()
                .iter()
                .filter(|(table, _, _)| table == rows::OUTBOX)
                .count();
            if records > 0 && held.last() != Some(&records) {
                held.push(records);
            }
            if progress != Progress::More {
                break;
            }
        }
        assert_eq!(held, [1, 2, 3], "{function}");
    }
}

fn fields(tally: &mut Tally) -> [&mut u64; 15] {
    [
        &mut tally.carried,
        &mut tally.twice,
        &mut tally.late,
        &mut tally.lost,
        &mut tally.answered,
        &mut tally.forgotten,
        &mut tally.severed,
        &mut tally.losses,
        &mut tally.whole,
        &mut tally.partial,
        &mut tally.gone,
        &mut tally.there,
        &mut tally.shot,
        &mut tally.rested,
        &mut tally.full,
    ]
}

/// Writes seeds for the `batch_deliver` fuzz target:
/// `RAVM_WRITE_SEEDS=<directory> cargo test -p ravm-core --test network
/// -- --ignored`. A seed is a byte that chooses the shard, and a batch
/// for the first shard: those of the tied plans, one for each sequence
/// of kinds of record, the shortest first.
#[test]
#[ignore = "writes files; run it to refresh the fuzz seeds"]
#[cfg(not(target_family = "wasm"))]
fn write_fuzz_seeds() {
    use std::collections::BTreeMap;

    let directory = std::env::var("RAVM_WRITE_SEEDS").expect("RAVM_WRITE_SEEDS names a directory");
    let mut batches: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    for seed in 0..SEEDS {
        let plan = net::tied(seed, 3);
        let mut net = net::Net::new(&plan);
        for step in &plan.steps {
            net.apply(step);
            for replay in &net.shards[1..] {
                let Some(batch) = replay.shard.batch(1) else {
                    continue;
                };
                let read = ravm_core::channel::read(&batch).expect("a batch");
                let kinds: Vec<u8> = read
                    .records
                    .iter()
                    .map(|(_, range)| batch[range.start])
                    .collect();
                let kept = batches.entry(kinds).or_insert_with(|| batch.clone());
                if batch.len() < kept.len() {
                    *kept = batch;
                }
            }
        }
    }
    let mut shortest: Vec<Vec<u8>> = batches.into_values().collect();
    shortest.sort_by_key(Vec::len);
    assert!(shortest.len() >= 24, "{} batches", shortest.len());
    for (number, batch) in shortest.iter().take(24).enumerate() {
        let choice = u8::try_from(number % 8).expect("small");
        let seed = [&[choice][..], batch].concat();
        std::fs::write(format!("{directory}/batch-{number:02}.seed"), seed).expect("writes");
    }
}
