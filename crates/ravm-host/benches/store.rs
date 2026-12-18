//! Criterion benchmarks of persistence over the store in a SQLite file:
//! the workloads `ravm-core` measures over the store in memory
//! (`crates/ravm-core/benches/workloads/durable.rs`). They guard against
//! regressions; what the numbers are is in `docs/ravm/calibration.md`
//! §11, measured by the example `persist`.
//!
//! The file is opened with [`Durability::Off`]: what is measured is the
//! shard and the engine, not how long the machine's disk takes to sync.

#[path = "../../ravm-core/benches/workloads/durable.rs"]
mod durable;
#[path = "../examples/common/place.rs"]
mod place;

use std::hint::black_box;
use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};
use durable::{DURABLE_WORKLOADS, Programs};
use place::InFile;
use ravm_host::sqlite::Durability;

fn sqlite(criterion: &mut Criterion) {
    let programs = Programs::new();
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bench-store.db");
    let place = InFile::new(path, Durability::Off);
    let mut group = criterion.benchmark_group("sqlite");
    group.sample_size(10);
    for workload in &DURABLE_WORKLOADS {
        group.bench_function(workload.name, |bencher| {
            // Only the work itself is timed, not what sets it up.
            bencher.iter_custom(|runs| {
                (0..runs)
                    .map(|_| black_box((workload.run)(&programs, &place)).time)
                    .sum()
            });
        });
    }
    group.finish();
}

criterion_group!(benches, sqlite);
criterion_main!(benches);
