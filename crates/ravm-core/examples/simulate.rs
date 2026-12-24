//! Replays the event logs of a range of seeds and prints the digest of
//! each commit sequence (specification §9.7). The output must be the same
//! on every platform: CI runs this natively and in Wasm and compares.
//!
//! A line is the seed; the digest and the length of the commit sequence of
//! its log; and the same of its log with durable actors
//! (`sim::generate_durable`). Each log is replayed twice: by a shard over
//! a store, which is compared with the shard after every step, and by one
//! without. The two commit sequences must be the same (contract 06: a
//! store changes nothing an actor can see), or the run ends there.
//!
//! Then the losses of a shard (contract 06 §6.4, §7). First the digest
//! and the length of the commit sequence of the seed's log with the loss
//! of the process and a store that fails among its events
//! (`sim::generate_crashing`), and how many shards it lost. Then the log
//! with durable actors again, its shard lost after every event that
//! committed something, and each time another activated over what was
//! committed, which recovers and takes the rest of the events: the
//! digest of the commit sequences of these second lives, and how many
//! there were. Every life is under the checks of a replay, and one that
//! breaks them ends the run.
//!
//! Last, several shards and the network between them (contract 08;
//! `tests/common/net.rs`): the digest and the length of the commit
//! sequences of the seed's tied plan for two shards and for five, whose
//! actors say what reached them and how often, and of its wild plan for
//! three. A plan that breaks what is held of it ends the run.
//! These too are of one seed in so many when a third argument says so.
//!
//! ```sh
//! cargo run --release -p ravm-core --example simulate -- 0 1000
//! cargo run --release -p ravm-core --example simulate --target wasm32-wasip1 -- 0 1000
//! ```
//!
//! The arguments are the first seed and how many seeds; without them, 0
//! and 100. A third says of how many seeds one has its shard lost after
//! every commit, which takes most of the time: without it, every seed;
//! the others have `-` there.

#[path = "../tests/common/net.rs"]
mod net;
#[path = "../tests/common/sim.rs"]
mod sim;

use std::process::ExitCode;

/// The first seed, the last, and of how many seeds one has its shard
/// lost after every commit; or `None` for no seeds at all.
fn seeds() -> Result<Option<(u64, u64, u64)>, String> {
    let mut arguments = std::env::args().skip(1).map(|text| {
        text.parse::<u64>()
            .map_err(|_| format!("not a number from 0 up: {text}"))
    });
    let first = arguments.next().transpose()?.unwrap_or(0);
    let count = arguments.next().transpose()?.unwrap_or(100);
    let every = arguments.next().transpose()?.unwrap_or(1);
    if every == 0 {
        return Err(String::from("one seed of 0 is none"));
    }
    let Some(more) = count.checked_sub(1) else {
        return Ok(None);
    };
    let last = first
        .checked_add(more)
        .ok_or("there are no seeds beyond 18446744073709551615")?;
    Ok(Some((first, last, every)))
}

fn main() -> ExitCode {
    let (first, last, every) = match seeds() {
        Ok(Some(seeds)) => seeds,
        Ok(None) => return ExitCode::SUCCESS,
        Err(what) => {
            eprintln!("simulate: {what}");
            return ExitCode::from(2);
        }
    };
    for seed in first..=last {
        let mut line = format!("{seed}");
        for log in [sim::generate(seed), sim::generate_durable(seed)] {
            let sequence = sim::replay(&log);
            if sequence != sim::run_bare(&log).sequence {
                eprintln!(
                    "simulate: seed {seed} differs between a shard with a store and one without"
                );
                return ExitCode::FAILURE;
            }
            line += &format!(" {:016x} {}", sim::digest(&sequence), sequence.len());
        }
        // With the loss of the process and a store that fails among the
        // events, and a shard after each that is lost.
        let lives = sim::run_lives(&sim::generate_crashing(seed));
        line += &format!(
            " {:016x} {} {}",
            sim::digest(&lives.sequence),
            lives.sequence.len(),
            lives.lost()
        );
        // And the shard lost after each event that committed something.
        if seed % every == 0 {
            let (digest, losses) = sim::lose_at_every_commit(&sim::generate_durable(seed));
            line += &format!(" {digest:016x} {losses}");
        } else {
            line += " - -";
        }
        // And several shards, with a network that loses and repeats.
        for plan in [net::tied(seed, 2), net::tied(seed, 5), net::wild(seed, 3)] {
            if seed % every == 0 {
                let sequence = net::sequence(&net::run(&plan));
                line += &format!(" {:016x} {}", sim::digest(&sequence), sequence.len());
            } else {
                line += " - -";
            }
        }
        println!("{line}");
    }
    ExitCode::SUCCESS
}
