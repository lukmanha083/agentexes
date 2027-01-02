# RAVM — Reduction Calibration (M2 to M5)

**Date:** 15 December 2026 · **Code:** `ravm-core` at the end of milestone M2; §8 and the charges it sets, at the end of M3 (16 December 2026); §11 and the charge it sets, at the end of M5 (18 December 2026) · §12, in a Durable Object, at the end of M6 (21 December 2026) · **Status:** measured on one machine, and in a Durable Object (§12)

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

The RTF codec of the arena (`ravm_core::rtf`, M3) is measured by the same program, apart from the workloads because no instruction reaches it yet: a term is encoded from an arena and decoded into one with an atom table that holds only the pre-registered atoms, in slices of 2,000 reductions. Two charges were set from it. Charged one reduction for each term, a reduction cost 23 to 42 ns in Wasm, above everything else, so a term is charged **two**. An atom the table does not hold costs about 1.1 µs in Wasm (it is noted by name when read, and added to the table when the document is accepted), so it is charged **24 when first read and 24 when added**. With these:

| Term | Bytes | Direction | Reductions | Native, ns per reduction | Wasm, ns per reduction |
|---|---:|---|---:|---:|---:|
| A list of 20,000 integers | 98,921 | encode | 41,253 | 10.9 | 20.4 |
| | | decode | 60,002 | 11.9 | 17.8 |
| A binary of 1 MiB | 1,048,581 | encode | 32,787 | 11.7 | 26.3 |
| | | decode | 34,824 | 12.5 | 25.8 |
| A list of 4,000 short binaries | 38,894 | encode | 12,253 | 12.8 | 23.7 |
| | | decode | 16,002 | 16.5 | 26.6 |
| A list of 4,000 atoms, four different ones | 40,004 | encode | 8,253 | 13.8 | 23.5 |
| | | decode | 12,113 | 20.4 | 26.4 |
| A list of 4,000 atoms, all different and new | 70,894 | encode | 8,253 | 13.3 | 23.4 |
| | | decode | 204,253 | 12.3 | 23.9 |
| A list of 5,000 tuples of three | 94,940 | encode | 40,315 | 13.3 | 23.8 |
| | | decode | 50,724 | 20.3 | 29.4 |
| A map of 2,000 such tuples | 43,876 | encode | 20,002 | 13.1 | 22.5 |
| | | decode | 24,661 | 19.2 | 29.1 |

In Wasm every row is inside the range of the workloads of §2 (15.6 to 32.7 ns). Natively four decoding rows are above the dearest workload of §2 (16.2 ns), the highest at 20.4 ns. This table is from a later run than §2, on the same machine.

The actor instructions (sending, receiving, spawning, exits) exist since M3 and are measured in §8. The copy of a constant (`CONST`) and the allocation charge of a large tuple (1 + words ÷ 16) are exercised by tests but have no workload of their own here.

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

`crates/ravm-core/benches/vm.rs` runs the same workloads under Criterion (since M3 those of §8 as well, as the group `actors`; since M5 those of §11 over the store in memory, as the group `durable`, and `crates/ravm-host/benches/store.rs` the same over the SQLite file), and `.github/workflows/bench.yml` runs it every night and on request (`docs/engineering_setup.md` §6.3). The reductions of each workload are fixed, so a change in them is a change in charging and shows up as a different throughput base.

## 8. Actors (M3)

Measured at the end of M3 by the same program, on the same machine. Four workloads run in a shard with the default configuration (`crates/ravm-core/benches/workloads/actors.rs`); the first two are the examples of `crates/ravm-core/examples/actors/`. The time is of the whole run of the shard: the slices, and everything a commit does that no actor is charged for (placing messages, making and removing actors, links, queues). It is divided by the reductions charged to turns, so a row shows what a reduction stands for when all of that is counted.

### 8.1 What was changed

With the charges as they were, a reduction of these workloads cost far more than any other:

| Workload | Native, before | Wasm, before | What was not charged |
|---|---:|---:|---|
| `send` | 24.1 ns | 43.6 ns | Keeping a message until the turn commits, placing it, and handing it to the receiver |
| `spawn` | 36.3 ns | 55.4 ns | The child's memory and its place in the shard, and taking both away at its end |
| `commit` | 11.9 ns | 19.5 ns | (nothing: a turn that only ends is paid for by the 2 of its `RECEIVE`) |
| `busy` | 33.4 ns | 60.0 ns | As `send`: each actor of the ring takes a message and sends it on |

Three charges were added, each a constant besides what was already charged:

| Charge | Value | Paid by |
|---|---:|---|
| A message or an exit signal sent (`SEND`, `EXIT_SIGNAL`) | **10** | The sender, when the instruction has encoded it |
| A message taken from the mailbox (`RECEIVE`, `RECEIVE_REF`) | **10** | The receiver, in the turn that begins with it |
| An actor spawned (`SPAWN`, `SPAWN_LINK`, `SPAWN_MONITOR`) | **64** | The spawner, when the child is ready. It covers the child's end as well, which is charged to nobody |

One charge was made dearer. Taking a message from the middle of the mailbox moves the messages on the shorter side of it, each a record of some 60 bytes; that was charged 1 per 64 messages moved, and is now **1 per 16**, the charge of the search that found the message, which walks the same records.

And one instruction was corrected: `SPAWN_MONITOR` looked for the room its result needs (6 words) only after copying the arguments to the child. Finding none, it collected and ran again from its beginning, so the copy was paid for twice. It now looks before it copies anything, once its operands are checked.

### 8.2 Results

Native:

| Workload | Kind of work | Reductions | Actor slices | Actors | Time | ns per reduction |
|---|---|---:|---:|---:|---:|---:|
| `send` | a call and its answer, 20,000 times | 2180847 | 40032 | 2 | 37.14 ms | 17.0 |
| `spawn` | 5,000 linked actors, each sending one result | 750057 | 10225 | 5001 | 13.13 ms | 17.5 |
| `commit` | 100,000 turns that do nothing | 1300007 | 100009 | 1 | 16.87 ms | 13.0 |
| `busy` | a ring of 1,000 actors, 50 messages going round | 8131278 | 280947 | 1001 | 111.46 ms | 13.7 |

Wasm:

| Workload | Kind of work | Reductions | Actor slices | Actors | Time | ns per reduction |
|---|---|---:|---:|---:|---:|---:|
| `send` | a call and its answer, 20,000 times | 2180847 | 40032 | 2 | 64.69 ms | 29.7 |
| `spawn` | 5,000 linked actors, each sending one result | 750057 | 10225 | 5001 | 19.67 ms | 26.2 |
| `commit` | 100,000 turns that do nothing | 1300007 | 100009 | 1 | 26.18 ms | 20.1 |
| `busy` | a ring of 1,000 actors, 50 messages going round | 8131278 | 280947 | 1001 | 192.20 ms | 23.6 |

In Wasm all four are inside the range of the workloads of §2 as measured in the same run (14.7 to 31.6 ns). Natively `send` and `spawn` are somewhat above the dearest of them (14.9 ns in this run). The charges were not raised further for that: Wasm is what production runs.

The turn that only ends costs 13 reductions in the `commit` workload (the 10 other instructions of its loop, 1 for the comparison, and the 2 of its `RECEIVE`), and a reduction of it costs what a reduction of simple instructions does. Ending and committing a turn therefore needs no charge of its own.

### 8.3 Fairness

An actor that never ends its turn is cut after its slice and goes to the back of its queue (specification §9.1, §9.2). How long another actor of the same priority waits, from the moment a message for it arrives until it runs, with the others all in the middle of turns they never end:

| Actors that never yield | Reductions they ran first | Native | Wasm |
|---:|---:|---:|---:|
| 1 | 2000 | 30.2 µs | 36.7 µs |
| 10 | 20000 | 165.2 µs | 199.9 µs |
| 100 | 200000 | 1518.3 µs | 1835.5 µs |
| 1000 | 2000000 | 15021.7 µs | 16907.4 µs |

These are actors of one priority, the shard is settled (no exit is being worked off, §8.4), and no `max` actor is runnable: `max` is for system actors only (no instruction spawns one) and always goes first, so every bound here holds while none of them has work. The wait is one actor slice for each actor in front of it in the queue, and nothing besides: 2000 reductions for one such actor, which is some tens of microseconds. A thousand of them make it wait 15 to 17 ms. Across priorities the interleave of specification §9.2 applies: with `high` actors that never yield, a slice goes to the `normal` queue after at most eight of theirs (`HIGH_RUN`). The `normal` actor at the front of its queue therefore runs after at most eight `high` slices; one with others in front of it waits for one such round for each of them. `crates/ravm-core/tests/examples.rs` holds both bounds in reductions as tests.

### 8.4 An exit that many are told of

What an exit does is charged to no actor: every actor linked with the one that ends is told, and every actor that monitors it, and those that end because of it tell theirs. Until M4 this was one step that was not cut. Measured then with 10,000 actors told, it took 3.1 to 5.1 ms natively and 3.5 to 4.0 ms in Wasm, 0.3 to 0.5 µs for each. An actor can be linked with all 16,383 others of a default shard, which made the step 5 to 8 ms, more than a shard slice; and the monitors held on one actor are bounded only by `max_actors` × `max_monitors`, so the step had no useful bound.

It is now the shard's work, done in pieces that are counted against the shard slice (contract 05 §4.10):

| Piece | Reductions |
|---|---:|
| A link or a monitor of the exited actor dealt with: the other side forgets it, and a signal for it is put in the queue | **4** |
| A signal handled: it becomes a message in a mailbox, or it ends an actor | **12** |

The values were set so that a reduction of this work costs what a reduction of other work does (§8.2). Measured with the same 10,000 actors, and a shard slice of exactly the work, so that the one call timed ends with it and runs no actor:

| One exit | Reductions | Native | Wasm |
|---|---:|---:|---:|
| of an actor that 10,000 others monitor | 160,000 | 3.38 ms, 21.2 ns per reduction | 3.68 ms, 23.0 ns per reduction |
| of an actor linked with 10,000, which end with it | 160,000 | 5.10 ms, 31.9 ns per reduction | 4.00 ms, 25.0 ns per reduction |

A record of another shard that is applied (contract 08 §6.2) is the same kind of work, a message put in a mailbox behind a decoding, and is charged as a signal handled: **12**, and 1 per 32 bytes of the record for its decoding; **1** for a record that is passed over. A record of any other kind (a link, a monitor, an exit) is charged the same. An exit that actors of another shard are told of makes one record for each in the pieces of this section: 4 for each as for an actor of its own shard, and 1 per 32 bytes of the reason, which is copied into each record where the actors of one shard share it. These are set by that likeness and are not measured: no workload has a second shard yet (M7).

In Wasm that is 23.0 to 25.0 ns, inside the 14.7 to 31.6 ns of all other work. Natively the second case is dearer than other native work (an actor's memory is given back when it ends), which does not matter for the target. The piece is not split further: an actor that ends costs more time than a message put in a mailbox, but both stay within the band.

What follows:

- **A call of the shard is bounded by its slice again**, and by one piece besides: a piece that is begun is finished. A piece is one link or monitor, or one signal; the dearest ends an actor and gives up its memory, its mailbox and the effects of its turn, which the limits of one actor bound and which was not measured apart at those limits. A default shard slice spent wholly on such work is 150,000 reductions: 3.5 to 3.8 ms in Wasm here, inside the 2.3 to 4.9 ms of §5. The 10,000 above take two default slices instead of one long step; every actor of a default shard linked with one takes two as well (262,128 reductions).
- **The work is not shorter, and no actor runs during it.** An exit and all that follows from it is still one step to the actors (contract 05 §4.10), so the longest time an actor waits for others is still set by the largest cascade, as in §8.3 it is set by the actors in front of it. What is bounded now is each call: between two of them the host gets control back and can take incoming events. Whether a slice fits what one event of a Durable Object may use is measured there in M6, like the shard slice itself (§5).
- **Monitors on one actor** are still bounded only by those of the whole shard. They no longer make one call long; they make the exit take that many more slices.

### 8.5 The turn ceiling

Contract 05 §2.7 sets `max_turn_reductions` to 20,000,000. With every kind of work measured, a reduction costs 14.7 to 31.6 ns in Wasm, so a turn that reaches the ceiling has used **0.3 to 0.6 s** of CPU here (0.17 to 0.35 s natively). That is what the ceiling was meant to be: far above what any reasonable turn needs (the largest message, 1 MiB, costs about 35,000 reductions to decode, and a full collection of the largest actor about 100,000), and short enough that a loop without a receive is ended within a second. **It stays**, and like the shard slice it is measured again in a Durable Object in M6.

## 9. A map from a list (M4)

`MAP_FROM_LIST` was added in M4 (contract 04 §2.4, issue #74). It has no charge of its own: each of its two passes over the list is charged as the walk of a list (1 per 16 cells), and the map is then made as `MAKE_MAP` makes it (1 per 256 pairs to number them, the comparisons of the sort, 1 per 4 words written). What was to be measured is whether a reduction of it stands for the same time as the others, since its passes also look at each tuple, and the second lays its key and value aside.

`cargo run --release -p ravm-core --example calibrate -- from_list` makes a map of a list of 1,000 pairs, whose keys are small Integers in no order, 201 times (16 December 2026, the machine of §1):

| | Reductions | Time | ns per reduction |
|---|---:|---:|---:|
| Native | 2,528,484 | 37.3 ms | 14.8 |
| Wasm | 2,528,484 | 74.8 ms | 29.6 |

Both are inside the range of §2 (8.6 to 16.2 ns natively, 15.6 to 32.7 ns in Wasm), so no charge was changed. One map of 1,000 entries is about 12,500 reductions: 63 for each pass, 4 to number the pairs, about 500 to write 2,001 words, and the rest comparisons, about 12 for each pair: those of the sort and those that look for equal keys.

Before, the library made such a map with 1,000 `MAP_PUT`s, at about 650,000 reductions (specification §14).

## 10. The standard library (M4)

The library is bytecode and has no charges of its own: what it costs is what its instructions cost. Whether those charges are right for it was measured at the end of M4 on its examples (`crates/ravm-std/examples/`), run in a shard with the default configuration like the workloads of §8: `cargo run --release -p ravm-core --example calibrate -- library` (16 December 2026, the machine of §1).

Native:

| Workload | Kind of work | Reductions | Actor slices | Actors | Time | ns per reduction |
|---|---|---:|---:|---:|---:|---:|
| `call` | a message to a server and a call of it, 10,000 times | 2942728 | 40038 | 3 | 46.84 ms | 15.9 |
| `restart` | a supervised server killed and started again, 1,000 times | 1109018 | 12023 | 2003 | 24.15 ms | 21.8 |
| `tasks` | 1,000 tasks that each sum 100 numbers, waited for in order | 1661345 | 4098 | 1001 | 18.71 ms | 11.3 |

Wasm:

| Workload | Kind of work | Reductions | Actor slices | Actors | Time | ns per reduction |
|---|---|---:|---:|---:|---:|---:|
| `call` | a message to a server and a call of it, 10,000 times | 2942728 | 40038 | 3 | 79.76 ms | 27.1 |
| `restart` | a supervised server killed and started again, 1,000 times | 1109018 | 12023 | 2003 | 36.19 ms | 32.6 |
| `tasks` | 1,000 tasks that each sum 100 numbers, waited for in order | 1661345 | 4098 | 1001 | 29.97 ms | 18.0 |

In Wasm all three are inside the range of §2 (15.6 to 32.7 ns), `restart` at its upper end; natively `restart` is above it, as `send` and `spawn` were in §8.2. No charge was changed, for the reason given there: Wasm is what production runs.

`restart` is the dearest because most of what it does is charged to nobody or by a constant: each round ends an actor (its link and its name are taken away, and the supervisor is told, which is the shard's work, §8.4) and spawns two, the child and the timer that forgets the restart, each for the 64 of §8.1. If M5 finds a restart dearer still once actors are stored, the charge of a spawn is where to look.

What the library costs in reductions, from the same runs:

| | Reductions |
|---|---:|
| A message to a server and a call of it, with the answer | about 294 |
| A restart by a supervisor: the child ended, the restart counted and its timer started, the child started under its name and its `init` run | about 1,109 |
| A task that sums 100 numbers: started, run, waited for | about 1,661, of which about 1,000 are the sum |

## 11. Persistence (M5)

A durable actor's turn ends with its continuation written and its memory built again from it (contract 06 §4.4, §4.5); a durable child's first continuation is written at `SPAWN`. The terms are encoded and decoded by the RTF codec of the arena, at its charges (§3, §8.1). What is added is per frame, and one constant:

| Work | Charge |
|---|---|
| A frame's module looked at, before anything is written | 1 |
| A module hash written; read and looked up | 1 each |
| The head (versions, turn, place, counts), written; read | 2 each |
| A frame's four fields, written; read and checked against its function | 2 each |
| A continuation written, besides: the rows the shard writes of the actor and removes, and the memory it builds anew | **96** |

Measured at the end of M5 (18 December 2026, the machine of §1) on the examples of durable actors (`crates/ravm-host/examples/`) and one measuring program, in `crates/ravm-core/benches/workloads/durable.rs`: `cargo run --release -p ravm-core --example calibrate -- durable` over the store in memory, natively and in Wasm, and `cargo run --release -p ravm-host --example persist` over the SQLite file.

### 11.1 What was changed

An actor takes 1,000 messages, each given from outside, run and committed before the next. Its turn does nothing with what it holds: it counts the message. The same actor is run volatile and durable, so the difference is what being durable adds. With the charges as they were set in M5 without a measurement, over the store in memory:

| The actor holds nothing | Reductions for a turn | Native | Wasm |
|---|---:|---:|---:|
| Volatile | 23 | 0.46 µs | 0.85 µs |
| Durable | 50 | 2.04 µs | 3.61 µs |
| What the durable turn adds | 27 | 59.4 ns per reduction | 102.3 ns per reduction |

A reduction of what a durable turn added stood for three to four times the dearest reduction of §2 (16.2 ns natively, 32.7 ns in Wasm). The 27 pay for the continuation: its head, its one frame and what the actor holds. Nothing paid for what the shard does with it: the actor's rows written, the row of the message it took removed, and the actor's memory made anew. That is some 1.3 µs natively and 2.1 µs in Wasm for every durable turn, whatever the actor holds. (These numbers are of a run of their own, before the change; the machine differs by about a tenth between runs, so they are not to be set against those of §11.2 to the last digit.)

One charge was added: **96** for a continuation that is written, paid where its head is (the constant `WRITTEN` of `interp/persist.rs`). It is charged to the actor at the end of its turn, and to the spawner of a durable child, as the rest of the continuation is. A durable turn now costs at least about 120 reductions more than a volatile one.

The simulation's smallest turn ceiling was 150 reductions, which no durable turn of its world fits under any more; it is 250.

### 11.2 Results

Over the store in memory, with the charge:

| The actor holds | Reductions for a durable turn | Native, for the turn | ns per reduction | Wasm, for the turn | ns per reduction |
|---|---:|---:|---:|---:|---:|
| nothing | 146 | 2.24 µs | 15.3 | 3.95 µs | 27.1 |
| a list of 1,000 integers | 5,209 | 59.96 µs | 11.5 | 97.50 µs | 18.7 |
| a map of 1,000 records | 22,302 | 366.94 µs | 16.5 | 576.58 µs | 25.9 |
| a binary of 64 KiB | 4,373 | 53.72 µs | 12.3 | 114.34 µs | 26.1 |

All are inside the ranges of §2 in Wasm (15.6 to 32.7 ns); natively the map is at the upper end of its range (8.6 to 16.2 ns) and a little above it. Of the 123 reductions that the durable turn of the first row adds, each stands for 14.4 ns natively and 24.3 ns in Wasm. No other charge was changed: the codec's charges hold for continuations as they do for messages.

The volatile turn of this workload costs 20 ns for each of its 23 reductions natively and 41 ns in Wasm, which is above the range. That is not a charge that is too low: each message is an input from outside with a call of the shard of its own, which is the host's work and is charged to no actor (§8).

**A durable actor pays for all it holds at every turn.** An actor that holds a map of 1,000 records spends 22,302 reductions, eleven actor slices, to end a turn that changed nothing of the map. So what a durable actor holds is to be kept small. Writing only what a turn changed, and large binaries held outside the actor (specification §7.5), are not built; this number is what they would save.

### 11.3 What is charged to nobody

Loading an actor and dropping it from memory are charged to no actor and to no slice, by contract 06 §8.3: nothing an actor can see may depend on whether it was in memory. What bounds them is counted in actors: 64 are dropped in one call, and an actor is loaded when it is needed, one at a time. Of a recovery only the exits of the lost volatile actors are counted against the shard slice, as any exit is (contract 06 §7.2); what it reads is charged to nobody. With 1,000 durable actors that hold a number and a count and wait, the first line for all of them together and the others for each:

| | Memory, native | Memory, Wasm | SQLite, not synced | SQLite, synced |
|---|---:|---:|---:|---:|
| A shard activated over them, until it has recovered (with opening the store): for all of them, not for each | 0.03 ms | 0.03 ms | 0.29 ms | 3.86 ms |
| Dropped from memory | 0.55 µs | 0.69 µs | 1.73 µs | 51.82 µs |
| A message and its turn, the actor in memory | 2.83 µs | 4.21 µs | 5.22 µs | 8.74 µs |
| The same, the actor not in memory: it is loaded first | 4.49 µs | 6.51 µs | 8.99 µs | 16.34 µs |
| So loading one costs | 1.66 µs | 2.30 µs | 3.77 µs | 7.60 µs |

Loading an actor costs about what its turn of 149 reductions does. **A recovery does not load the actors that wait** (contract 06 §7.3; issue #121): the first line is the time for the whole shard, and it is that of the activation, of which the synced commit is most over the file. Before, a recovery loaded each of them, 1.21 µs natively over memory and 3.45 µs over the file for each. The other lines were measured before that change and are not affected by it.

### 11.4 The store

The time a store takes is not in a reduction: it differs by orders of magnitude between stores, and a module must not depend on which one it runs over (specification §9.3). Over the SQLite file of `ravm-host`, on the SSD of the machine of §1 (Btrfs), the same 1,000 turns, each in a transaction of its own:

| The actor holds | Memory | SQLite, not synced | SQLite, synced at every commit |
|---|---:|---:|---:|
| nothing | 2.24 µs | 49.6 µs | 3.45 ms |
| a list of 1,000 integers | 59.96 µs | 120.9 µs | 3.81 ms |
| a map of 1,000 records | 366.94 µs | 404.4 µs | 4.17 ms |
| a binary of 64 KiB | 53.72 µs | 180.9 µs | 3.73 ms |

A transaction of the engine costs some 50 µs, and one that is durable when it returns (contract 06 §2.3) costs 3.4 ms on this disk, nearly all of it the sync. A shard does not commit at every turn: it ends its transaction when a call of `Shard::run` leaves it settled, so a host that gives many inputs before it runs pays one sync for them all. Dropping 1,000 actors took 16 calls, of which 15 commit, which is the 51.82 µs above. What a commit costs in a Durable Object is to be measured in M6.

### 11.5 Bytes stored

The bytes of the keys and values of an actor's rows, over the store in memory:

| A durable actor that holds | Bytes |
|---|---:|
| nothing but its count | 73 |
| its number and a count (one of 1,000 that wait) | 74 |
| a list of 1,000 integers | 4,065 |
| a map of 1,000 records | 21,947 |
| a binary of 64 KiB | 65,612 |

An actor that holds next to nothing is some 74 bytes in two rows: its `actor` row and one `state` row with its continuation. In the SQLite file 1,000 such actors take 135 bytes each (the file grows from 12,288 to 147,456 bytes), the rest being the engine's pages and its index of the keys.

## 12. In a Durable Object (M6)

What a reduction costs where production runs: the module of `ravm-cf` in a Durable Object of Cloudflare, measured on 21 December 2026 by `npm run measure` (`cloudflare/runtime/`, `docs/ravm/platform.md` §22, which has the method and everything else that was found). The clock of an object stands still while it computes, so a time is what a caller took for a call with the work, less the same call without it, the least of five. Beside it, the same workloads of the same day on the machine of §1: natively and in Wasmtime, over the store in memory (`calibrate -- durable`).

| Workload | Reductions | Native | Wasmtime | Durable Object | ns per reduction there |
|---|---:|---:|---:|---:|---:|
| A volatile turn, its message from outside | 23 | 0.43 µs | 0.94 µs | 2.3 to 2.7 µs | 100 to 117 |
| A durable turn, the actor holds nothing | 146 | 2.08 µs | 3.70 µs | 25.5 µs | 175 |
| … a list of 1,000 integers | 5,209 | 62.1 µs | 96.0 µs | 194.9 µs | 37.4 |
| … a map of 1,000 records | 22,302 | 381.0 µs | 540.3 µs | 628.4 µs | 28.2 |
| … a binary of 64 KiB | 4,373 | 61.9 µs | 111.1 µs | 177.2 µs | 40.5 |
| A call and its answer, 100,000 times (`send` of §8.2, five times as long) | some 10.9 million | | | 446 ms | 41 |

- **In this run a reduction cost 28 to 41 ns in a Durable Object where the work is the VM's**, against 18 to 25 ns in Wasmtime on the machine of §1: one and a half times as much.
- **The times of an object differ from run to run by a factor of two and more.** Two runs of the same day before this one gave 79 and 143 µs with the list (15 and 27 ns per reduction), 218 and 349 µs with the map (10 and 16 ns), 95 and 205 µs with the binary (22 and 47 ns), and 209 and 203 ms for the calls (19 ns). They are too low by the time an object takes to be made, which this run no longer counts, tens of milliseconds at most. An object runs on a machine the platform chose, beside whatever else is there. So a reduction in an object is some 10 to 50 ns: the range of §2 in Wasm (14.7 to 31.6 ns) and beyond it at both ends. The charges were set by what kinds of work cost against each other, which a machine does not change, and none was changed.
- **The store's time is not in a reduction, and here it shows**: the durable turn of an actor that holds nothing is 25.5 µs, of which some 20 µs are the commit of the object's SQLite. That is the transaction of §11.4, 50 µs over the file natively. The volatile turn is far above the range for the reason of §11.2: each message is a call of the boundary, which is charged to no actor, and here a call from JavaScript into the module.
- **A shard slice of 150,000 reductions is 3 to 6 ms in an object** (at the 19 and 41 ns of the calls), and an actor slice of 2,000 some 40 to 80 µs.
- The turn ceiling of 20,000,000 reductions (§8.5) is 0.2 to 1 s there.

## 13. A channel at its limits (M7)

`cargo run --release -p ravm-core --example calibrate -- channel` fills the channel of one shard to another to each of its limits (contract 08 §8: 10,000 records, 8 MiB), in one turn of a durable actor, over the store in memory. It then builds the sender again from its rows, carries the batches to the receiver, whose actor keeps them in its mailbox, and answers them. Natively, on the machine of §1, the best of five runs:

| | 10,000 messages of 2 bytes | 127 messages of 64 KiB | 8 messages of 1 MiB |
|---|---|---|---|
| Bytes the sender counts ([`Shard::memory`]) | 20,000 | 8,323,580 | 8,388,512 |
| Batches, and their bytes together | 1, 89,879 | 3, 8,324,611 | 3, 8,388,591 |
| Shard slices in which the receiver applied them | 1 | 3 | 3 |
| The turn that fills, with its commit | 5.4 ms | 7.4 ms | 10.5 ms |
| The sender built again | 1.5 ms | 0.7 ms | 0.8 ms |
| The batches made | 0.3 ms | 2.3 ms | 1.5 ms |
| The batches applied | 5.2 ms | 9.0 ms | 7.1 ms |
| The answers taken | 1.4 ms | 0.05 ms | 0.01 ms |

What this says of the two limits:

- **10,000 records are one shard slice of the receiver.** A record that is applied is charged 12 and 1 per 32 bytes (§8.4), so 10,000 small ones are 120,000 of the 150,000 reductions of a slice: a channel that is full of them keeps the actors of the receiver waiting for one slice, some 5 ms here. A higher limit would be more than a slice.
- **8 MiB are three batches.** A batch is at most 4 MiB (contract 08 §5.3), and a record is never cut, so a full channel of large messages leaves in three calls, each an eighth of the 32 MiB a call between objects carries. A slice for each: the charge by bytes cuts a batch of 4 MiB at about one slice.
- **A full channel is a sixth of the budget**, 8 MiB of the 48 MiB of `shard_bytes`, as a full mailbox is (`platform.md` §22). The records of durable actors have rows and are not held against the budget; the shard still holds them in memory, which is what the limit bounds for each shard it sends to.
- **A recovery reads every record again**: 1.5 ms for 10,000 rows from the store in memory. That is the read contract 08 §7.4 has done when a batch is asked for, and which is still done at the end of the recovery.

These are native times over a store in memory. No Durable Object carries a batch yet; what the calls and the rows cost there is measured with the shards that send to each other in objects, and the limits are held against that again then.

## 14. A channel in Durable Objects (M7, issue #190)

§13 is native. Between two Durable Objects, measured by `npm run channels -- limit cost` (`platform.md` §27, with what the figures include):

| | On the platform | workerd on a laptop |
|---|---|---|
| 10,000 messages from one shard to another, each in a turn of its own | 0.84 s, 2 calls | 0.45 s, 11 calls |
| The same in one turn | 0.89 s, 1 call of 102 KB | 0.23 s |
| A channel at 10,000 records, the 10,001st | The turn refused, the sender ended, the records kept | The same |
| An exit told an actor of another shard, by a monitor, by a link | 146 ms, 129 ms | 9 ms, 9 ms |

The limits of contract 08 §8 are confirmed by it and stay: a full channel is carried in about a second, which is less than the 30 s after which a call is given up.

## 15. Immediate host calls (M8, issue #209)

`HOST_CALL` of an immediate function (contract 09 §4.1) is charged 4 and its own 1, and `random.bytes` and `log.write` 1 for every 64 bytes besides (specification §9.3). These are set, not measured: no workload of `calibrate` calls a host, because what a call costs is its host's. They are held to what is measured beside them:

- The 4 is what the instruction does in the shard before the host is asked: it reads its operands, looks the capability up among the shard's, and holds the resource's kind against the function's. That is a lookup in a map of at most 1,024 entries and no loop over anything an actor gives, of the order of a `MAP_GET`.
- 1 for 64 bytes is the charge of a block that is moved (§3): the bytes are filled or read once, and checked as UTF-8 once.

`tests/hosts.rs` pins the three.

**In a Durable Object** (issue #217, `platform.md` §28.2 and §36.2) the calls are measured by an actor that makes one many times in a row, beside one that only loops as often. Under `npx wrangler dev` on the machine of §1, 29 December 2026: `clock.now` took 0.20 to 0.24 µs, `random.bytes` of 32 bytes 1.1 µs, and `log.write` of a line of 64 bytes 190 to 240 µs, where a turn of the loop, fourteen instructions, took 1.0 µs. So the clock, at 5 reductions, is charged what it costs beside the instructions around it and somewhat more, and random bytes, at 6, about a third of it: the bytes are the platform's source of randomness, asked through an import, which no charge for a block that is moved has in it. They stay: 32 bytes are a microsecond, and the most a call gives, 1,024, are charged 21. **A line of the log is not charged what it costs** where the console is slow: 6 reductions for a line that took two hundred microseconds under `wrangler dev`. The charge is for the shard's work, and what bounds an actor that writes lines is the ceiling of its turn (§8.5), 3.3 million lines at most; a host whose log is dear bounds the lines itself. On Cloudflare (the preview of the pull request, one run): the clock could not be told from the loop, whose turn took 0.70 µs; random bytes took 0.31 µs, and a line of the log 4.0 µs. So there a line costs what some 80 reductions do and is charged 6, which is still the host's console and not the shard's work, and the charges stay.

## 16. Asynchronous host calls (M8, issue #210)

`HOST_CALL` of an asynchronous function (contract 09 §4.2 to §4.6) is charged the 4 of §15, 1 for every 64 bytes it holds against a scope or reads as a header, the encoding of its arguments as RTF, and 16 for the request (specification §9.3). Set, not measured, for the reason of §15: what a request costs is mostly its host's, and no host of `calibrate` makes one.

- The bytes that are looked at are bounded whatever the arguments are (a URL of 8,192 bytes, a key of 1,024, headers of 16 KiB, the name of a sandbox or of a Container of 64, a path of a file of 1,024 and one of a request to a Container of 8,192), so the check is at most some 400 reductions and is not taken up again. A body or a statement is not looked at in the shard at all.
- The encoding is that of `SEND` (§3, §8.1), with the same pieces: arguments of a megabyte are encoded over several slices.
- The 16 is beside the 10 of `SEND` for a message kept until its commit and placed in a mailbox: a request is kept until its reply, which is a message placed in a mailbox too, and for a durable actor it has a row that is written and deleted. The row itself is part of the commit, as the rows of a continuation are (§11).

`tests/requests.rs` pins the charge. What a request costs in a Durable Object, in commits, rows and time, is `platform.md` §28.2.

## 17. An upgrade (M8, issue #217)

`REBIND` (contract 05 §10.1) is charged as an instruction that looks one number up among the releases of its shard, and an actor that goes to a release writes what any turn of a durable actor writes: its row, which has the release from then on (contract 06 §5.3), and its continuation. No workload of `calibrate` has releases; what an upgrade takes was measured in Durable Objects (`platform.md` §36.2):

| | Under `wrangler dev`, the machine of §1 | On Cloudflare |
|---|---|---|
| 1,001 durable actors asked to go to a release, one after another, with a count of them behind | 0.23 to 0.24 s, 2,016 rows written | 0.30 s, 2,016 rows written |
| The same count alone | 0.06 s | 0.11 to 0.15 s |
| 10,001 actors, beside clients that added | 2.4 s, 26,090 rows; the count alone 1.7 to 1.9 s | Not run |
| A shard takes a release away, with a thousand durable actors | 62 to 65 ms | 106 ms |

- **An upgrade is a turn of the actor**, and costs what a durable turn costs (§11, §12): some 0.2 ms an actor here, most of it the commits, with two rows written for each of a thousand and 2.6 for each of ten thousand. Ten thousand took ten times as long as a thousand, and the actors that were out of memory were loaded for it, which is most of the count alone.
- **What a shard reads to take a release away** is a row or two of every durable actor (`platform.md` §35.4), so its time is the actors' count: bounded at 10,000 (`RETIRE_ROWS`), above which the shard does not look, and said so in 0.48 s.

## 18. A trace (M9, issue #280)

A trace (contract 10 §5) charges no reductions, so what it costs is time alone: `cargo run --release -p ravm-core --example calibrate -- trace` runs the workloads of actors (§8) with no trace, with one of every kind and with one of turns alone, the three in turn, and takes the records after every shard slice as a host does. On the machine of §1, 2 January 2027, the fastest run of each, in ns per reduction:

| Workload | Native: off | Every kind | Turns alone | Wasm: off | Every kind | Turns alone | Records of every kind | Of turns alone |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `send` | 18.58 | 20.65 | 18.61 | 32.87 | 32.99 | 33.08 | 160,040 | 40,004 |
| `spawn` | 28.81 | 28.54 | 29.10 | 32.21 | 32.71 | 32.56 | 35,228 | 10,002 |
| `commit` | 17.21 | 17.93 | 17.49 | 26.70 | 29.03 | 28.05 | 200,012 | 100,002 |
| `busy` | 19.08 | 19.95 | 19.24 | 32.98 | 33.88 | 34.16 | 1,032,700 | 251,252 |

Wasm is `--target wasm32-wasip1` in Wasmtime. The machine ran faster on this day than on those of §8: the columns are held against each other, not against the tables before.

- **A trace of every kind costs up to a tenth of a shard's time**: between nothing that the run tells apart and 11 % natively (`send`), and up to 9 % in Wasm (`commit`, whose turns do nothing: two records for thirteen reductions); one of turns alone up to 5 %. It makes no row and charges nothing, so a shard's rate in reductions a second falls by that much and nothing else changes. Two runs of one build differ by 2 to 3 % here, so the smaller figures are not told apart from none.
- **With the flag off the module is no slower than before.** The same program built from the commit before the trace, run in turn with this one: in Wasm `send` 32.4 against 32.9 ns, `spawn` 31.1 to 31.4 against 31.5 to 31.6, `commit` 26.9 to 27.1 against 26.8 to 27.1, `busy` 32.6 to 33.0 against 32.8 to 33.0, which is within what two runs of one build differ by. Natively three of the four are level too (`send` 18.0 to 18.5 against 17.9 to 18.3, `commit` 16.4 to 17.1 against 16.8 to 17.2, `spawn` at 21.4 or at 27.5 in either build, by where the machine put it), and `busy` is 3 % slower (18.2 against 18.7 to 19.1). That stayed when the hooks were compiled out, so it is not what a hook does; that it is where the code of the shard lies is a guess that was not shown. What a hook does when the trace is off is one test of a byte. The first build did more, it emptied the list of the host calls of a slice after every slice, and that cost `commit` a tenth; the list is looked at only when it holds something now (`Shard::called`).
- **What a shard holds of a trace** is `max_trace_records` records of at most 40 bytes (`tests/trace.rs` holds that): 1.25 MiB at the default, and nothing while no trace is on, outside the shard's budget.
- **The default of `max_trace_records` is 32,768 for these runs.** A shard slice of the default size (150,000 reductions) made up to 23,000 records of every kind here, so a host that takes the trace after every shard slice lost none. With 4,096, which contract 10 first proposed, the same runs lost two thirds to four fifths of their records, and were told how many. A shard of shorter turns than these makes more: a host that loses records asks for fewer kinds or for some actors alone, or gives the shard a larger bound.
