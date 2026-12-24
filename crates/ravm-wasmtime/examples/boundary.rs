//! Replays the event logs of a range of seeds through the boundary of
//! contract 07 and prints the digest of each commit sequence
//! (specification §12.4): by the runtime without Wasm, or by the module
//! in Wasmtime. The output must be the same for both: CI runs this
//! twice and compares.
//!
//! A line is the seed; the digest and the length of the commit sequence
//! of its log with durable actors, as a host can give it
//! (`tests/common/mod.rs`); and the same of that log with the loss of
//! the process and a store that fails among its events, with how many
//! instances it took; and then, for one seed in so many, the same of
//! three plans of several shards with a network between them that
//! loses, repeats and delays (`tests/common/across.rs`): a tied plan of
//! two shards and of five, and a wild one of three. For the other seeds
//! there are dashes.
//!
//! ```sh
//! cargo run --release -p ravm-wasmtime --example boundary -- native 0 2000
//! cargo build --profile wasm-release --target wasm32-unknown-unknown -p ravm-cf
//! cargo run --release -p ravm-wasmtime --example boundary -- \
//!     target/wasm32-unknown-unknown/wasm-release/ravm_cf.wasm 0 2000
//! ```
//!
//! The arguments are `native` or the file of the module, the first seed,
//! how many seeds, and of how many seeds one has the plans of several
//! shards; without the last three, 0, 100 and 1.

#[path = "../tests/common/mod.rs"]
mod common;

use std::process::ExitCode;

use common::{Replay, Side, across, net, sim};
use ravm_core::store::MemoryStore;
use ravm_wasmtime::wasm::Module;

/// What to run, the first seed, how many, and of how many one has the
/// plans.
fn arguments() -> Result<(Option<Module>, u64, u64, u64), String> {
    let mut arguments = std::env::args().skip(1);
    let module = match arguments.next().as_deref() {
        None => return Err(String::from("say `native`, or the file of the module")),
        Some("native") => None,
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
            Some(Module::new(&bytes).map_err(|error| format!("{path}: {error}"))?)
        }
    };
    let mut numbers = arguments.map(|text| {
        text.parse::<u64>()
            .map_err(|_| format!("not a number from 0 up: {text}"))
    });
    let first = numbers.next().transpose()?.unwrap_or(0);
    let count = numbers.next().transpose()?.unwrap_or(100);
    // The last seed, not the one after it: a range may end at the
    // greatest there is.
    if count > 0 && first.checked_add(count - 1).is_none() {
        return Err(String::from(
            "there are no seeds beyond 18446744073709551615",
        ));
    }
    let every = numbers.next().transpose()?.unwrap_or(1);
    if every == 0 {
        return Err(String::from("one seed in 0 is none"));
    }
    Ok((module, first, count, every))
}

fn main() -> ExitCode {
    let (module, first, count, every) = match arguments() {
        Ok(arguments) => arguments,
        Err(what) => {
            eprintln!("boundary: {what}");
            return ExitCode::from(2);
        }
    };
    let side = module.as_ref().map_or(Side::Native, Side::Wasm);
    for seed in (0..count).map(|offset| first + offset) {
        let mut line = format!("{seed}");
        let mut lives = 0;
        for log in [sim::generate_durable(seed), sim::generate_crashing(seed)] {
            let store = MemoryStore::new();
            let mut replay = Replay::new(side, log.config, &[], false, sim::memory(&store));
            for event in &log.events {
                replay.apply(event);
            }
            let replay = replay.finish();
            lives = replay.lives;
            line += &format!(
                " {:016x} {}",
                sim::digest(&replay.sequence),
                replay.sequence.len()
            );
        }
        line += &format!(" {lives}");
        let plans = [net::tied, net::tied, net::wild];
        for (plan, shards) in plans.into_iter().zip([2, 5, 3]) {
            if seed % every == 0 {
                let plan = plan(seed, shards);
                let stores: Vec<MemoryStore> =
                    (0..plan.shards).map(|_| MemoryStore::new()).collect();
                let sequence = across::run(side, &plan, &stores).sequence();
                line += &format!(" {:016x} {}", sim::digest(&sequence), sequence.len());
            } else {
                line += " - -";
            }
        }
        println!("{line}");
    }
    ExitCode::SUCCESS
}
