//! Measures what a reduction costs in CPU time, for each kind of work
//! (specification §9.3). The numbers in `docs/ravm/calibration.md` come
//! from this program.
//!
//! ```sh
//! cargo run --release -p ravm-core --example calibrate
//! cargo run --release -p ravm-core --example calibrate --target wasm32-wasip1
//! ```
//!
//! With `exits`, `library`, `from_list` or `durable` as its argument it
//! measures that part only.

#[path = "../benches/workloads/mod.rs"]
mod workloads;

use std::time::{Duration, Instant};

use ravm_core::arena::Arena;
use ravm_core::atoms::AtomTable;
use ravm_core::budget::{Budget, Step};
use ravm_core::rtf::{Decode, Encode};
use ravm_core::shard::{
    Config, Priority, Progress, Record, SIGNAL_REDUCTIONS, Shard, TOLD_REDUCTIONS,
};
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::Term;
use workloads::actors::{ACTOR_WORKLOADS, ActorWorkload, LIBRARY_WORKLOADS, World};
use workloads::durable::{self, InMemory};
use workloads::{FROM_LIST, Machine, WORKLOADS};

/// The actor slice of specification §9.1.
const SLICE: u64 = 2_000;
/// Each workload is run for at least this long; the fastest run is
/// reported.
const MEASURE: Duration = Duration::from_millis(1000);
/// Passes over all workloads.
const PASSES: usize = 3;
/// The processor is kept busy this long before anything is measured, so
/// that it has reached its working frequency.
const WARM_UP: Duration = Duration::from_secs(3);

fn main() {
    // `calibrate exits` measures only what an exit costs.
    if std::env::args().nth(1).as_deref() == Some("exits") {
        exits();
        return;
    }
    // `calibrate library` measures only the standard library's examples.
    if std::env::args().nth(1).as_deref() == Some("library") {
        shard_workloads(&LIBRARY_WORKLOADS);
        return;
    }
    // `calibrate from_list` measures only a map made of a list.
    if std::env::args().nth(1).as_deref() == Some("from_list") {
        from_list();
        return;
    }
    // `calibrate durable` measures only what persistence costs, over
    // the store in memory.
    if std::env::args().nth(1).as_deref() == Some("durable") {
        let machine = Machine::new();
        let begun = Instant::now();
        while begun.elapsed() < WARM_UP {
            machine.run(&WORKLOADS[0], SLICE);
        }
        persistence();
        return;
    }
    let machine = Machine::new();
    let begun = Instant::now();
    while begun.elapsed() < WARM_UP {
        machine.run(&WORKLOADS[0], SLICE);
    }
    println!("| Workload | Kind of work | Reductions | Collections | Time | ns per reduction |");
    println!("|---|---|---:|---:|---:|---:|");
    // A laptop's processor does not hold one frequency. Every workload is
    // measured in several passes, and its fastest run in any pass counts.
    let mut best = vec![f64::INFINITY; WORKLOADS.len()];
    let mut costs = Vec::new();
    for pass in 0..PASSES {
        for (index, workload) in WORKLOADS.iter().enumerate() {
            let mut cost = machine.run(workload, SLICE);
            let begun = Instant::now();
            while begun.elapsed() < MEASURE {
                let start = Instant::now();
                cost = machine.run(workload, SLICE);
                best[index] = best[index].min(start.elapsed().as_secs_f64());
            }
            if pass == 0 {
                costs.push(cost);
            }
        }
    }
    let mut per_reduction = Vec::new();
    for ((workload, cost), best) in WORKLOADS.iter().zip(&costs).zip(&best) {
        let each = best * 1e9 / cost.reductions as f64;
        per_reduction.push(each);
        println!(
            "| `{}` | {} | {} | {} | {:.2} ms | {:.1} |",
            workload.name,
            workload.kind,
            cost.reductions,
            cost.collections,
            best * 1e3,
            each
        );
    }
    let (least, most) = per_reduction
        .iter()
        .fold((f64::INFINITY, 0.0f64), |(least, most), each| {
            (least.min(*each), most.max(*each))
        });
    println!();
    println!(
        "Cheapest and dearest reduction: {least:.1} ns and {most:.1} ns, a factor of {:.1}.",
        most / least
    );
    println!(
        "An actor slice of {SLICE} reductions: {:.1} to {:.1} microseconds.",
        least * SLICE as f64 / 1e3,
        most * SLICE as f64 / 1e3
    );
    println!();
    rtf();
    println!();
    actors();
    println!();
    fairness();
    println!();
    exits();
    println!();
    from_list();
    println!();
    shard_workloads(&LIBRARY_WORKLOADS);
    println!();
    persistence();
}

/// What persistence costs over the store in memory, and the bytes an
/// actor is stored in (contract 06). Over the SQLite file it is
/// `ravm-host`'s example `persist` that measures.
fn persistence() {
    durable::report(&InMemory::default(), MEASURE);
    println!();
    durable::stored();
}

/// What a reduction of `MAP_FROM_LIST` stands for: the fastest of the
/// runs of a second.
fn from_list() {
    let machine = Machine::new();
    let mut cost = machine.run(&FROM_LIST, SLICE);
    let mut best = f64::INFINITY;
    let begun = Instant::now();
    while begun.elapsed() < MEASURE {
        let start = Instant::now();
        cost = machine.run(&FROM_LIST, SLICE);
        best = best.min(start.elapsed().as_secs_f64());
    }
    println!(
        "A map of 1,000 entries made of a list 201 times: {} reductions, {:.2} ms, {:.1} ns per reduction.",
        cost.reductions,
        best * 1e3,
        best * 1e9 / cost.reductions as f64
    );
}

/// The atom of a name the programs use.
fn atom(shard: &Shard, name: &str) -> u32 {
    shard.atoms().lookup(name).expect("the name")
}

/// What one exit costs when many are told of it. The shard does it in
/// pieces that it charges to its slices (specification §9.3): what a
/// reduction of that work costs. The shard slice is exactly the work, so
/// that the one call measured ends with it and runs no actor.
fn exits() {
    const TOLD: i64 = 10_000;
    let world = World::new();
    println!(
        "| One exit | Actors told | Reductions | Time | ns per reduction | Calls | Longest call |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|");
    // Each of the others told, and its signal. The kill itself is done
    // when it is sent.
    let reductions = (TOLD as u64) * (TOLD_REDUCTIONS + SIGNAL_REDUCTIONS);
    let config = Config {
        shard_slice: reductions,
        ..Config::default()
    };
    let cases = [
        ("of an actor that many others monitor", "watch"),
        (
            "of an actor linked with that many, which end with it",
            "brood",
        ),
    ];
    for (what, function) in cases {
        let mut best = (f64::INFINITY, 0usize, 0.0f64);
        for _ in 0..20 {
            let mut shard = world.shard(config);
            let module = atom(&shard, "bench");
            let target = if function == "watch" {
                let once = atom(&shard, "once");
                let target = shard
                    .spawn(module, once, &[], Priority::Normal)
                    .expect("spawns");
                let arguments = [Term::Pid(target), Term::Integer(1)];
                let watch = atom(&shard, "watch");
                for _ in 0..TOLD {
                    shard
                        .spawn(module, watch, &arguments, Priority::Normal)
                        .expect("spawns");
                }
                target
            } else {
                let brood = atom(&shard, "brood");
                shard
                    .spawn(module, brood, &[Term::Integer(TOLD)], Priority::Normal)
                    .expect("spawns")
            };
            while shard.run() == Progress::More {}
            shard.take_records();
            assert!(shard.kill(target));
            // Until the shard is settled no actor runs: this is the exit
            // and what follows from it, and nothing else.
            let (mut time, mut calls, mut longest) = (0.0f64, 0usize, 0.0f64);
            while !shard.is_settled() {
                let begun = Instant::now();
                shard.run();
                let call = begun.elapsed().as_secs_f64();
                time += call;
                calls += 1;
                longest = longest.max(call);
            }
            assert_eq!(calls, 1, "the slice is not exactly the work");
            if time < best.0 {
                best = (time, calls, longest);
            }
        }
        println!(
            "| {what} | {TOLD} | {reductions} | {:.2} ms | {:.1} | {} | {:.2} ms |",
            best.0 * 1e3,
            best.0 * 1e9 / reductions as f64,
            best.1,
            best.2 * 1e3
        );
    }
}

/// What a reduction costs when actors send, spawn and end turns: the
/// time a shard runs, with everything a commit does that is not charged,
/// over the reductions charged to its turns.
fn actors() {
    shard_workloads(&ACTOR_WORKLOADS);
}

/// The same for any workloads that run in a shard: those of the standard
/// library are its examples.
fn shard_workloads(workloads: &[ActorWorkload]) {
    let world = World::new();
    println!(
        "| Workload | Kind of work | Reductions | Actor slices | Actors | Time | ns per reduction |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|");
    for workload in workloads {
        let mut best = world.run(workload);
        let begun = Instant::now();
        while begun.elapsed() < MEASURE {
            let cost = world.run(workload);
            if cost.time < best.time {
                best = cost;
            }
        }
        println!(
            "| `{}` | {} | {} | {} | {} | {:.2} ms | {:.1} |",
            workload.name,
            workload.kind,
            best.reductions,
            best.slices,
            best.actors,
            best.time.as_secs_f64() * 1e3,
            best.time.as_secs_f64() * 1e9 / best.reductions as f64
        );
    }
}

/// How long an actor that has a message waits for its slice while others
/// never end their turns (specification §9.2).
fn fairness() {
    let world = World::new();
    let config = Config {
        // One actor slice in a shard slice, so that each can be timed.
        shard_slice: SLICE,
        ..Config::default()
    };
    println!("| Actors that never yield | Reductions they ran first | Time until the other ran |");
    println!("|---:|---:|---:|");
    for spinners in [1usize, 10, 100, 1_000] {
        let mut best = (0, f64::INFINITY);
        for _ in 0..20 {
            let mut shard = world.shard(config);
            let module = atom(&shard, "bench");
            let (once, spin) = (atom(&shard, "once"), atom(&shard, "spin"));
            let waiting = shard
                .spawn(module, once, &[], Priority::Normal)
                .expect("spawns");
            assert_eq!(shard.run(), Progress::Idle);
            for _ in 0..spinners {
                shard
                    .spawn(module, spin, &[], Priority::Normal)
                    .expect("spawns");
            }
            // Every spinner is in the middle of its turn.
            for _ in 0..spinners {
                shard.run();
            }
            shard.take_records();
            shard.trace_slices(true);
            shard
                .send(waiting, &Term::Integer(1))
                .expect("the message is sent");
            let begun = Instant::now();
            let mut others = 0;
            let ran = 'wait: loop {
                shard.run();
                for record in shard.take_records() {
                    match record {
                        Record::Slice { pid, .. } if pid == waiting => break 'wait begun.elapsed(),
                        Record::Slice {
                            reductions, beyond, ..
                        } => others += reductions + beyond,
                        _ => {}
                    }
                }
            };
            if ran.as_secs_f64() < best.1 {
                best = (others, ran.as_secs_f64());
            }
        }
        println!("| {spinners} | {} | {:.1} µs |", best.0, best.1 * 1e6);
    }
}

/// Terms for the RTF codec, each made mostly of one kind of thing.
fn documents() -> Vec<(&'static str, Term)> {
    let atom = |name: &str| Term::atom(name).expect("atom");
    let integers = |count: i64| Term::list((0..count).map(|n| Term::Integer(n * 977)).collect());
    let record =
        |n: i64| Term::tuple(vec![atom("user"), Term::Integer(n), atom("active")]).expect("tuple");
    let pairs = (0..2_000)
        .map(|n| (Term::Integer(n), record(n)))
        .collect::<Vec<_>>();
    let words = (0..4_000)
        .map(|n| Term::binary(format!("word{n}").into_bytes()).expect("binary"))
        .collect::<Vec<_>>();
    let atoms = (0..4_000)
        .map(|n| atom(["ok", "error", "timeout", "a_longer_atom_name"][n % 4]))
        .collect::<Vec<_>>();
    let fresh = (0..4_000)
        .map(|n| atom(&format!("atom_number_{n}")))
        .collect::<Vec<_>>();
    vec![
        ("integers", integers(20_000)),
        ("binary", Term::binary(vec![7; 1 << 20]).expect("binary")),
        ("small binaries", Term::list(words)),
        ("atoms", Term::list(atoms)),
        ("new atoms", Term::list(fresh)),
        ("records", Term::list((0..5_000).map(record).collect())),
        ("map", Term::map(pairs).expect("map")),
    ]
}

/// What a reduction costs in the RTF codec on its own: each term is
/// encoded from an arena and decoded into one, in slices.
fn rtf() {
    const LIMIT: usize = 1 << 24;
    const ROOM: usize = 1 << 22;
    println!("| Term | Bytes | Direction | Reductions | Time | ns per reduction |");
    println!("|---|---:|---|---:|---:|---:|");
    for (name, term) in documents() {
        let document = encode_document(&term, Context::Storage, LIMIT).expect("fits");
        let mut atoms = AtomTable::default();
        let mut arena = Arena::new(1, ROOM);
        let word = arena.import(&term, &mut atoms).expect("room");
        // Each run times itself: what it sets up first is not the codec's.
        let encode = || {
            let mut state = Encode::document(word, Context::Storage, LIMIT);
            let mut reductions = 0;
            let start = Instant::now();
            loop {
                let mut budget = Budget::new(SLICE);
                let step = state.run(&arena, &atoms, &mut budget).expect("encodes");
                reductions += SLICE - budget.left() + budget.overdrawn();
                if let Step::Done(bytes) = step {
                    let elapsed = start.elapsed().as_secs_f64();
                    assert_eq!(bytes.len(), document.len());
                    return (reductions, elapsed);
                }
            }
        };
        let decode = || {
            // A table of its own, so that atoms that are new stay new.
            let mut atoms = AtomTable::default();
            let mut arena = Arena::new(1, ROOM);
            let mut state = Decode::document(Context::Storage, LIMIT);
            let mut reductions = 0;
            let start = Instant::now();
            loop {
                let mut budget = Budget::new(SLICE);
                let step = state
                    .run(&document, &mut arena, &mut atoms, &mut budget)
                    .expect("decodes");
                reductions += SLICE - budget.left() + budget.overdrawn();
                if matches!(step, Step::Done(_)) {
                    return (reductions, start.elapsed().as_secs_f64());
                }
            }
        };
        let measure = |direction: &str, run: &dyn Fn() -> (u64, f64)| {
            let (reductions, mut best) = run();
            let begun = Instant::now();
            while begun.elapsed() < MEASURE {
                best = best.min(run().1);
            }
            println!(
                "| {name} | {} | {direction} | {reductions} | {:.2} ms | {:.1} |",
                document.len(),
                best * 1e3,
                best * 1e9 / reductions as f64
            );
        };
        measure("encode", &encode);
        measure("decode", &decode);
    }
}
