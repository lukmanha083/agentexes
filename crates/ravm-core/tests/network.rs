//! Several shards and a network between them that loses, repeats and
//! delays (specification §15; contract 08): `tests/common/net.rs` has
//! the plans and what is held of them.

#[path = "common/net.rs"]
mod net;
#[path = "common/sim.rs"]
mod sim;

use net::{Plan, Tally};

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
