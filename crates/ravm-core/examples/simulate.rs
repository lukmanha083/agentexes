//! Replays the event logs of a range of seeds and prints the digest of
//! each commit sequence (specification §9.7). The output must be the same
//! on every platform: CI runs this natively and in Wasm and compares.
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

fn main() {
    let mut arguments = std::env::args().skip(1).map(|text| {
        text.parse::<u64>()
            .unwrap_or_else(|_| panic!("not a number: {text}"))
    });
    let first = arguments.next().unwrap_or(0);
    let count = arguments.next().unwrap_or(100);
    for seed in first..first.saturating_add(count) {
        let sequence = sim::replay(&sim::generate(seed));
        println!("{seed} {:016x} {}", sim::digest(&sequence), sequence.len());
    }
}
