//! Criterion benchmarks of the interpreter: one per kind of work
//! (`workloads`). They guard against regressions; what a reduction costs
//! is measured by `examples/calibrate.rs`.

mod workloads;

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use workloads::{Machine, WORKLOADS};

/// The actor slice of specification §9.1.
const SLICE: u64 = 2_000;

fn vm(criterion: &mut Criterion) {
    let machine = Machine::new();
    let mut group = criterion.benchmark_group("vm");
    group.sample_size(20);
    for workload in WORKLOADS {
        // Reductions are the same on every run, so the throughput shown is
        // reductions per second.
        let cost = machine.run(workload, SLICE);
        group.throughput(Throughput::Elements(cost.reductions));
        group.bench_function(workload.name, |bencher| {
            bencher.iter(|| black_box(machine.run(black_box(workload), SLICE)));
        });
    }
    group.finish();
}

criterion_group!(benches, vm);
criterion_main!(benches);
