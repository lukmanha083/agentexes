//! Criterion benchmarks of the interpreter and of a shard: one per kind
//! of work (`workloads`). They guard against regressions; what a
//! reduction costs is measured by `examples/calibrate.rs`.

mod workloads;

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use workloads::actors::{ACTOR_WORKLOADS, ActorWorkload, LIBRARY_WORKLOADS, World};
use workloads::durable::{DURABLE_WORKLOADS, InMemory, Programs};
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

/// Sending, spawning, turns and a shard with many runnable actors.
fn actors(criterion: &mut Criterion) {
    shard(criterion, "actors", &ACTOR_WORKLOADS);
}

/// The standard library: calls of a server, restarts by a supervisor,
/// and tasks.
fn library(criterion: &mut Criterion) {
    shard(criterion, "library", &LIBRARY_WORKLOADS);
}

fn shard(criterion: &mut Criterion, name: &str, workloads: &[ActorWorkload]) {
    let world = World::new();
    let mut group = criterion.benchmark_group(name);
    group.sample_size(20);
    for workload in workloads {
        let cost = world.run(workload);
        group.throughput(Throughput::Elements(cost.reductions));
        group.bench_function(workload.name, |bencher| {
            bencher.iter(|| black_box(world.run(black_box(workload))));
        });
    }
    group.finish();
}

/// Persistence over the store in memory: a durable turn that is
/// committed, recovery, and actors dropped from memory and loaded. Only
/// the work itself is timed, not what sets it up. `ravm-host` has the
/// same over the SQLite file.
fn durable(criterion: &mut Criterion) {
    let programs = Programs::new();
    let place = InMemory::default();
    let mut group = criterion.benchmark_group("durable");
    group.sample_size(20);
    for workload in &DURABLE_WORKLOADS {
        group.bench_function(workload.name, |bencher| {
            bencher.iter_custom(|runs| {
                (0..runs)
                    .map(|_| black_box((workload.run)(&programs, &place)).time)
                    .sum()
            });
        });
    }
    group.finish();
}

criterion_group!(benches, vm, actors, library, durable);
criterion_main!(benches);
