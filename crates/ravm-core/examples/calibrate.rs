//! Measures what a reduction costs in CPU time, for each kind of work
//! (specification §9.3). The numbers in `docs/ravm/calibration.md` come
//! from this program.
//!
//! ```sh
//! cargo run --release -p ravm-core --example calibrate
//! cargo run --release -p ravm-core --example calibrate --target wasm32-wasip1
//! ```

#[path = "../benches/workloads/mod.rs"]
mod workloads;

use std::time::{Duration, Instant};

use workloads::{Machine, WORKLOADS};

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
}
