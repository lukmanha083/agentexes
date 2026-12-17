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
//! ```sh
//! cargo run --release -p ravm-core --example simulate -- 0 1000
//! cargo run --release -p ravm-core --example simulate --target wasm32-wasip1 -- 0 1000
//! ```
//!
//! The arguments are the first seed and how many seeds; without them, 0
//! and 100.

#[path = "../tests/common/sim.rs"]
mod sim;

use std::process::ExitCode;

/// The first seed and the last, or `None` for no seeds at all.
fn seeds() -> Result<Option<(u64, u64)>, String> {
    let mut arguments = std::env::args().skip(1).map(|text| {
        text.parse::<u64>()
            .map_err(|_| format!("not a number from 0 up: {text}"))
    });
    let first = arguments.next().transpose()?.unwrap_or(0);
    let count = arguments.next().transpose()?.unwrap_or(100);
    let Some(more) = count.checked_sub(1) else {
        return Ok(None);
    };
    let last = first
        .checked_add(more)
        .ok_or("there are no seeds beyond 18446744073709551615")?;
    Ok(Some((first, last)))
}

fn main() -> ExitCode {
    let (first, last) = match seeds() {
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
        println!("{line}");
    }
    ExitCode::SUCCESS
}
