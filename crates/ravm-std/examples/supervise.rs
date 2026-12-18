//! Runs the fault-injection suite over supervision trees for a range of
//! seeds and prints the digest of each commit sequence (specification
//! §15). The output must be the same on every platform: CI runs this
//! natively and in Wasm and compares.
//!
//! ```sh
//! cargo run --release -p ravm-std --example supervise -- 0 500
//! cargo run --release -p ravm-std --example supervise --target wasm32-wasip1 -- 0 500
//! ```
//!
//! The arguments are the first seed and how many seeds; without them, 0
//! and 100. A seed whose tree breaks one of the suite's rules ends the run
//! with a panic that names it.

#[path = "../tests/common/tree.rs"]
mod tree;

use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

/// The seed that is being run, for the message of a panic.
static SEED: AtomicU64 = AtomicU64::new(0);

fn number(text: Option<String>, or: u64) -> Result<u64, String> {
    text.map_or(Ok(or), |text| {
        text.parse()
            .map_err(|_| format!("not a number from 0 up: {text}"))
    })
}

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let range =
        number(arguments.next(), 0).and_then(|first| Ok((first, number(arguments.next(), 100)?)));
    let (first, count) = match range {
        Ok(range) => range,
        Err(what) => {
            eprintln!("supervise: {what}");
            return ExitCode::from(2);
        }
    };
    // A hook, and not a caught panic: in Wasm a panic ends the program.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        eprintln!(
            "supervise: seed {} breaks a rule",
            SEED.load(Ordering::Relaxed)
        );
    }));
    for seed in (first..).take(usize::try_from(count).unwrap_or(usize::MAX)) {
        SEED.store(seed, Ordering::Relaxed);
        let outcome = tree::run(seed);
        // And with durable children, in a shard that is lost.
        let lives = tree::run_lives(seed);
        println!(
            "{seed} {:016x} {} {:016x} {} {}",
            tree::sim::digest(&outcome.sequence),
            outcome.sequence.len(),
            tree::sim::digest(&lives.sequence),
            lives.sequence.len(),
            lives.gone
        );
    }
    ExitCode::SUCCESS
}
