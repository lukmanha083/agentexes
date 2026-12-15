# RAVM — Reduction Calibration (M2)

**Date:** 15 December 2026 · **Code:** `ravm-core` at the end of milestone M2 · **Status:** measured on one machine; to be repeated on the deployment platform in M6

A reduction is the unit in which the VM counts work (specification §9). This report records what one reduction costs in CPU time for each kind of work, the charges that were changed because of it, and the decision on the word layout of contract 01 §6.

## 1. Method

- **Program:** `crates/ravm-core/examples/calibrate.rs`. It runs eight workloads (`crates/ravm-core/benches/workloads/`), each leaning on one kind of work, in actor slices of 2,000 reductions, and divides the time of the fastest run by the reductions charged. Reductions are exact and the same on every run and on every platform; only the time varies.
- **Fastest run, several passes:** the processor is kept busy for three seconds first, every workload is run for at least a second in each of three passes, and its fastest run counts. The machine is a laptop whose processor changes frequency; without this the native numbers came out in two groups a factor of two apart.
- **Machine:** AMD Ryzen 7 PRO 5850U, Linux 7.2, Rust 1.99.1, `--release`.
- **Wasm:** target `wasm32-wasip1`, run by Wasmtime 48.0.11. Production runs in V8 inside a Durable Object, which is a different engine: these numbers show the order of magnitude and the ratios between kinds of work, not the production cost.

To repeat:

```sh
cargo run --release -p ravm-core --example calibrate
cargo run --release -p ravm-core --example calibrate --target wasm32-wasip1
```

## 2. Results

Native:

| Workload | Kind of work | Reductions | Collections | Time | ns per reduction |
|---|---|---:|---:|---:|---:|
| `dispatch` | simple instructions | 3600007 | 0 | 30.93 ms | 8.6 |
| `calls` | calls and returns | 1650454 | 0 | 15.59 ms | 9.4 |
| `tuples` | allocation, dropped at once | 2801471 | 244 | 26.19 ms | 9.3 |
| `list` | allocation, kept | 1465319 | 6 | 14.37 ms | 9.8 |
| `walk` | comparison and length of long lists | 2670903 | 5 | 23.80 ms | 8.9 |
| `maps` | map put and get | 369193 | 329 | 5.96 ms | 16.2 |
| `binaries` | binary concat and slice | 450312 | 103 | 5.61 ms | 12.5 |
| `collect` | collection of a live heap | 126656638 | 2338 | 1208.42 ms | 9.5 |

Wasm:

| Workload | Kind of work | Reductions | Collections | Time | ns per reduction |
|---|---|---:|---:|---:|---:|
| `dispatch` | simple instructions | 3600007 | 0 | 62.37 ms | 17.3 |
| `calls` | calls and returns | 1650454 | 0 | 31.23 ms | 18.9 |
| `tuples` | allocation, dropped at once | 2801471 | 244 | 47.14 ms | 16.8 |
| `list` | allocation, kept | 1465319 | 6 | 27.42 ms | 18.7 |
| `walk` | comparison and length of long lists | 2670903 | 5 | 41.70 ms | 15.6 |
| `maps` | map put and get | 369193 | 329 | 12.06 ms | 32.7 |
| `binaries` | binary concat and slice | 450312 | 103 | 10.81 ms | 24.0 |
| `collect` | collection of a live heap | 126656638 | 2338 | 2876.06 ms | 22.7 |

| | Native | Wasm |
|---|---:|---:|
| Cheapest kind of work, per reduction | 8.6 ns | 15.6 ns |
| Dearest kind of work, per reduction | 16.2 ns | 32.7 ns |
| Dearest ÷ cheapest | 1.9 | 2.1 |
| Reductions per second | 62 to 116 million | 31 to 64 million |
| An actor slice of 2,000 reductions | 17 to 32 µs | 31 to 65 µs |

Wasm is 1.7 to 2.4 times slower than native, depending on the workload; collection is where the gap is widest.

## 3. What was changed

The first measurement, with the charges as first written, showed two kinds of work far out of line in Wasm: a reduction spent on binaries cost about 11 times a reduction of simple instructions, and one spent on maps about 5 times. Two things were wrong, and both were corrected in the same change as this report:

| Finding | Change |
|---|---|
| Writing the words of a new map or binary was charged one reduction per 16 words; a word costs about a quarter of a simple instruction | One reduction per **4 words** written, checked against the budget every 64 words at most |
| `BINARY_CONCAT` and `BINARY_SLICE` looked the source binary up again for every word | Looked up once per block |
| `MAP_PUT` and `MAP_REMOVE` checked every copied word of the old map as if it were new | Only the new key and value are checked |
| Every instruction paid for the size of the largest instruction's state: the interpreter's main function had a frame wide enough for all of them, and comparison built a work stack even for two small integers | The class W instructions are a function of their own; two small integers are compared directly, for the same charge |

The last row made simple instructions about 1.6 times faster in Wasm (27 ns to 17 ns per reduction). After the changes every kind of work is within a factor of about two of every other, natively and in Wasm, which is what a budget counted in reductions needs: a slice of 2,000 reductions was between 31 and 65 µs in Wasm on every workload measured. That is not a bound for every actor: a slice made only of work that has no workload here (below) could fall outside it.

Charges that were measured and left as they were: one reduction per simple instruction, per call and per return; one per pair of terms compared; one per 16 list cells walked; and the collector's (one per 16 roots or scanned words, per 64 words of one object copied, per 256 words put back). A reduction spent collecting costs about the same as any other natively and about 1.3 times a simple instruction in Wasm.

Not measured, because nothing implements them yet: sending and RTF inside an actor (M3). `SPAWN` exists since M3 and is charged from parts that exist here: a list walk for counting its arguments and the words of a frame for the child's first, which were measured, and for each argument the copy of a term at the charge of `CONST`, which was not measured on its own (below). `SPAWN` has no workload of its own yet: it gets one with the other actor instructions at the end of M3. The copy of a constant (`CONST`) and the allocation charge of a large tuple (1 + words ÷ 16) are exercised by tests but have no workload of their own here.

## 4. The cost table

The table of specification §9.3 now holds these values. They are what the code charges.

## 5. Scheduler numbers that follow

- **Actor slice.** 2,000 reductions (specification §9.1) is 31 to 65 µs in Wasm on this machine: short enough that a shard with many runnable actors serves each of them often, long enough that the cost of switching does not matter. It stays.
- **Shard slice.** The specification asks for a count worth about 5 ms of CPU. At the dearest measured Wasm cost (32.7 ns) that is about 150,000 reductions, and at the cheapest (15.6 ns) about 320,000. **150,000** is taken as the starting constant: with it a shard slice is 2.3 to 4.9 ms here. It is a starting value until it is measured in a Durable Object (M6).

## 6. The word layout

Contract 01 §6 described the layout as provisional until these measurements: 64-bit words with a three-bit tag, small integers of 61 bits in the word, everything else in the arena behind a header.

**Decision: the layout stands.**

- **Speed.** A simple instruction costs 8.6 ns natively and 17.3 ns in Wasm. Removing the frame and comparison overheads of §3 was worth 1.6 times; nothing measured points at decoding words as the next cost.
- **Size.** A small integer, an atom, Nil and a local Pid take no arena words. A boxed integer or a float takes 2 words, a list cell 2, a tuple of n elements 1 + n, a map of n entries 1 + 2n, a binary of n bytes 1 + ⌈n ÷ 8⌉.
- **The start bits** (contract 01 §6.3.1), one bit per word marking where objects begin, were measured by turning the check off: in Wasm the largest difference was 6% (the comparison workload, 15.6 against 14.6 ns per reduction), and the others were within 2% in either direction. They cost 1/64 of the arena's size. **They stay**: they are what makes a stray pointer an error instead of a misread object.

What was **not** done: the alternatives of contract 01 §6.4 (NaN-boxing, a 16-byte enum per term, 32-bit words) were not built, so there is no measured comparison with them. The decision rests on the layout being fast and compact enough for what follows, not on its having beaten the others. Because the layout is not observable from bytecode, messages or storage, it can still be changed later without a format change.

## 7. Regressions

`crates/ravm-core/benches/vm.rs` runs the same workloads under Criterion, and `.github/workflows/bench.yml` runs it every night and on request (`docs/engineering_setup.md` §6.3). The reductions of each workload are fixed, so a change in them is a change in charging and shows up as a different throughput base.
