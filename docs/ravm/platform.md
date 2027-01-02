# RAVM on Cloudflare: what was measured (M6a)

**Status:** M6a is done. All twelve facts are measured (§10), on 18 and 19 December 2026; what was decided from them is in §11, and the specification and the contracts say what was found where it bears on them (specification §18 has the list).

The design of RAVM rests on facts about Cloudflare that were not confirmed when it was written. Specification §18 lists them, and until each is tested the design uses the conservative assumption (decision D15). This document says how they were tested and what was found. A result that changes a limit or a rule is written into the specification and the contracts too.

## 1. The experiments Worker

`cloudflare/experiments/` holds a Worker with one Durable Object class over SQLite, `Lab`. A request names an experiment; the Worker makes a new object for it, the object runs the experiment and its storage is deleted afterwards, so no run finds what another left. An experiment is either one event of its object (`run`), or it is driven from the Worker (`drive`), which asks the object for the experiment's steps as it needs them: that is how two events of one object at once, or an object that is ended and asked again, are tested. An experiment may also be given the object's alarm (`alarm`).

| Part | File |
|---|---|
| The entry: who may ask, which experiment, the answer | `src/index.ts` |
| What an experiment is, and the form of a result | `src/experiment.ts` |
| The experiments, one file each, and their list | `src/experiments/` |
| Asks the deployed Worker for one run | `scripts/run.mjs` |
| Builds the runtime for Wasm, for the Worker to load (§8) | `scripts/runtime.mjs` |
| Finds what a bundle may weigh, with a Worker of its own (§8.1) | `scripts/bundle.mjs` |
| Asks for the same run again and again and says what changed (§9.2) | `scripts/repeat.mjs` |
| Results that are kept | `results/` |

It is outside the Cargo workspace and outside CI. No check of a pull request deploys it or needs a Cloudflare account, and it is deployed by hand (§3). This is not the Preview path of `../engineering_setup.md` §7, which is built in M6.

A new experiment is a file in `src/experiments/` that exports an `Experiment`, and a line in `src/experiments/index.ts`.

`src/experiments/writes.json` is what a shard asks of its store for the workloads of persistence, operation by operation, printed by the example `writes` of `ravm-core` (`cargo run --release -p ravm-core --example writes > cloudflare/experiments/src/experiments/writes.json`). `src/experiments/writes-pending.json` is the same through the store that keeps the open transaction in memory (`ravm_core::pending`): what reaches the store below it, which is what a Durable Object's database will be asked (`cargo run --release -p ravm-core --example writes -- pending > cloudflare/experiments/src/experiments/writes-pending.json`). The experiment `commit` replays it. A change to what the shard writes (contract 06 §5, §6) needs the file written again and the experiment run again.

### 1.1 What was decided

| Question | Decision |
|---|---|
| The language of the Worker | TypeScript. Most facts are about the platform, not about the runtime, and are shortest to ask there |
| The Rust side | Not `ravm-cf`. The facts that need the runtime in Wasm (2 and 9) load a module built for `wasm32-unknown-unknown` by a throw-away crate of the experiment that needs it (issue #109). `ravm-cf` stayed empty until M6 |
| `ravm-cf` and `ravm-host` | `ravm-cf` no longer depends on `ravm-host`, which has been native only since it holds `rusqlite`. The two share what is in `ravm-core` and nothing else (§11) |
| Who may run an experiment | Only a request with the deployment's token. The address of a Worker is public, and an experiment costs what it writes |

## 2. The form of a result

A run answers with one JSON document:

| Field | Content |
|---|---|
| `experiment`, `fact`, `about` | What was run, and the fact of specification §18 it tests (`null` when it tests the frame) |
| `ran_at` | When, in UTC |
| `compatibility_date` | The compatibility date the Worker was deployed with (`wrangler.jsonc`) |
| `version` | The version of the Worker that Cloudflare ran |
| `params` | What the request asked for besides the defaults: how many rows, of what size, how often |
| `measured` | What was found: numbers, texts and truth values, each under a name that says what it is |
| `error`, `object` | In place of `measured`, of a run that failed: what the failure said, and the id of the object it ran in (`not_cleared` beside them, if the object's storage could not be deleted after the run). That the platform refuses something is a result, and such an answer is kept like any other |

A result that this document relies on is kept as `cloudflare/experiments/results/NAME.json` (`npm run experiment -- NAME --save`), so that a later run, after the platform or the compatibility date has changed, can be held against it. Where a result depends on the plan of the account or on where the object ran, the section of that result says so. No address, account or token is part of a result.

## 3. How to run it

Needed: Node.js 22.19 or later, the Rust toolchain of the repository with the target `wasm32-unknown-unknown` (the Worker loads the runtime, which `npm run check` and `npm run deploy` build first, into `src/runtime/`, which git ignores), and a Cloudflare account that `wrangler` is logged in to (`npx wrangler login`), with Workers and Durable Objects over SQLite. With several accounts, `CLOUDFLARE_ACCOUNT_ID` chooses one. Nothing of the account is in the repository.

```
cd cloudflare/experiments
npm ci
npm run check                                   # the runtime, and types
npm run deploy                                  # prints the address
openssl rand -hex 32 | tee /dev/stderr | npx wrangler secret put LAB_TOKEN
```

The last line makes the token, shows it once and stores it with the Worker. Keep the address and the token in `cloudflare/experiments/.lab.env`, which git ignores:

```
LAB_URL=https://…
LAB_TOKEN=…
```

Then:

```
set -a; . ./.lab.env; set +a
npm run experiment                              # lists the experiments
npm run experiment -- row                       # runs one
npm run experiment -- row rows=1000 bytes=1024  # with parameters
npm run experiment -- row --save                # and keeps the result
```

A Worker without the secret answers nobody. `npx wrangler dev` runs it on the local machine, with `LAB_TOKEN=…` in `.dev.vars`; what is measured there says nothing about Cloudflare. `npx wrangler delete` removes the deployment and its objects.

The Worker deletes the storage of a run's object after the run, also when the run failed. Should an object be ended so that even this fails, `POST /clear/ID` with the `object` of the failed answer deletes it.

## 4. What the frame showed

The first experiment, `row`, is the proof that the frame works: an object writes rows of random bytes to a table of its database, reads each again and compares. It tests none of the twelve facts.

Kept results (`results/`), 18 December 2026, compatibility date 2026-12-01, `wrangler` 4.176.0. In each, every row was read back the same, and the database counted as many rows written and as many read as there were rows:

| Result | Rows | Bytes each | Database | Clock over the writes | Clock over `sync()` |
|---|---|---|---|---|---|
| `row.json` | 100 | 100 | 24,576 bytes | 0 ms | 39 ms |
| `row-990.json` | 1,000 | 990 | 1,048,576 bytes | 0 ms | 16 ms |
| `row-1024.json` | 1,000 | 1,024 | 4,698,112 bytes | 0 ms | 128 ms |
| `row-large.json` | 10,000 | 65,536 | 662,032,384 bytes | 0 ms | 17,958 ms |

The time over `sync()` is of one run each, and it varies between runs of the same size: it is not a measurement of what a commit costs (issue #106).

What follows for the experiments to come:

- **The clock of an object stands still while it computes.** `Date.now()` did not move over 655 MB of writes: it moves only when the object waits for something outside. An experiment cannot time its own writes from inside; it can time what it waits for (here `sync()`, which returns when the writes are durable), count what the database reports, or be timed by the one who asked. Issue #106 needs one of these for what a commit costs.
- **Rows are counted by the database.** Each statement reports the rows it wrote and read, which is what fact 11 asks for.
- **A row a little over 1,000 bytes takes a page more.** In a table `WITHOUT ROWID`, 1,000 rows of 990 bytes made a database of 1,048,576 bytes, and 1,000 rows of 1,024 bytes one of 4,698,112: about 4.7 KB a row. This agrees with SQLite's rule for such tables, which keeps at most about a quarter of a 4,096-byte page of a row in place and puts the rest on pages of its own. It matters for the tables of contract 06 §5 and for the chunk of a continuation, and is measured with facts 1 and 11 (issue #106).
- **A new version is not everywhere at once.** For some seconds after the secret was set, a request was still answered by the version without it and refused. That is a first sight of fact 10 (issue #110), not a measurement of it; a run is asked for only when the deployment has settled.

## 5. Storage (issue #106)

All of this was run on 18 December 2026 with compatibility date 2026-12-01. The results are in `results/` under the names given. What Cloudflare documents is quoted from its pages on the limits and the pricing of Durable Objects as they were on that day, and marked as documented: it was not measured.

### 5.1 Fact 1: the largest row

Experiment `limit` (`limit.json`) searches for the largest size that is taken, up to 16 MiB.

| What | Largest taken | One byte more |
|---|---|---|
| A blob as the value of a row | 8,388,635 bytes | `string or blob too big: SQLITE_TOOBIG` |
| A text as the value of a row | 8,388,635 bytes | the same |
| A blob as the key of a row | 8,388,635 bytes | the same |
| Two values of that size in one row | refused | the same |
| A value of the key-value interface | 8,388,616 bytes | the same |

So the limit is 8 MiB and a few bytes, and it is of the whole row, not of one value. It is documented as 8 MB for a string, a blob or a row. The conservative assumption of the design, a chunk of 1 MiB (specification §8.3, `PIECE_BYTES`), is within it eight times over; `MAX_VALUE_BYTES` and the proposed limits of contract 02 §6.2 and contract 03 hold. The chunk is not made larger (§11), though §5.2 shows that a row costs the same whatever it holds.

Also documented, and not reached by the store as it is: a statement of at most 100 KB, at most 100 bound parameters, at most 100 columns; 10 GB for one object on the paid plan.

### 5.2 Fact 11: what a commit writes, and what is billed

Experiment `commit` replays the operations a shard asked of its store (`writes.json`, §1) with the tables and statements of the SQLite store of `ravm-host`, and adds up what each statement reports as rows written and rows read. Cloudflare bills these two counts and the bytes stored; it documents that a delete counts as a row written.

A turn of a durable actor that takes one message (`commit-turn_*.json`, each turn done 200 times):

| The actor holds | Bytes of values written | Rows written | Rows read |
|---|---|---|---|
| Nothing besides its count | 55 | 4 | 1 |
| A list of 1,000 integers | 4,047 | 4 | 1 |
| A map of 1,000 records | 21,929 | 4 | 1 |
| A binary of 64 KiB | 65,594 | 4 | 1 |

The four rows written are the message put into the mailbox, the same message deleted when it is taken, the continuation, and the shard's clock in `meta`. **What is held does not change the count**: a continuation is one row until it passes a chunk.

A hundred durable actors (`commit-spawn_100.json`, `-drop_100`, `-load_100`, `-recover_100`):

| Step | Operations | Rows written | Rows read | For each actor |
|---|---|---|---|---|
| Spawned, each with a timeout | 569 | 559 | 110 | 5.6 written |
| Dropped from memory | 102 | 101 | 1 | 1 written |
| Each loaded by a message, one turn each | 801 | 301 | 600 | 3 written, 6 read |
| Recovered by a shard activated over them | 81 | 4 | 77 | none: see below |

The last line was 583 operations and 579 rows read until a recovery loaded no actor that it does not need (issue #121; measured again on 19 December 2026, with the lines above it). The 77 rows that are still read are the shard's own: its atoms, of which this world had 52 when this was measured (since issue #209 a shard has 47 atoms more of its own, those of contract 09 §11, so every number of rows read at an activation here is 47 higher now), its `meta` rows, and a look or two into each table. None is a row of an actor, and the number does not grow with the actors (`tests/recovery.rs` of `ravm-core` holds that). The one row that dropping now reads is the look for a `due` row whose time has come, of an actor that is not in memory.

What follows:

- **A durable turn costs four rows written.** At the documented price beyond what the paid plan includes (1 USD for a million rows written, 0.001 USD for a million rows read) that is 4 USD for a million durable turns, and reading is three orders of magnitude cheaper than writing. The included 50 million rows written a month are 12.5 million such turns.
- **Half of the four are avoidable.** A message that arrives and is taken in the same transaction is written and deleted again, two rows for nothing that is there afterwards. A store that keeps the writes of the open transaction in memory until the commit (§5.3) need not put it. That store is what was decided (§11) and is measured below.
- **Bytes are not what is billed for a write.** Writing only what a turn built (issue #103) saves no row, and storing each slot as a row of its own would write more rows, not fewer. On Cloudflare its gain is in the time the VM takes to walk and build again what an actor holds, not in what the store costs.
- **Stored bytes are billed by the month** (documented: 0.20 USD for a GB-month beyond 5 GB). `calibration.md` §11.5 has what an actor stores; §4 here shows that a row a little over 1,000 bytes takes a page more.

**Through the store that keeps the open transaction in memory** (`ravm_core::pending`, issue #120; measured on 19 December 2026 with `commit through=pending`, `commit-pending-*.json`). What reaches the database is what a transaction comes to: for a turn the delete of the message, which was never put, and the two rows that remain.

| | Rows written | Rows read | Before |
|---|---|---|---|
| A turn of a durable actor, whatever it holds | 2 | 0 | 4 written, 1 read |
| A hundred actors spawned, each with a timeout | 259 | 10 | 559 written, 110 read |
| Dropped from memory | 101 | 1 | the same |
| Each loaded by a message, one turn each | 101 | 500 | 301 written, 600 read |
| Recovered by a shard activated over them | 4 | 77 | the same |

- **A delete of a row that is not there is not billed**: it writes no row and reads none. So the store need not know whether a row it is told to delete is below it, and a message that arrives and is taken within one transaction costs nothing.
- **A durable turn is two rows written**: its continuation and the shard's clock. That is 2 USD for a million durable turns that are each committed alone, and the clock is one row for a commit, however many turns the commit holds.
- The reads that went are those of rows the transaction had written itself. What a commit waits to be durable is as before, 2 ms as the median of 200.
- When a turn puts a row with the bytes it already has, there is nothing to wait for: 200 such commits took no measurable time. The experiment gives each of its turns other bytes for that reason, as an actor's state is another after a turn.

### 5.3 A transaction over several events (contract 06 §2.4)

Experiment `transaction` (`transaction.json`) is driven from the Worker: it asks its object for a second event while a first one waits, and ends the object on purpose.

| Question | Found |
|---|---|
| May SQL begin or end a transaction (`BEGIN`, `SAVEPOINT`, `COMMIT`, `ROLLBACK`)? | No: each is refused, with a message that names `transaction()` and `transactionSync()` |
| A `transactionSync` that fails | Its write is undone |
| A `transaction()` that waits a second inside, and another event meanwhile | The other event does not run until the transaction has ended: in both cases it ran after the wait had begun and not during it. It then sees the row if the transaction committed, and not if it failed |
| No transaction: an event writes a row, waits a second, writes another; another event meanwhile | The other event runs during the wait and sees the first row |
| A row is written and the object ended at once (`abort`) | The row is not there afterwards |
| A row is written, the event waits 1 ms without asking for anything, and the object is ended | The row is there afterwards |
| A row is written inside a `transaction()` that is open, and the object ended | The row is not there afterwards |
| A row is written, `sync()` awaited, and the object ended | The row is there afterwards |
| A bookmark is taken, a row written and synced, the bookmark asked to be restored at the next start, and the object ended | The row is not there afterwards: the database is as it was at the bookmark |

So the object's database commits whatever an event has written as soon as the event waits for anything, and there is no transaction of the platform that stays open while other events are let in. The transaction of contract 06 §2.2, which is open over several slices of the shard with events between them, cannot be an open transaction of the database. The adapter has these ways to keep it together:

1. **Keep the writes of the open transaction in memory** and give them to the database at the commit, in one event that does not wait between them: reads go through what is kept. The loss of the object's memory then loses exactly the open transaction, as §2.2 asks. This also removes the rows that are written and deleted within one transaction (§5.2).
2. **Let no other event in** while a transaction is open, by not waiting between its slices or by `transaction()`. This is against what fact 3 is asked for: a shard that admits events between its slices.
3. **Restore a bookmark** taken at the last commit when the object starts after a loss. It was seen to work; what it costs and how far back a bookmark reaches were not measured.

The first is the one that needs nothing of the platform beyond what was seen here. The first is taken (§11): it is `ravm_core::pending`, and what a turn writes through it is in §5.2.

What "durable" means for the adapter (contract 06 §2.3) is not settled by this: that a row is there after `abort` says that the next start of the object reads it, not that it would outlive the machine. `sync()` is what waits for that, and fact 5 (issue #108) asks what is held back until then.

### 5.4 What one transaction takes, and what a commit waits

Experiment `bulk` writes rows in one `transactionSync` and then waits until they are durable (`bulk-*.json`):

| Rows | Bytes each | In all | Taken | Wait until durable |
|---|---|---|---|---|
| 100,000 | 100 | 10 MB | yes | 168 ms |
| 1,000,000 | 100 | 100 MB | yes | 6,691 ms |
| 1,000 | 1,048,576 | 1 GB | yes | 27,813 ms |
| 2,000 | 1,048,576 | 2 GB | yes | 33,237 ms |
| 3,000 | 1,048,576 | 3 GB | no: `Durable Object exceeded its CPU time limit and was reset` | |

No limit on the rows or the bytes of one transaction was met: what ended the largest was the time the object may compute for one request, which is documented as 30 seconds unless it is configured higher, up to 5 minutes. The transaction of contract 06 §6 in which one exit tells many durable actors is far inside what was taken: a million rows in one.

What a commit of one durable turn waits until it is durable, from the 200 turns of each run of §5.2:

| The actor holds | Least | Median | Most | Mean |
|---|---|---|---|---|
| Nothing besides its count | 1 ms | 2 ms | 5 ms | 2.6 ms |
| A list of 1,000 integers | 1 ms | 2 ms | 9 ms | 2.7 ms |
| A map of 1,000 records | 1 ms | 2 ms | 5 ms | 2.0 ms |
| A binary of 64 KiB | 1 ms | 2 ms | 4 ms | 1.9 ms |

The clock of an object has a resolution of a millisecond, and these are of one run each at one place and time. Within that, a commit that is waited for takes about 2 to 3 ms and does not depend on what the actor holds up to 64 KiB: the same order as the SQLite file that is synced at every commit (`calibration.md` §11.4, 3.45 ms), and far more than the turn itself (about 4 µs in Wasm for a small actor, `calibration.md` §11.2). A shard that waits for every turn to be durable does a few hundred turns a second; one transaction for many turns (contract 06 §6.1) is what the design already has for this.

## 6. Events and time (issue #107)

Run on 18 December 2026 with compatibility date 2026-12-01; the results are in `results/` under the names given.

### 6.1 Fact 3: yielding inside an event

Experiment `yield` (`yield.json`) has one event of an object stop a thousand times in each way with no work between, timed by the Worker that asked for it, and then work in 40 slices with a stop after each while five other events are asked of the same object.

| The event stops by | 1,000 stops | Each, over not stopping | Other events let in during the work |
|---|---|---|---|
| Does not stop | 8 ms | — | none |
| `await` of a promise that is settled | 15 ms | 7 µs | none |
| `await scheduler.wait(0)` | 24 ms | 16 µs | all 5, from slice 2 |
| `await` of `setTimeout(…, 0)` | 31 ms | 23 µs | all 5, from slice 2 |
| `await scheduler.wait(1)` | 483 ms | 475 µs | all 5, from slice 2 |
| `await storage.sync()`, nothing written | 23 ms | 15 µs | none |
| `await storage.get(…)` of a key that is not there | 17 ms | 9 µs | none |
| A row written, then `await scheduler.wait(0)` | 168 ms | 160 µs | all 5, from slice 2 |

The time of each stop is what the thousand took more than the event that does not stop, whose 8 ms are the call itself. These are of one run, on a clock of whole milliseconds: they give the order of each, not its figure.

- **`scheduler.wait(0)` is the cheapest stop that lets other events in**, at about 16 µs. `setTimeout` does the same for a little more.
- **Waiting for a promise, for the storage, or for `sync()` with nothing to write lets nobody in.** An event that only does these keeps the object to itself however long it runs.
- **A stop after a write costs ten times as much** (160 µs): the write is committed there (§5.3).
- `wrangler dev` let other events in during `sync()`, where Cloudflare did not: what the local runtime shows of this is not to be relied on.

Against the design: a shard slice of 2,000 reductions is 30 to 65 µs in Wasm (`calibration.md` §2). A stop of 16 µs after every slice would add a quarter to a half to the time of a shard that is busy, so the adapter stops after several slices, by a count of reductions: it cannot go by the clock, which stands still while the object computes (§4).

### 6.2 Fact 3: the limit on computing time

Experiment `cpu` has an object compute for longer than the 30 seconds that are documented as the limit of one request, in slices of about a second (`cpu-*.json`). The limit is not configured in `wrangler.jsonc`; it is documented as configurable up to 5 minutes.

| The computing is done | Asked | Outcome | After |
|---|---|---|---|
| In one event, without stopping | 45 s | `Durable Object exceeded its CPU time limit and was reset.` | 33.8 s |
| In one event, with `scheduler.wait(0)` after each second | 45 s | the same | 32.6 s |
| The same, while another event is asked of the object every two seconds. Of seven, none was answered by the object that computed: the first failed with `Durable Object reset because its code was updated`, and six were answered by an object that knew of no work (§6.4) | 45 s | the same | 32.7 s |
| Each second as an event of its own, asked for by the Worker one after another | 90 slices | all 90 done | 75.5 s |
| Each second as an alarm of the object, which arms the next | 90 slices | all 90 done | 123.3 s |

So **the limit counts what one event computes**. Stopping inside the event does not begin a new count, and neither does another event that is asked for meanwhile. Work that is spread over events is not limited in sum: 75 seconds of it were done in one object.

For the adapter: an event runs slices up to a count of reductions that is safely within the limit and then ends; what is left is run by a later event. Which event that is, is for M6. An alarm armed for now is one way and was seen to work; it comes about 10 ms later (§6.3) and is billed as a row written. A call of the object to itself was not tried.

### 6.3 Fact 4: alarms

Experiment `alarm`. An alarm is armed for a time in milliseconds, and an object has one.

How late an alarm fires after the time it was armed for, each of ten armed by the one before (`alarm-late.json`):

| Armed for | Least | Median | Most |
|---|---|---|---|
| A second before now | 1006 | 1012 | 1016 |
| Now | 7 | 11 | 12 |
| 1 ms from now | 4 | 10 | 26 |
| 10 ms from now | 0 | 1 | 2 |
| 100 ms from now | 0 | 0 | 0 |
| 1 s from now | 0 | 0 | 0 |

An alarm armed for now, or for the past, fires about 10 ms after it was armed (the row of a second before now is that second and the same 10 ms). One armed for 10 ms or more from now is on time to within 2 ms.

| Question | Found | Result |
|---|---|---|
| Armed for now again and again: each alarm arms the next | 200 of 200 fired, in 2926 ms from the first to the last: one every 14.7 ms. Late by 7 ms at least, 12 in the middle, 76 at most; none was a retry | `alarm-chain.json` |
| Armed for 2 s from now and then, in the same event, for 0.2 s | Fired once, 0 ms after the second time; no alarm is armed afterwards. The second arming replaces the first | `alarm-twice.json` |
| Armed for 2 s from now, and the object ended at once | Fired, 13 ms late, in an object whose memory was new | `alarm-lost.json` |
| Armed for 150 s from now, and nothing asked of the object meanwhile | Fired, 0 ms late, in an object whose memory was new: the object had been dropped from memory while it waited, and its alarm brought it back | `alarm-idle.json` |

What follows for the `due` rows of a shard (contract 06 §5.7):

- **An alarm outlives the object's memory**, and it is what brings a shard back that has timers and nothing else to do. The adapter arms it for the earliest row of `due`, and arms it again when that changes: there is one alarm, and a new arming replaces the old.
- **About 10 ms is the least an alarm takes.** A timeout shorter than that, in a shard that is in memory, is met by the shard's own run and not by an alarm. Alarms that follow each other take about 15 ms each: an alarm is not a way to run slice after slice at speed.
- **An object that nothing is asked of is dropped from memory within 150 seconds.** When exactly was not measured. The shard's memory is then built again from its store, which is the recovery of contract 06 §7.
- Each arming is billed as a row written (documented, §5.2).

### 6.4 Not expected: an object that computes is moved, once

The run with other events in §6.2 answered them from an object that knew nothing of the work. Experiment `busy` looks at that. It marks the memory its code is loaded in (another mark is another isolate), has one event compute in slices of about 9 ms with a stop after each, and asks the object who it is every 250 ms meanwhile (`busy-*.json`). The same version of the Worker was in every memory, and nothing was deployed for minutes before.

| The object | Found | Result |
|---|---|---|
| Computes in one event for 3.5 s, `scheduler.wait(0)` after each slice | Other events are answered by the memory that computes until 0.8 s, and from 1.3 s on by **another memory**, which knows of no work. The first goes on and finishes all its slices | `busy-one-event.json` |
| The same, with 10 ms of waiting after each slice of 9 ms | The same, later: the first memory answers until 1.6 s, the other from 2.0 s | `busy-half.json` |
| Waits 100 ms thirty times and computes nothing | One memory throughout | `busy-waiting.json` |
| Computes as in the first row, and writes a row after each slice | Ended after 1.06 s with `Durable Object reset because its code was updated`, where the other memory began to answer | `busy-writing.json` |
| Computes as in the first row and writes nothing; the other events write a row each | Both memories wrote: the first while it answered, the second afterwards. The first finished its slices | `busy-others-write.json` |
| Computes in 300 events of about 20 ms, one after another | One change of memory, at the 47th event, after 1.6 s; none in the 6.5 s after it | `busy-events-short.json` |
| Computes in 120 events of about 0.45 s | One change, at the 3rd event; none in the 54 s after it | `busy-events-long.json` |
| Computes for 0.2 s to 0.9 s in one event first, then in events of about 25 ms | One change, later the less was computed first: after 1.4 s to 1.5 s spent in those events in all, each time | `busy-warm-300.json` to `busy-warm-1200.json` |
| Computes for 1.4 s in one event first, then in 150 events | No change: the first of the events is in another memory already | `busy-warm-2000.json` |
| Computes in 150 events, is left alone for 200 s, or 270 s, and computes in 150 again | One change in the first 150. After the rest the object was built anew, in the memory it was in before, and that did not change in the 3.5 s the events took | `busy-idle-200.json`, `busy-idle-270.json` |
| Computes in 200 events, is ended (`abort`), and does so twice more | One change in the first 200. After each end the object is in the same memory as before it, and that does not change | `busy-started-again.json` |

What this shows:

- **About 1.4 s of computing after an object is first used, it is started again in another isolate, once.** It is the computing that counts, not the time: an object that only waits is left where it is, and one that computes half the time is moved after twice as long. It does not matter whether that is one event or fifty. Afterwards the object stays, for as long as was watched (54 s of events that compute).
- **What the object had in memory is gone with the move.** If an event is running at that moment it goes on in the old isolate, while events that arrive are run by the new one, with a memory that is new: for a while there are two.
- **The old one cannot write.** Its next write ends it, with a message that speaks of code that was updated, though no code was. So the database has one writer at every moment; what the old event computed after the move is lost.
- Why the platform does this was not found out, and it is not in what Cloudflare documents of Durable Objects as far as was read. It may be that an object begins in an isolate it shares and is given its own once it is seen to compute; that is a guess.
- **An object that was dropped for being idle is not moved again**, as far as was watched: after 200 s and after 270 s without an event it was built anew in the isolate it had been moved to, and stayed. Whether that holds after hours, when that isolate may be gone too, was not measured: one run of the Worker cannot wait that long, and it was left open. An object that is replaced at a deploy is built in another isolate (§9.2).
- **The move comes after about 1.4 s spent in events that compute, whatever events they are**. That is the time the Worker saw pass over them, which has the calls between Worker and object in it: what was computed is somewhat less, and how much less was not measured. An object that computes that long before it takes work has it behind it.

For the shard this is a loss of memory like any other (contract 06 §7): the store is what counts, and a shard that is moved recovers from it. Three things follow for the adapter of M6 (specification §12.5):

1. **A shard loses its memory about 1.4 s of computing after it first runs.** Volatile actors that were spawned by then are lost with it, as at any eviction. An adapter can get this behind it before it takes work, by computing for about 1.5 s when the object is made, once in the object's life as far as was measured.
2. **An event must not rely on being the only one alive.** What an event does after the object was moved is done by an object that can no longer write: the adapter learns of it at its next write, which fails, and must then stop as contract 06 §9.1 says.
3. **Short events do not avoid it**, so it is no reason for one length of event or another.

## 7. Between objects (issue #108)

Measured on Cloudflare on 19 December 2026, compatibility date 2026-12-01. In these experiments the object of the run calls a second object of the same class, which keeps what it is told in its memory and writes nothing. The two were never in one isolate.

### 7.1 Fact 5: a call waits for the writes before it

Experiment `gate`, in two parts.

**The time of a call** (`gate-time.json`). The object writes, calls the other at once and waits for the answer, 200 times:

| Before the call | 200 calls took |
|---|---|
| Nothing | 459 ms |
| A row written with SQL | 705 ms |
| A value put with the key-value interface | 729 ms |
| The same, with `allowUnconfirmed` | 478 ms |
| A row written, and `sync()` awaited before the call | 441 ms, after 332 ms for the 200 `sync()` |

A call after a write takes about 1.2 ms longer than one after none, which is near the 1.7 ms a write took to be durable. A write that is said not to need confirming costs the call nothing, and neither does one that is durable already.

**An object that ends after the call** (`gate-leave.json`, `gate-leave-no-write.json`). The object writes a row, calls the other with the row's number without waiting for the answer, waits for a time and ends itself (`abort`). Afterwards the rows and the calls are counted, 20 for each time:

| Between call and end | With the write | Without a write |
|---|---|---|
| Nothing | No row, no call | Call arrived once of 20 |
| `scheduler.wait(0)` | Row, no call | Call arrived 7 times of 20 |
| A wait of 1, 5 or 20 ms | Row, no call | Call arrived every time |
| A wait of 100 ms | Row and call | Call arrived every time |
| The answer to the call | Row and call | Call arrived every time |

What this shows:

- **The output gate holds a call to another object as it holds a response.** A call that nothing holds arrives within a millisecond; the same call after a write had not arrived 20 ms later. In no run did a call arrive whose row was lost.
- **So the second case of contract 06 §2.3 holds for the adapter**: what leaves the object after a write cannot be seen outside before the write is durable. The adapter need not await `sync()` before it sends a message to another shard.
- **An object that ends takes its held calls with it.** That is what the contract asks: a failure before the write is durable loses what was to leave too. But it also loses calls whose write was kept (the rows of the middle lines): a message that was sent and not yet let out is gone with the object, though the turn that sent it is durable. This is why the design keeps what a shard sends to another in its `outbox` until it is acknowledged, and sends it again after a recovery (specification §8.4, §10.2): M7 must not take a call that was made for a call that arrived.
- The held call was let out later here than in the first part: after more than 20 ms, where a call that was awaited cost 1.2 ms more. Why was not found out. It may be that a write is confirmed sooner when the object waits for something that depends on it.
- A write that is followed by `abort` with nothing awaited between is lost, and one that is followed by any wait is kept.

### 7.2 Fact 6: the order of calls

Experiment `order`: 500 calls, numbered, made without waiting for one another; the object that takes them says how many arrived after one with a greater number (`order-*.json`).

| From | Through | Arrived out of order | Answered out of order |
|---|---|---|---|
| An object | One stub | 0 | 0 |
| An object | One stub, every second call 64 KiB larger | 0 | 0 |
| An object, to one made far away (a location hint) | One stub | 0 | 0 |
| An object | A stub for each call | 159 | 238 |
| An object, to one made far away | A stub for each call | 62 | 74 |
| The Worker | A stub for each call | 130 | not counted |
| The Worker, every second call larger | A stub for each call | 173 | not counted |

- **Calls through one stub arrive in the order they were made**, whatever their sizes and however far the other object is. Their answers came back in that order too, from an object that answers each call without waiting for anything; one that waits in a call can answer a later one first.
- **Calls through different stubs of the same object arrive in any order.** A stub is one ordered way to the object, and two stubs are two ways.
- So a shard that sends to another keeps one stub for it and sends everything through that; the order then holds for as long as that stub does. The sequence numbers of a shard channel (specification §10.2) are still needed for what a stub that broke leaves open, and for what is sent again. A gateway that needs the order of what it sends to a shard does the same.
- **A stub that is held does not keep the other object in memory.** Experiment `stub` has an object hold a stub of another for 200 s and ask nothing through it, in an event that keeps the holder itself in memory: the other was dropped and built again meanwhile, as it was when no stub was held, and the call through the old stub was answered by the new one (`stub-held.json`, `stub-not-held.json`). So one stub for each peer costs the peer no time that is billed.
- 500 calls through one stub were answered in 0.19 s to an object near and 1.00 s to one far away, from the first call made to the last answer. A stub for each call to the far one took 22.7 s: making a stub is cheap, the first call through it is not.

### 7.3 Fact 7: the largest call

Experiment `payload` has a text carried, of which each character is a byte when it is sent, and finds the largest that is carried by halving, to within a kibibyte (`payload-*.json`).

| The text is | Largest carried | Smallest refused |
|---|---|---|
| The argument of a call from one object to another | 33,553,776 bytes | 33,554,528 bytes |
| The answer to such a call | the same | the same |
| The argument of a call from the Worker to an object | the same | the same |

- **A call or its answer may be 32 MiB when it is serialized** (33,554,432 bytes). What goes around the text is 35 bytes: the largest that was carried was 33,553,811 bytes with it, and the smallest that was refused 33,554,563. The limit is the documented one.
- The failure is an error at the caller, `Serialized RPC arguments or return values are limited to 32MiB, but the size of this value was: 33554563 bytes.` Neither object is ended by it: each was the object it had been before a call that was refused, in the memory it had been in.
- The largest row is less than that (§5.1). What M7 must bound is how much it puts into one call when it sends several messages together.

## 8. The runtime in an isolate (issue #109)

Measured on Cloudflare on 19 December 2026, compatibility date 2026-12-01.

The runtime the Worker loads is the example `isolate` of `ravm-std`, built with the profile `wasm-release` for `wasm32-unknown-unknown` (`npm run runtime`). It holds what a shard needs: the decoder and the validator of `ravm-format`, `ravm-core` with a shard over the store in memory, and the modules of `ravm-std`. The assembler is not in it, nor anything that is there for tests, nor the glue of an adapter, which does not exist yet. It imports nothing and exports its memory and `main`; no `wasm-opt` was run over it.

### 8.1 Fact 2: the size of the runtime, and what a bundle may weigh

Experiment `runtime` (`runtime.json`), at `ravm-v0.5.0`:

| | |
|---|---|
| The runtime | 562,441 bytes |
| Compressed with gzip | 192,401 bytes |
| Compressed with brotli | 142,782 bytes |
| The whole experiments Worker with it, as `wrangler` uploads it | 864 KiB, 228 KiB with gzip |
| Memory of an instance after it has loaded the library and run a shard | 2.5 MiB |
| The first instance in an isolate, with the call that asks for it | 58 ms |
| An instance made, the library loaded, a shard activated, a list of 10,000 reversed | 8.0 ms, as the mean of 50 |

`scripts/bundle.mjs` uploads a Worker of its own that holds so many mebibytes of bytes that cannot be compressed, and deletes it again (`bundle.json`). This is the one fact that cannot be asked of the experiments Worker.

| The bundle | |
|---|---|
| 3.5, 10.5, 32, 56 and 63 MiB | Taken |
| 64 MiB | `Your Worker failed validation because it exceeded size limits.` |

The runtime with its boundary is the module of `ravm-cf` (contract 07, issue #125), built in the same way. It is not measured on Cloudflare yet; its size is that of the file, at the commit that added it:

| The module of `ravm-cf` | |
|---|---|
| As it is | 576,108 bytes |
| Compressed with gzip | 197,194 bytes |
| Compressed with brotli | 149,749 bytes |

The exports, the two buffers, the layouts of the calls, the store behind the imports with the open transaction in memory, and the conformance checks of a store add 13,667 bytes to the example `isolate`, which has the store in memory in their place. `crates/ravm-cf/tests/module.rs` fails when the module is larger than 840,000 bytes; the bound is raised by hand, with the reason. It was 800,000 until the actors that wait for a module and the releases that are taken away (contract 07 §3.10), with which the module is 802,780 bytes. It was 720,000 until the host calls of M8: the module was 676,031 bytes with the immediate ones (228,752 compressed) 743,809 with the requests of the asynchronous ones (contract 09 §3.4), the checks of their arguments and their rows, and is 769,444 with the calls of the boundary for host calls (contract 09 §9; 258,582 compressed as a release measures it, for which the bound of a release was raised from 250,000 to 300,000). With the releases of M8 (specification §11: a shard's modules by their identities, the binding of an actor, and the two calls of the boundary) it is 788,641. It was 640,000 until the channels of M7: the module was 609,199 bytes with messages between shards 646,982 with links, monitors and exits between them, 654,246 with the limits of a channel, and is 668,394 with the calls of the boundary for channels (227,079 compressed, of the 250,000 a release allows). The experiments Worker goes on loading the example `isolate`.

- **The runtime is 188 KiB compressed**, a fifth of the megabyte the specification aims at (§3), and 549 KiB as it is.
- **A bundle may be 64 MiB as it is, and its compressed size is not counted.** The bytes that were uploaded do not compress, and 63 MiB of them were taken. This is what Cloudflare documents now (Workers limits, as read on 19 December 2026: 64 MiB uncompressed on every plan, and no limit on the compressed size); the 3 MB and 10 MB compressed of specification §3 are no longer there.
- So the size of the runtime is no constraint. What the adapter adds, and what code a deployment loads, have room.
- An instance is cheap to make: a shard that is activated pays milliseconds for its runtime, not the second a Worker has to start in.

### 8.2 Fact 9: memory near the limit

Experiment `memory` has an object take memory in steps and write down durably how far it is after each (`memory-*.json`). `wasm` grows the memory of a Wasm instance and writes to it, `heap` makes arrays of bytes, and `program` runs a program in Wasm that asks its allocator for a mebibyte at a time, as the runtime would, in one go.

| The object | Found |
|---|---|
| Takes Wasm memory, 8 MiB at a time | `Durable Object's isolate exceeded its memory limit and was reset.` after 192 MiB were written down |
| Takes arrays of bytes, 8 MiB at a time | The same, after 192 MiB |
| The same, 1 MiB at a time | The same, after 197 MiB |
| Takes 180 MiB, of either kind, and holds them for 30 s | Nothing: it had them all that time |
| Runs the program | The program was given 253 MiB, was then refused, and ended as it should; the object wrote that down, and was reset afterwards with the same message |

What this shows:

- **The limit was near 192 MiB here, not at 128.** An object held 180 MiB for half a minute. The documents say 128 MB for an isolate, and that an isolate above it is replaced once the requests in it have ended; that is what a design may count on, and what is above it is not promised.
- **Wasm memory and the heap of JavaScript count the same**, and together.
- **Nothing is refused.** No allocation fails at the limit and no error can be caught: the object is ended, with everything in its memory. The event that was running fails at its caller with the message above. The program in Wasm was refused only at 256 MiB, long after the isolate was doomed, so the runtime's own handling of an allocation that fails is never reached.
- **The limit is looked at when the event waits, not while it runs.** The program took 253 MiB in one go and was let finish, and even wrote a row afterwards.
- **What is left is the store.** Everything written before the reset was there, the object was built again in another isolate on the next call, and that call was answered. For a shard it is a loss of memory like any other (contract 06 §7).
- **The object can see it coming, and must.** The size of its Wasm memory is there to read at any time (`memory.buffer.byteLength`); how much the isolate has in all is not. So the shard's own budget (specification §7.6) is the only guard: it must refuse before the platform ends it, and it can, since it knows what it holds. Wasm memory does not shrink, so a shard that came near the limit once stays there until it is built again.

### 8.3 Fact 12: one isolate for each object, nearly always

Experiment `isolate` has objects of the class take memory one after another, and asks them all afterwards which memory they are in and what they still hold (`isolate-*.json`).

| The objects | Found |
|---|---|
| 32, each with 1 MiB | 30 isolates: twice two of the objects were in one, each of the others in one of its own |
| 8, each with 100 MiB, 800 MiB in all | 8 isolates. Every object still held its 100 MiB at the end |
| 8, each after two seconds of computing | 8 isolates. Each object was in another memory than it began in and had lost what it held (§6.4) |

- **Objects of one class are mostly not in one isolate.** Eight of them held 800 MiB together, six times what one isolate may. So a shard has, as a rule, the memory of an isolate to itself.
- **But they can be**: of 32, twice two shared one. What two objects in one isolate may hold together was not measured, since it could not be brought about on purpose; the message of §8.2 speaks of the isolate's limit, so it is to be taken as shared.
- **It cannot be chosen.** Nothing in the configuration of a Worker or in what an object is made with says which isolate it is in. An object that computes is moved to another (§6.4), which no object asked for either.
- So the budget of specification §7.6 stays what it is, an amount for one shard within 128 MB, and the adapter guards it by what the shard itself holds (§8.2). A shard that shares its isolate and is ended for what both hold loses its memory, as it may at any time.

## 9. Restarts and deploys (issue #110)

Measured on Cloudflare on 19 December 2026, compatibility date 2026-12-01.

### 9.1 Fact 8: an object that ends itself

Experiment `restart` has an object end itself with `abort` (`restart-*.json`).

| | Found |
|---|---|
| The call in which the object ends itself | Fails at its caller with what `abort` was given, after 8 ms, as long as any call took |
| The first call afterwards, of 20 | Answered every time, by an object that was built anew, after 22 ms at the median and 28 ms at most; a call to an object that is there took 8 ms |
| Where it is built | In the isolate it was in: 21 objects, one memory |
| Another event of the object that was waiting | Fails at its caller with the same message, at the moment of the `abort` |
| 100 MiB of Wasm memory that the object held, six times over | Given back each time: 600 MiB went through one isolate |
| The same, held by the code of the Worker and not by the object | Not given back: the isolate was replaced twice in the six times, with no call that failed |

What this shows:

- **An object can restart itself, cleanly and cheaply.** `abort` ends it and every event of it, the next call builds it again from its store, and that costs about 14 ms more than a call. This is how a shard that has stopped is activated again (contract 06 §9.1), and how one that has grown gives its memory back (specification §7.6).
- **It restarts the object, not the isolate.** What the code of the Worker holds outside the object stays. So the runtime's instance, and whatever else a shard has in memory, must hang on the object and on nothing that outlives it: then `abort` gives back all of it, Wasm memory too, which a Wasm instance by itself never does.
- **What was written and not yet followed by a wait is lost with it** (§7.1): the shard commits, waits for the store (`sync()`), and then ends itself.
- An alarm that is armed outlives the restart (§6.3), and so a shard that ends itself with work left arms one first.

### 9.2 Fact 10: a deploy while objects are alive

Experiment `deploy` asks eight objects which version of the Worker answers for them and what they were built as, while the Worker is deployed anew by hand. `part=watch` asks from one request that goes on; `scripts/repeat.mjs` asks with a request that is new each second, which is what a client sees (`deploy-*.json`). The times are from the first request; the deploy was begun 10 to 30 s after it.

| | Found |
|---|---|
| The Worker, as new requests reach it | The new version from one request on. In one of four deploys an old one answered once more, 1.1 s later, and the new one again 2.3 s after that |
| Objects that are asked every second | Stay as they are, the old version in the memory they were in, for **five minutes** after the Worker has changed (299 to 305 s, `deploy-new-requests-long.json`). Then all eight are replaced within 6 s: the new version, built anew, each in another isolate |
| The same objects, asked from one request that began before the deploy and went on for 110 s after it | The same answers as the new requests got in that time: the old version (`deploy-watch.json`, `deploy-new-requests.json`) |
| Objects kept busy since before a deploy, asked from one request that began 50 s after it | Replaced at the moment the new requests saw it too (`deploy-watch-long.json`) |
| An event of an object that goes on over that moment, and writes a row every half second | Fails at its caller with `Durable Object reset because its code was updated.` The 494 rows it had written were there |
| An event that goes on over that moment and touches nothing of the store until it is done | **Goes on**, for the 32 s it had left, in the old version and the old isolate, while the calls of that time were answered by the new object. The row it wrote at its end was refused, with the same message, as an error it could catch (`deploy-watch-an-event-that-does-not-write.json`) |
| Calls to the objects in all that time | None failed |
| Objects that end themselves 47 s after the deploy | The new version at once, in another isolate |
| Objects that nothing is asked of for 47 s over the deploy | The new version at the next call, in another isolate |

What this shows:

- **Two versions run at the same time, for five minutes.** After a deploy the Worker is new within seconds and every object that is busy is old for five minutes more: a gateway of the new version calls shards of the old one, and a shard that was replaced early (it was idle, or ended itself) exchanges messages with shards that were not. A release of the runtime must therefore read what the release before it writes into a call, and the release before it must not be broken by what the new one sends. This is the rule `engineering_setup.md` §7 needs.
- **The store of an object has one version at a time.** The object is replaced whole, in another isolate, and from then on calls are answered by the new one. An event of the old one that writes is ended at that moment. One that does not touch the store goes on: for half a minute here the old code and the new ran for the same object, each in its isolate, as §6.4 found of an object that was moved. The old one cannot write: the store refuses it. The new code must read every row the old one wrote, which the `format` row of contract 06 §5.1 is for.
- **A replacement is a loss of memory with a message of its own.** An event that is running fails at its next write; what was committed is kept. An adapter learns of its replacement there, and must stop then and let nothing more out (contract 06 §9.1): what it computes after that moment is the work of an object that no longer is one. For the shard it is the recovery of contract 06 §7, and volatile actors are lost in it, at every deploy, at most five minutes after it.
- **An object can mostly take the new version when it chooses**, by ending itself (not always: §21.2 has two objects that were ended 42 times in a minute after a deploy, of which at least one came back as the old version each time). A shard could so pick a quiet moment within the five minutes. Whether that is worth building is for M6.
- In that last run the objects were built anew a second time, 47 s later and in the same isolate, after another 47 s in which nothing was asked of them. That was within a minute and a half of a deploy and may be its doing: it says nothing of when an object that is idle is dropped otherwise, for which §6.3 stands (within 150 s).

### 9.3 Two versions on purpose

A deploy can give two versions each a share (`wrangler versions upload`, then `wrangler versions deploy A@50% B@50%`). Sixteen objects were asked every second over such a deploy (`deploy-two-versions.json`).

| | Found |
|---|---|
| The Worker, as new requests reach it | One version or the other from request to request, 166 changes in 362 requests, for as long as the two shared |
| The objects, for five minutes (298 s) | The version they had |
| The objects, at that moment | All sixteen built anew at once. Seven were the new version from then on, each in another isolate; nine the old one, in the isolate they had been in |
| An object, in the 100 s after that | The same version at every request |

- **An object has one version, whatever the request that reaches it**: which one was settled for each object when the shares changed, and stayed so while it was watched, and requests of either version of the Worker are answered by it. So with two versions that share, every pairing occurs and lasts: a gateway of either with a shard of either, and shards of both with each other.
- **Every object is built anew when the shares change**, also those that keep their version. A deploy of this kind costs each shard its memory once, like any other.
- It is a way to try a release of the runtime on a part of the shards. What it asks is what §9.2 asks already, for longer: two releases that read each other's messages and rows.

## 10. The facts

The numbers are those of specification §18.

| Fact | | Issue | Result |
|---|---|---|---|
| 1 | Row and blob size limit of SQLite in a Durable Object | #106 | 8 MiB for a whole row (§5.1) |
| 2 | Bundle size limit, and the compressed size of the runtime | #109 | 64 MiB as it is, compressed size not counted; the runtime is 549 KiB, 188 KiB with gzip (§8.1) |
| 3 | The cheapest yield inside an event, and how CPU limits count across it | #107 | `scheduler.wait(0)`; the limit counts one event, whatever stops in it (§6.1, §6.2). An object is moved to another isolate once, after about 1.4 s of computing (§6.4) |
| 4 | Alarms: resolution, smallest delay, armed for "now" repeatedly | #107 | Milliseconds; about 10 ms at least; one every 15 ms; they outlive the object's memory (§6.3) |
| 5 | Whether output gates hold a call between objects until writes are durable | #108 | Yes, as it holds a response; an object that ends takes held calls with it (§7.1) |
| 6 | Order of concurrent calls between two objects | #108 | The order of sending through one stub; any order through several (§7.2) |
| 7 | Largest payload of a call | #108 | 32 MiB serialized, for a call and for its answer; an error at the caller (§7.3) |
| 8 | Whether an object can restart its own isolate, and the cost | #110 | Its object, yes, with `abort`, for about 14 ms; not its isolate (§9.1) |
| 9 | Wasm memory near 128 MB | #109 | The isolate is reset, near 192 MiB here; nothing is refused, and the store is what is left (§8.2) |
| 10 | How a deploy rolls over live objects; two versions at once | #110 | The Worker within seconds, busy objects five minutes later, each replaced whole; two versions meanwhile, and old code that cannot write may run on (§9.2, §9.3) |
| 11 | What is billed for a commit | #106 | Rows written and read; four written for a durable turn, whatever it holds, and two through the store that keeps the open transaction in memory (§5.2), which is what a shard in a Durable Object writes (§12.2) |
| 12 | Whether several shards share one isolate and its memory | #109 | Mostly an isolate each, sometimes shared; it cannot be chosen (§8.3) |

## 11. What was decided from the results (issue #111)

M6a ends when every fact is written back and what the results change in the design is agreed (specification §15). No result contradicts a decision of the specification (its §2). These were open, and are decided:

| Question | Decision | Why |
|---|---|---|
| How the adapter keeps a transaction open over several events (§5.3) | **Its writes are kept in memory** and given to the database at the commit, in one `transactionSync`. Issue #120: `ravm_core::pending` | It is the one way that needs nothing of the platform beyond what was seen. Letting no other event in is against what a shard yields for (§6.1), and what restoring a bookmark costs is not known |
| The two rows of a durable turn that are written for nothing (§5.2) | They go with the same store: of a row that is put and deleted within one transaction the put does not reach the database, and its delete, which is still given, is not billed when no row is there. A durable turn writes two rows (§5.2). The clock is still one of them: it is written once for a commit | Nothing of the shard changes for it, and the rows of the three stores stay the same |
| Whether a durable turn writes only what it built (issue #103) before the adapter is built | **No.** The adapter is built first, and #103 is taken up when M6 has measured a shard that runs in a Durable Object. Its first step is thought over before then: a row for each slot writes more rows | It saves no row, and rows are what is billed (§5.2). What it saves is the time the VM takes to write and build again what an actor holds, 577 µs in Wasm for a map of 1,000 records (`calibration.md` §11), which is less than the 2 to 3 ms a commit waits (§5.4). Many turns in one transaction gain more, and are there already |
| What `ravm-cf` shares with `ravm-host` | **What is in `ravm-core`, and nothing else**: the trait of the store, the conformance checks, and the store that keeps the open transaction in memory. `ravm-cf` does not depend on `ravm-host`, and no crate is added between them | `ravm-host` is native only (`rusqlite`, files, a clock). What the two would have in common beyond the core is the name of a table and a few statements, which contract 06 §2.4 fixes; and the loops that run a shard differ, one sleeps and the other returns and is woken by an alarm |
| The size of a chunk, now that a row takes 8 MiB (§5.1) | **1 MiB, as it is.** The limits of contract 02 §6.2, contract 03 §4 and contract 06 are confirmed | A larger chunk would save a row only for an actor that holds more than 1 MiB, and the three stores would no longer hold the same rows without a change of the stored form |
| The memory budget of a shard (§8.2, §8.3) | **Within 128 MB, as it is** (specification §7.6), guarded by the shard from the size of its own Wasm memory | What is above 128 MB is not promised, the platform refuses nothing before it resets, and what else is in the isolate cannot be seen |
| A shard whose memory has grown and does not shrink | **It ends its object with `abort`** when it is settled (§9.1), and the adapter keeps the Wasm instance in the object. When that is worth it is set in M9 | It costs about 14 ms and a recovery, and gives the memory back |
| How often a shard recovers (§6.3, §6.4, §8.2, §9.2) | **A recovery loads no actor it does not need** (issue #121, built: contract 06 §7, §8.3). The shard keeps nothing in memory of an actor that waits, so an activation reads none of them: 77 rows for the hundred actors of §5.2, where it was 579 | A shard loses its memory once soon after it is first used, within minutes of being idle, at every deploy, and when it holds too much; a recovery that read every stored actor would cost that each time, and a shard whose actors do not fit would be reset in every recovery |
| Two versions at once (§9.2, §9.3) | **Two releases of the runtime that follow each other read each other**: what is stored, and what is sent between shards (specification §11). The version in a channel's messages is part of M7, the rule of an upgrade is contract 10 §6 (levels), its procedure part of M9 | Every deploy has both for five minutes, and a deploy in shares for as long as it is left so |

What the adapter of M6 must do for the rest is listed in specification §12.5.

## 12. The runtime in a Durable Object (issue #127)

The Worker of `cloudflare/runtime/` runs a shard: the module of `ravm-cf` (contract 07) in a Durable Object over SQLite, with the imports of the contract written by hand over the object's database (`src/store.ts`). It is another Worker than that of the experiments, with its own token.

### 12.1 How to run it

What is needed is what §3 names. Then:

```
cd cloudflare/runtime
npm ci
npm run check                                   # the module of ravm-cf, and types
npx wrangler r2 bucket create ravm-modules      # once: the modules (§16)
export RUNTIME_TOKEN=$(openssl rand -hex 32)    # kept in the shell, for `.runtime.env` below
npm run release -- NAME                         # prints the address (§24: the registry's database and its migrations first)
```

Keep the address and the token in `cloudflare/runtime/.runtime.env`, which git ignores, as `RUNTIME_URL=…` and `RUNTIME_TOKEN=…`. Then:

```
set -a; . ./.runtime.env; set +a
npm run replay -- --check                       # the checks of a store, and the durable counter
npm run replay -- --check --save                # and keeps the result
npm run moved -- --save                         # an object that is moved while its shard computes
```

A Worker without the secret answers nobody. `npx wrangler dev` runs it on the local machine, with `RUNTIME_TOKEN=…` in `.dev.vars`: the answers and the rows are the same there, and what is counted and timed there says nothing about Cloudflare. Each run uses a shard of its own and deletes its storage afterwards.

`replay` makes the calls a host makes to run the durable counter of `ravm-host`'s examples, as the runtime without Wasm made them over a store in memory (`cargo run -p ravm-wasmtime --example transcript`), and holds every answer, and the SHA-256 of all rows after every step, against what that runtime gave. The calls `load` and `open` are part of what is replayed, in every life of the object: the object also activates itself from what it was last opened with (§14), and the replay does not rely on that.

### 12.2 What was found

Run on 20 December 2026 with compatibility date 2026-12-01 and `wrangler` 4.176.0; the results are `cloudflare/runtime/results/replay.json` and `moved.json`. The Worker is 580 KiB as it is uploaded, 199 KiB with gzip, and starts in 2 ms as `wrangler` reports it.

- **The checks every store must pass hold in a Durable Object** (`ravm_core::conformance`, through `ravm_check_store` and the imports): 40 rows written and 33 read in 3 commits.
- **The same calls give the same bytes.** Every answer of the 33 calls, and the rows after each of the 6 steps at which they are compared, are those of the runtime without Wasm over a store in memory (contract 07 §5).
- **A durable turn writes two rows and reads none**, in one commit: the continuation and the shard's clock, as §5.2 found with the writes replayed. The three turns before the object is ended and the one after it cost the same.
- **The first activation writes 170 rows** (47 more since issue #209, as every activation reads 47 more: the atoms of contract 09 §11; the numbers here are as they were measured) in one commit and reads 2: the atoms of the standard library and of the module, once for a shard. Spawning the counter and running it to its first receive writes 13 and reads 4.
- **An object that is ended with `abort` goes on at its last commit.** The next instance opens as incarnation 2, recovering; the counter is found under its name with the same serial, and takes the next message. That activation writes 5 rows in 2 commits and reads 177, nearly all of them the atoms; the first message to the counter then reads 6 rows, the actor that was not in memory, and `whereis` one.
- **The instance is 1,245,184 bytes of Wasm memory** with the counter loaded, and the database 32,768 bytes.

**A write that is refused** (`moved.json`). A durable actor that never ends its turn computes, slice after slice with `scheduler.wait(0)` between them, until its turn is ended at 150,000,000 reductions and the shard commits. Other requests are sent to the object every 250 ms meanwhile. The object was moved, as in §6.4: the request sent 1.2 s after the start was the first that another instance answered, one that knew of no shard (`bad_state`), and two before it had been answered by the shard. The old instance computed on for 3.2 s in all, and its commit was then refused by the database with "Durable Object reset because its code was updated." The adapter did what specification §12.5 asks: the import answered −2, the slice returned `stopped`, the instance was dropped, and what had been committed before was taken and nothing else. The rows afterwards were those of the last commit that was accepted, and the next activation opened as incarnation 2, recovering, with the actor runnable again.

Three runs before it went the same way, with the move after 1.1 to 1.2 s. It says that the path is taken and ends as it should, and not how often an object is moved.

### 12.3 What is not there yet

- The modules and the parameters of a shard come from its caller, who activates it first; a later life activates itself from what it was given (§14). A module may also come from R2 by its identity (§16); which module a name means is a release's, which comes with M8.
- The shard is not warmed up before it takes work (§6.4). It is correct without that, since a move is a loss of memory like any other, and computing for 1.5 s first would rely on what Cloudflare does not document and delay the first request of every new shard by as much. The cost is that a new shard may lose what is volatile once, early in its life.

## 13. The pump (issue #128)

What keeps a shard running in its object (specification §9.5) is in `src/shard.ts` of the runtime Worker: one loop of shard slices for an object, whatever number of events wait for it.

- **A slice** is `ravm_advance` with the time, `ravm_run`, and `ravm_take`: what the shard committed is told to whoever waits for it, and nothing else is (contract 07 §3.6, §6.2). Then `scheduler.wait(0)`, which lets other events in (§6.1).
- **An event that arrives while the loop runs** gives its input between two slices, with the time before it, and waits. It starts no second loop.
- **An input is answered when its transaction is committed.** If nothing is runnable and the input is still open, the loop asks for the commit (`ravm_persist`). The gate of the object holds the answer until the commit is durable (§7.1), so the loop waits for no `sync()`.
- **The loop ends when nothing is runnable.** It also ends, with an alarm armed for now that goes on, when no event waits for anything of the shard, and after 4,000 slices or 10 s by the clock, since the limit on computing counts one event (§6.2).
- **An instance that fails is dropped**, and every event that waits fails with the reason: a write that was refused, `stopped`, or a trap (contract 07 §6.4).

Until the gateway is there, a request is an actor spawned from outside, answered with how it ended (`POST /shard/NAME/request`): the answer leaves when the transaction the actor ended in is committed.

### 13.1 How to run it

With what §12.1 names:

```
npm run pump -- --save                          # a request beside a busy actor; an object ended at every step of a request
npm run sim -- --save                           # logs of the simulation, replayed in an object
npm run sim -- 100 50                           # the seeds 100 to 149
```

`pump` and `sim` take their inputs from `cargo run --release -p ravm-wasmtime --example transcript` (`-- pump`, `-- sim durable SEED`, `-- sim crashing SEED`). For `sim` that is every call a host of the boundary makes to replay a log of the simulation (`ravm-wasmtime`'s `tests/common/mod.rs`), with what the runtime without Wasm answered and, after every step, how many rows its imports were asked for, how many transactions they were given and a digest of those transactions. The object makes the same calls (`POST /shard/NAME/script`, the calls of one instance as one request) and is ended where the log loses its instance. The loop above does not run them: the calls are those of the log and no others.

### 13.2 What was found

Run on 20 December 2026 with compatibility date 2026-12-01 and `wrangler` 4.176.0; the results are `cloudflare/runtime/results/pump.json`, `sim.json` and `moved.json`.

- **A request is answered in the slice it arrives in, also beside an actor that never ends its turn** (`pump.json`, `busy`). Thirty requests that ask the durable counter for its count, each an actor that sends to it and ends with the reply, were answered after one shard slice each: with nothing else runnable, and beside a volatile actor that computes without end. At the caller the median was 42.6 ms without the busy actor and 47.9 ms beside it; three runs before gave 38.4 and 45.5, 40.9 and 44.1, 48.9 and 52.6. A shard slice is 150,000 reductions, some 2.5 ms here (§6.2), and an actor's slice 2,000: the request and the counter have their turns among those of the busy actor. Inside the object the time cannot be taken: its clock gave the same millisecond before and after every request.
- **The object was moved while the busy actor ran**, in two of four runs (§6.4): one request failed at its caller with "Durable Object reset because its code was updated.", the next instance knew of no shard, and the script activated it again from its store and spawned the busy actor again. The counter was there with its count.
- **Nothing leaves for a transaction that was lost** (`pump.json`, `lost`). A request that adds one to the counter is one transaction of four writes. The object was ended (`abort`) before each of the four writes, before the commit, and just after the commit with nothing waited for: six places, each in an object of its own. In none was the request answered, and in all six the next instance found the count as it was before. The last of them is §9.1 again: a commit that nothing waited for is lost with the object, and no answer had left for it. With a fuse one longer the request went through, was answered, and its count was in the store.
- **The logs of the simulation give in an object what they give natively** (`sim.json`). For the seeds 0 to 19, the log with durable actors (126 to 37,071 calls, one instance) and the same log with instances that are lost and a store that fails among its events (139 to 12,371 calls, 2 to 14 instances): every answer, the counts of rows read and of transactions, the digest of the transactions given to the imports, and the rows at the end are those of the runtime without Wasm.
- **An alarm goes on with work that no event waits for.** A durable actor with a turn of 30,000,000 reductions (some 200 slices) was spawned and nothing more was asked of the shard: the spawn was answered after 146 ms at the caller, and the rows of the commit that ends the turn were there when they were next looked for, 735 ms after the start. One run, and not kept as a result.
- **The clock of an event hardly moves while it computes.** The event that waited for the shard of `moved.json` saw 899 slices in 403 ms by the object's clock, while 3.4 s passed at its caller. So the bound that ends a long event is the count of slices; the 10 s by the clock are met only by an event that waits.
- **A write that is refused ends the loop as it ended the call of §12.2** (`moved.json`, now run by the loop): the object was moved, the commit of the old instance was refused, the instance was dropped and the event that waited was told why. The first request that another instance answered was sent 2.4 s after the start this time, after six that the shard had answered.

The Worker is 592 KiB as it is uploaded, 202 KiB with gzip.

### 13.3 What is not there yet

- The alarm for the timers of a shard, and the activation of a shard that an alarm or an input finds out of memory, are §14.
- The request of the door is a spawn. What a request from outside is, and how its answer is addressed, comes with the gateway.

## 14. Alarm timers (issue #129)

The time of a shard in its object (specification §9.6) is in `src/shard.ts` too:

- **The one alarm** is armed when no actor is runnable, for the first timeout of the shard (`ravm_next_timer`, which is the earliest row of `due` when the shard has not loaded it), and disarmed without one. After a commit that leaves an actor runnable, and when an event ends with one, it is armed for now. It is armed again only when that changes, since each arming is billed as a row written (§6.3).
- **Before the news.** The arming begins before anybody is told of the commit (contract 07 §6.2), so that an object that ends right after an answer has its alarm. Whether the output gate holds the answer until the alarm is armed, as it does for a write, was not measured (specification §12.5); the test that ends an object after an answer waits for `sync()` first.
- **A timeout that is near** (15 ms or less) is waited for by the pump, with `scheduler.wait`, once: an alarm for a time that near would come some 10 ms late (§6.3). The alarm is armed all the same, for a shard that loses its memory meanwhile, and an event that arrives ends the wait.
- **An alarm carries no time.** It activates the shard if it is not in memory, and the pump tells the shard the time, which fires what is due, and goes on with what is runnable. One that finds nothing does that and no more, and arms nothing. An alarm whose shard cannot be activated, or is dropped before the alarm is through, fails, and the platform rings it again.
- **The object activates itself** from what it was last opened with: the input of `ravm_open` and the modules loaded before it or into the shard that runs (§16), which the adapter keeps in a table of its own (`h_activation`, contract 07 §6.3), written in the transaction that opens the shard. An input, a `settle` or an alarm that finds no shard in memory activates it from there, and so does one that finds an instance that was never opened; an object that was never opened has no shard. A module given from R2 is kept there with the others (§16).

### 14.1 How to run it

With what §12.1 names:

```
npm run timers -- --save                        # timeouts in memory and out of it, a minute out of memory, and an alarm that finds nothing
npm run timers -- far                           # one part: near, far, minute or stale
```

The inputs come from `cargo run --release -p ravm-wasmtime --example transcript -- timers`: the durable counter, a request `wait/1` that ends with `timeout` after the milliseconds it is given, and `later/1`, which starts a durable actor that adds one to the counter after the milliseconds of its list. What an alarm found and did is kept by the object in its memory, for a test (`POST /shard/NAME/watch`): when it fired, the first timeout before the shard was told the time, whether it had to activate the shard, and what it armed. `POST /shard/NAME/give/spawn?end` ends the object as soon as the input is committed, and `POST /shard/NAME/ring?in=` arms the alarm by hand.

### 14.2 What was found

Run on 20 December 2026 with compatibility date 2026-12-01 and `wrangler` 4.176.0; the result is `cloudflare/runtime/results/timers.json`. The Worker is 599 KiB as it is uploaded, 204 KiB with gzip.

**In memory** (`near`): five requests for each timeout, each an actor that waits for that long and ends with `timeout`, answered when it ended.

| Asked, ms | 1 | 2 | 5 | 10 | 20 | 50 | 100 | 200 | 500 | 1000 |
|---|---|---|---|---|---|---|---|---|---|---|
| In the object, median | 1 | 2 | 5 | 10 | 20 | 50 | 100 | 200 | 500 | 1000 |
| Late, most | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| At the caller, median | 50 | 49 | 74 | 53 | 58 | 89 | 142 | 241 | 542 | 1040 |

Every request ended with `timeout`, none before its time, in two slices of the shard. Those of 15 ms or less are the pump's own wait, and the rest alarms that fired in the same memory: the 10 ms that §6.3 found an alarm armed for now to take are not seen here, since an alarm for 20 ms or more from now is on time. Five runs before gave the same, late by 1 ms at most.

**Out of memory** (`far`): for each timeout, `later` was started and the object ended as soon as that was committed, and the alarm was left to bring the shard back.

| Asked, ms | 1 | 2 | 5 | 10 | 20 | 50 | 100 | 200 | 500 | 1000 |
|---|---|---|---|---|---|---|---|---|---|---|
| Fired in | not seen | | | the next life | | | | | | |
| Late, ms | – | – | – | 2325 | 203 | 213 | 127 | 52 | 0 | 0 |
| Seen at the caller, ms | – | – | – | 2374 | 353 | 381 | 359 | 378 | 604 | 1102 |

- **An alarm brings the shard back.** For 20 ms and more it fired in a memory that was new, activated the shard from its store and the table of its activation, and the timeout fired: the counter counted one more, and no alarm was armed afterwards. The next life of an object begins some 0.3 s after the last ended, so a timeout shorter than that is late by the difference, and one of 0.5 s or more is on time.
- **Where a timeout shorter than the end of the object fires was not seen.** For 1 to 5 ms the next life had no record of an alarm, and no alarm armed, before anything was asked of the shard; the count had gone up when it was next asked. That fits an alarm that came in the old memory while it ended, after `abort`, and kept its commit; it fits as well an alarm that was never armed, with the timeout fired by the activation that the count asked for. The test cannot tell the two apart, and says so: it lists those timeouts as inconclusive (`far_inconclusive`). For 10 ms the alarm fired in the next life 2.2 to 2.4 s late, which is the delay of a retry (§6.3): the likeliest reading is an alarm that began in the old memory and was cut off by its end. The seven runs before the kept one went the same way for 1 to 10 ms. These are the times of a test that ends an object on purpose: an object that is evicted after 150 s without an event has no timeout that near.
- **A minute out of memory** (`minute`). A durable actor with a timeout of 60 s was started, the object ended, and nothing asked of it for 65 s. The alarm fired 10 ms late in a new memory, activated the shard, and the counter counted one more. Five runs before were 10 to 12 ms late.
- **An alarm that finds nothing** (`stale`). The alarm was armed by hand for 2 s from then, on a shard with nothing due, and the transaction after it was lost: the object was ended at its first write. The alarm fired in the next life, activated the shard, found no timeout (−1), ran one slice in which nothing ended, and armed nothing. The count was what it was before.

The checks of §12 and §13 (`replay`, `pump`, `sim` for the seeds 0 to 9) were run again with the alarm and the activation, and give what they gave.

### 14.3 What is not there yet

- An alarm that cannot activate the shard fails, and the platform rings it again, six times at the most. A shard that fails at the same place each time needs an operator (contract 07 §6.4); nothing counts the failures yet.
- What the pump waits for in memory is bounded by 15 ms and nothing else: a shard with many timeouts that near waits once for each.

## 15. The memory of a shard (issue #130)

What guards the memory of a shard (specification §7.6) is in `ravm-core` and in `src/shard.ts`:

- **The shard counts what its actors hold**, in bytes: words at eight bytes, and messages and continuations as they encode. It is not the size of the Wasm memory, which is not the same on every platform and grows in steps the allocator chooses: a refusal that depended on it would not be the same in the simulation and in an object. The host reads the count as `held` of `ravm_status` (contract 07 §3.5).
- **Spawns and messages are refused** with `system_limit` when they would take the count past `shard_bytes`, 48 MiB by default (contract 07 §3.2, id 15). The count that admission holds leaves out the durable actors that are as their continuations have them, so dropping actors from memory changes nothing that is refused (contract 06 §8).
- **Waiting actors are dropped from memory** when the count is past seven eighths of the budget, those that have waited longest first.
- **The object ends itself to give its memory back.** When nothing is runnable and the Wasm memory is more than 32 MiB and more than twice what it was when the shard was opened and what the shard holds now (as it was then: the mark is that of §41 since M9, which asks more), the pump arms the alarm for now. The alarm ends the object with `abort` when nothing waits for it: no event, no commit, no actor whose end is asked for. It arms itself again first, so that the next life activates the shard from its store and arms the alarm for its timers. One that finds something waiting does nothing, and the next time nothing is runnable arms it again; while a request waits for its actor, which may be for long, it is not armed for now, but for the shard's timers. The mark can be set for a test (`POST /shard/NAME/mark?floor=&ratio=&ceiling=`).

### 15.1 How to run it

With what §12.1 names:

```
npm run memory -- --save                        # a shard that is full, and one that gives its memory back
npm run memory -- restart                       # one part: full or restart
```

The inputs come from `cargo run --release -p ravm-wasmtime --example transcript -- memory`: the durable counter, and a volatile actor that builds a list of 40,000 integers, some 80,000 words, and waits with it until a message comes, or for ten seconds. `POST /shard/NAME/watch` gives the size of the memory, what the shard holds, and the size when it was opened.

### 15.2 What was found

Run on 20 December 2026 with compatibility date 2026-12-01 and `wrangler` 4.176.0; the result is `cloudflare/runtime/results/memory.json`. The Worker is 604 KiB as it is uploaded, 206 KiB with gzip.

- **A shard that is full refuses, and is not reset** (`full`). Actors that each hold a list were spawned one after the other, each when the one before was waiting with its list: the 79th was refused with `system_limit` (−5), when the shard counted 48.4 MiB and its Wasm memory was 81.3 MiB. The same memory of the object answered before and after: it was not reset. A request, which is a spawn, was refused too, and a message to one of the actors. When the actors had ended by themselves, ten seconds later, a request was answered, with the count it had before. The count is a little past the budget because an actor's heap grows after it is admitted: the budget is passed by what runs (specification §7.6).
- **The Wasm memory was some 1.7 times what the shard counted**, mostly the room that an actor's vector of words keeps when it grows, which doubles. That is what the default of 48 MiB rests on: it keeps the memory near 80 MiB, within the 128 MB that are documented (§8.2), where 75 MiB, the sum of the budgets that were proposed for actors and mailboxes, reached 124.7 MiB under `wrangler dev`.
- **A shard whose memory grew gives it back by ending itself** (`restart`). Sixty-four actors that hold lists took the memory from 1.2 MiB, when the shard was opened, to 66.5 MiB, with 39.7 MiB counted. When all of them had been told to end, the object ended itself: 2.8 to 3.3 s after the first of those messages was sent, another memory answered, with the shard open in it, a memory of 1.2 MiB, and nothing counted. The counter was there with its count, one, as a message had made it before the actors were spawned: the shard went on at its last commit. Two runs went the same way.
- **The same figures came under `wrangler dev`**: the count is the same on every platform, and the memory grew the same there.

The checks of §12, §13 and §14 (`replay`, `pump`, `sim` for the seeds 0 to 9, `timers`) were run again with the budget, the boundary of number 2 and the mark, and give what they gave.

### 15.3 What is not there yet

- An actor's heap is not held against the budget while it grows: one actor can hold up to `actor_words`, and many that run at once can pass the budget by as much. Tying the heap to the budget is not done.
- The count leaves out the open transaction of the store, the atoms and the code, and the room the allocator keeps over; those are what the mark of the restart sees, as the gap between the memory and the count.
- A full shard refuses messages too, so it cannot be told to end an actor: it gets room back when actors end, or when durable ones wait and are as their continuations have them. Dropping them from memory gives the memory back, and changes nothing that is admitted. Whether a message that ends an actor should be let through is a question for the gateway (#132).

## 16. Modules from R2 (issue #131)

A program that is not in the runtime is a module in R2 (specification §11):

- `POST /modules` takes a module file and keeps it in the bucket `ravm-modules` under `modules/` and the 64 hexadecimal digits of its identity, once the runtime has taken it as `ravm_load` takes one, in an object of its own that opens no shard. Bytes the runtime does not take are refused (422).
- `POST /shard/NAME/module` takes an identity, 32 bytes, and gives the shard that module (`POST /shard/NAME/call/load` gives one by its bytes, and keeps it in the same way): to the shard that runs, activated first if it is not in memory; to the instance that a host is to open; or to a new one. The object reads R2, checks the SHA-256, and calls `ravm_load`. A module that is loaded into a shard that runs is kept in `h_activation`, the table of what the shard is activated with, in the same event: every later life loads it before its opening. One the instance has is not read again (`cached`). An identity that R2 has nothing under is refused (404, `absent`), and bytes that are not the module of their identity too (422, `hash_mismatch`); the shard is as it was.
- The bucket is made once, by hand: `npx wrangler r2 bucket create ravm-modules`.

### 16.1 How to run it

With what §12.1 names: `npm run modules -- --save`. It keeps the durable counter in R2, opens a shard with the standard library alone, gives it the counter, has it count one, ends the object and asks for the count again; then gives a module to a shard before its opening, and asks for an identity R2 has nothing under and for one whose bytes are not its module (put there with `POST /modules?as=`, and removed after).

### 16.2 What was found

Run on 20 December 2026; the result is `cloudflare/runtime/results/modules.json`.

- **A program that is not in the runtime runs from R2, and goes on after its object was ended.** Before the counter was given, a spawn of it was `undef` (−4). Given by its identity, it was loaded from R2 into the shard that ran, it counted one, and after the object was ended the next life had it and the count.
- **What it costs**: 135 to 343 ms seen from outside to read and load the module the first time, in two runs, where an answer from a shard that had it took 45 to 68 ms: some 90 to 270 ms of R2 and the hash, once for each module a shard has. Given before the opening, to an object that was new, it took 410 to 667 ms.
- **A module given by `call/load` to the shard that runs is kept too**: the next life had it.
- **What is refused is refused, and changes nothing**: 404 for an identity R2 has nothing under, 422 for bytes that are not the module of their identity, and 422 for an upload that is not a module; the counter went on with its count.

### 16.3 What is not there yet

- Which module a name means: a release (specification §11, M8). Until then a host names the module it gives, and a name the shard has is not given again with other bytes (`bad_module`).
- An actor that waits for a module: nothing in the shard waits for R2, so one that calls a module that is not there ends with `undef`.
- A module is never removed from a shard: one that no actor needs is kept, and loaded at every activation.

## 17. A durable actor started from outside (issue #95)

The host starts a durable actor with `ravm_spawn`, whose input has a flag for it (contract 07 §3.3, number 4): `Shard::spawn_durable`, which `Shard::spawn` calls with the flag off.

- **The continuation is encoded when the host asks**, as a durable child is at its start (contract 06 §4.5), and its rows are committed before the call returns: the `actor` row, the `state` pieces and the `due` row (contract 06 §6.2). The host has the Pid only once they are in the store.
- **It needs a settled shard**, so that the commit is whole, and a continuation within `max_state_bytes`. Otherwise the spawn is refused with `system_limit` and nothing is changed.
- **The simulation** starts its durable actors this way (`Event::Adopt`, both sides). The world's `durable/2`, which a volatile actor used to start one, is gone.

### 17.1 How to run it

`npm run adopt -- --save` starts the durable counter from outside, sends it `inc`, ends the object, and asks for the count in the next life.

### 17.2 What was found

Run on 20 December 2026; the result is `cloudflare/runtime/results/adopt.json`. The store had 168 rows before the spawn and 172 after it, and after the object was ended the next life counted from one.

### 17.3 What is not there yet

- A spawn from outside with a Pid argument is not made: a Pid is not part of the input from outside (contract 02 §5). In the simulation the Pid goes through a stand-in actor, as before.
- Which name a durable actor starts under is the module's own function (`start` above); a deployment's named root actors are a matter of the gateway (#132).

## 18. The gateway (issue #132)

The gateway is the Worker's way in from outside (specification §10.7): `POST /gateway/NAME/start`, `send` and `request` take a request as JSON, in the JSON form of terms (contract 02 §10), and name the shard by the slot table. It runs in the Worker that holds the door, with the same token, and the door's routes are kept for the scripts.

### 18.1 How to run it

`npm run terms` checks the term codec against the vectors of contract 02 §3.2 in both directions, with no Worker. `npm run gateway -- --save` then starts a durable counter through the gateway, asks it and counts it up, ends the object, and finds it counting on; it also holds the refusals against what they are. It stops a counter an earlier run left. It opens nothing: `npm run bootstrap` gives the shards of `deployment.json` their modules, through R2 (§16), and opens them, and is run once for a deployment before it (a release does, `engineering_setup.md` §7; against `npx wrangler dev`, by hand). A shard that is open already is given the modules it does not have and is left open, with the number and the parameters it was first opened with. It also keeps the module it has of a name when the source in `deployment.json` has changed (contract 07 §3.1), which the bootstrap says and does not fail on: releases of actor code come with M9, and until then a changed module needs the shard's storage cleared (`POST /shard/NAME/clear`).

### 18.2 What was found

Run on 2026-12-20 against the deployed Worker (version `6d8c86be-6026-4a04-ab31-4feb26b953d2`): the counter answered `[1, 2, 3, 4, 5]` after five `inc` messages in a row, each awaited before the next, and `5` after the object was ended. The refusals came as `absent 404, unknown_module 404, bad_name 400, not_json 400, pid 400, float 400, extra_field 400, too_large 413` (the float was a bare `1.5`; a run of 2026-12-21 had the same, and `key_twice 400`). `cloudflare/runtime/results/gateway.json` holds the latest run, that of §18.3.

The request actors reuse the door's `request`, so an `ask` that the gateway sends is one spawn of the boundary and one answer after its commit.

### 18.3 What a request costs (issue #152)

Run on 2026-12-21 against a Worker that a release had just deployed and bootstrapped (version `9ef4f01f-e38f-47b9-96f6-ea5ac5fde9e7`). The same request, the actor that asks the counter, was made 50 times through the gateway and 50 times through the door, in turns, from one client, and timed there:

| Way | Least | Median | Ninth decile |
|---|---|---|---|
| The gateway: JSON in, the spawn made of it, the reason given as JSON | 33.4 ms | 37.6 ms | 43.8 ms |
| The door: the input of the spawn as bytes, the reason as bytes | 35.1 ms | 37.6 ms | 57.8 ms |

- **The gateway costs nothing that this can see.** The medians are the same, and the difference of the least is within what two runs differ by. What the Worker spends on JSON and on the term codec for a request of this size is less than the network between the client and the object varies.
- **The time is the way to the object and the commit**: a request is answered after the turn of its actor is committed (specification §8.3). Against `npx wrangler dev` on the same machine the medians were 10.5 ms and 10.2 ms.
- Not measured: a request with large terms, where the codec's share grows with the size, and many requests at once. What a shard costs is #134.

The same run sent a request whose argument is a map with keys of every type a request holds, in no order, and a float: the shard took the document, so the order the gateway gives the keys is the order of terms as the runtime has it. A map with a key twice came back as `400`.

### 18.4 What is not there yet

- A reply from an actor goes to a request actor that asks in the shard, since a request from outside holds no Pid to answer to.
- A name in a shard that does not hold its slot is not found (specification §10.3, §25). The table is in D1 since §24, and has two shards since §25.
- An atom in a request is one the shard knows (contract 02 §5): a name that no loaded module holds is refused as `bad_term`.

## 19. Conformance on three hosts (issue #133)

The exit criterion of M6 (specification §15) asks that the conformance suite is the same on the native host, in Wasmtime and in a Durable Object. The suites are those of the crates' own tests, which run a case as a process or on a shard they hold, in slices of several sizes and with collections between: the semantic suite of `ravm-core` (221 cases) and the suite of the standard library (210 cases). Here a case is run by what the boundary of contract 07 has (`crates/ravm-wasmtime/tests/common/conformance.rs`): a shard of its own over a new store, the modules of the suite loaded, the actor of the case spawned from outside, the shard run until nothing is runnable and no timeout is left, with the time told whenever nothing else can happen, and how the actor ended read from `ravm_take`. A case that returns is called by a function that ends with what it returned, since a shard keeps no return value. The semantic suite's module of map instructions is named `mapping`, because the runtime holds the library's `maps` and refuses a second module of that name.

The three hosts are held against each other by every answer of every call, not only by how a case ended:

| Host | How | Held against |
|---|---|---|
| Native, the runtime without Wasm | `cargo test -p ravm-wasmtime --test wasm` | What the line of each case says |
| The module in Wasmtime | The same test | Every result and output of the native run |
| A Durable Object | `npm run conformance` | The same, from a tape the native run wrote (`transcript -- conformance`) |

Since M8 the cases of the host calls are a suite of their own in all three (`hosts`, the 37 cases of `hosts.rasm`): each in a shard that is given resources before it is opened, the cases that take a map of capabilities started by `ravm_start`, and the instance of a tape with random bytes that follow from the seed of the native run. No host answers a request there: one that is waited for times out.

After the suites the Durable Object runs the examples of durable actors of `ravm-host` in the same way, each a tape of the lives of one shard with its rows whenever it has come to rest: the counter, which counts on after its object was ended, and 600 actors that wait, of which at most eight are in memory and none once they have waited long enough, and which the next life has as they were. Two more tapes are of M8: a shard with actors of two releases (`releases`, §34.1), and an actor that is sent to a release between the steps it counts (`upgrades`, the log `sim::upgrades()`; §36).

### 19.1 How to run it

`npm run conformance -- --save` runs the suites and the examples against a deployment, eight cases at once, each in an object of its own that is cleared afterwards. A case whose request failed, by the network or by an error of the platform, is run again in another object, twice at most, since that is no answer of the runtime; a word after it runs the cases whose name holds it. `npm run remote` is the remote suite of the pipeline (`docs/engineering_setup.md` §7), whose parts for the losses of a shard are in §20: the conformance run, then `npm run replay -- --check` (the checks of a store, and the durable counter with what each call cost), then `npm run sim -- 0 5` (event logs of the simulation, with instances that are lost and a store that fails, §13). It runs every part and gives one result. `npm run release -- NAME --suite` runs it after the gateway check, and rolls back if it fails: previews and staging are released so.

### 19.2 What was found

Run on 2026-12-21 against a Worker that a release had just deployed (version `180811aa-8b77-4eef-a316-169425a6c6ba`). `cloudflare/runtime/results/conformance.json` and `remote.json` hold a later run of the same day, that of §20.2, with the same results.

| Part | What ran | Result | Time |
|---|---|---|---|
| Semantic suite | 221 cases, 3,329 calls | The same as the native run | |
| Suite of the standard library | 210 cases, 3,924 calls | The same | |
| Examples of durable actors | 2 tapes, 146 steps, one object ended in each | The same, with the rows | 31 s for the three |
| Store checks and the durable counter | `replay -- --check` | The same as the transcript | 3 s |
| Simulation | Seeds 0 to 4, each with durable actors and with losses: 47,928 calls, 65 lives | The same as the native run | 24 s |

- **The three hosts agree.** Every case ends as its line says natively; the module in Wasmtime and the module in a Durable Object give every call the bytes the native run gave.
- **A difference is seen.** A tape with one byte of a reason changed, one with a result changed and one with the digest of the rows changed were each reported at their step.
- **A new address is not ready when it first answers.** The first release of a new Worker failed in its bootstrap: for some minutes after the first deploy the address answered some requests with a placeholder page, with `404` and error 1042, or with `500`, one in ten still four minutes after the deploy. The release now waits for thirty answers of the Worker in a row from a new address, and five from one that served before. **A Worker that has a version is not always one that served** (25 December 2026, the preview of pull request 220): the first deploy of a new Worker failed after its upload, at its address ("This Worker does not exist on your account", code 10007), and left a Worker with a version and no token. The two releases after it took it for one that served before, waited for five answers, and failed in the bootstrap, once at the placeholder page and once with `401`, the secret not yet with the version that served; each rolled back to the version without a token. So the release now deploys a new Worker once more when its first deploy fails, counts an answer only when the address gives `401` without the token and `200` with it, and holds an address that gives anything else once to what a new one is, thirty answers in a row.

### 19.3 What is not there yet

- Several clients at once through the gateway, also with a shard that is lost and a deploy in the middle, are §21. Several shards are §27.
- A case runs through `script` of the door, which makes the calls of a host one after another with the time the tape says. The pump (§13) is not what runs it: that is held by `npm run pump` and by the gateway check.

## 20. The losses of a shard (issue #133)

A shard loses its memory in five ways that §6 to §9 found, and for the shard each is the recovery of contract 06 §7: the store is what counts. `npm run losses` brings each of them about in a deployed object and holds what a client saw against what the next life has.

The client counts a durable counter up, one request after another. A request adds one and is answered with the count, when its turn is committed (specification §8.3). So of every loss four things must hold, and each answer is held against the one before as it comes: no count is seen twice, and each is more than the one before; each is one more than the one before, and at most one more for each request between them that failed (after 3 and one request that failed, 4 or 5); the count afterwards is the last one answered, or more by at most the requests that failed since; and the next request is answered with one more. A request that failed, with no answer of the Worker, may have been committed or not, which a client cannot know: it is not held against the shard, up to three for a loss, and one for each end of `abort`. A request the shard refused added nothing, and counts among those. Any other answer that is no count is wrong, a request that found no counter for one. Before the loss three requests must be answered with 1, 2 and 3; a request that fails there, or while the shard is made, is no answer of the runtime, and the loss is begun again in another object. That the object's memory is another afterwards is read from the mark of its memory (`watch`), and after a deploy the version of its code.

| Loss | How it is brought about | Section |
|---|---|---|
| `abort` | The object is ended eight times, each while requests are made | §9.1 |
| `move` | An actor that never ends its turn makes a new object compute, until the platform moves it; ten seconds at most | §6.4 |
| `reset` | The object takes memory eight MiB at a time (`bloat` of the door, for a test) until the platform resets its isolate | §8.2 |
| `idle` | Nothing is asked of the object for 170 s | §6.3 |
| `deploy` | The Worker is deployed anew as it is, a new version, while the object is asked every second, until its version is another; seven minutes at most | §9.2 |

The abort at every step of a turn is `npm run pump -- lost` (§13): the object is ended at each write and commit of a request, and no answer may be seen for a transaction that was lost.

### 20.1 How to run it

`npm run losses -- [KIND…] --save`. Without a kind, all but `deploy`, which needs the name of the Worker in `RUNTIME_WORKER` and the credentials of a release, and is run only if it is named. `idle` only waits, and `abort` and `move` are run while it does; `reset` and `deploy` follow one after the other, since each is the loss of other objects too. The remote suite (`npm run remote`, §19.1) has two parts more: `pump -- lost`, and the losses, with the deploy when a release runs it (`release.mjs` gives the name). With them the suite takes some ten minutes, five of which are the wait for the platform to replace a busy object after a deploy. The deploy is of the Worker that is asked, or it is not made: the address must begin with the name.

### 20.2 What was found

Run on 2026-12-21 against a Worker that a release had just deployed, as a part of the remote suite (`cloudflare/runtime/results/losses.json`, `remote.json`; the version they name is the one before the deploy in the middle):

| Loss | Requests | Failed or refused | Last count answered | Count afterwards | The memory |
|---|---|---|---|---|---|
| `abort`, eight times | 45 | 0 | 45 | 45 | Another |
| `move` | 43 | 0 | 43 | 43 | Another, 2.3 s after the busy actor began |
| `idle` | 3 | 0 | 3 | 3 | Another after 170 s |
| `reset` | 10 | 0 | 10 | 10 | Another: the object was not let have 320 MiB |
| `deploy` | 300 | 0 | 300 | 300 | Another, of the new version, 298 s after the deploy |

- **Every loss was recovered from at the last commit.** Nothing that was answered was lost, no count came twice or from nowhere, and the counter counted on. The object activated itself in each next life (`h_activation`, §14).
- **A loss costs a client little.** Of 401 requests none failed in this run. In three runs before it one did, at an abort, and it had not been committed: the object ends between two requests of one client far more often than under one, so what this loss adds to `pump -- lost` is the object ending itself whole, with the client still asking.
- **The move came 2.3 s after the busy actor began**, in four runs: later than the 1.4 s of §6.4, which is the time spent computing and not the time since the first request.
- **A busy object was replaced 298 s after the deploy**, in four runs, as §9.2 found (299 to 305 s). An object that was asked nothing while the deploy ran was the new version at its next call: a first run of this loss, which did not ask during the deploy, saw it replaced at once.
- `idle` waited while `abort` and `move` ran in other objects of the same Worker. Objects nearly always have an isolate each (§8.3), so its loss is most likely that of §6.3, but this run cannot tell it from theirs.
- `pump -- lost` in the same run: no answer without its commit.
- The whole remote suite took 557 s, of which the losses took 486 s.

### 20.3 What is not there yet

- One client is what these runs have. Several at once, also with a loss in the middle, are §21.
- `bloat` is a route of every deployment, behind the token as `end` and `clear` are: what an object took by it is given back when the object ends or is cleared.
- A reset takes the isolate, with every object in it (§8.3), and a deploy replaces every object of the Worker: on staging the shards of the deployment lose their memory with the suite's. They recover as these do, and the gateway check runs before the suite.
- What a loss costs in time, the first answer of the next life, is not measured here (§9.1 has it for an object that ends itself).

## 21. Several clients at once (issue #133)

Eight clients use one deployment at the same time, through the gateway (§18), as users from outside would. What is tested is that concurrent use is correct, not how much a shard carries.

Each client plays a scenario of 60 steps that is made from a seed. It has a durable tally of its own, and two more that all clients share; about half of its steps are with its own. A step adds to a tally by a request, which is answered with the total that has it in it; adds by a message, which the gateway answers when the shard has taken it in; or reads a total. The tally is the module `cloudflare/runtime/modules/tally.rasm`, which the bootstrap gives the deployment's shard.

The clients are not in step, so what is checked is not a fixed output but what must hold of any run:

- **No committed update is lost**: a tally ends at the sum of what was added to it. A request that failed, with no answer or with an error of the platform, may have come through or not: the tally may be more by at most what such requests added.
- **No answer is seen twice**: no two requests that add to one tally are answered with the same total.
- **The answers to one client come in its order**: a total it sees is never less than the one it saw before of that tally plus what it has added since, by requests and by messages, and of its own tally never more than all it added.
- An answer that is none of these, a tally that is not there among them, is wrong.

With `--lose` the shard is lost while they play: its object is ended when a quarter of the steps are done, the Worker is deployed anew as it is, and the object is ended again, which mostly makes its next life the new version (a busy object would stay the old one for five minutes, §9.2; that wait is the `deploy` of §20). The clients keep their last quarter back until then, and read their own tallies meanwhile, so the shard is asked during the deploy and has work left after it. The same must hold, and a request may fail or be refused only by an end of the objects: one that was under way when the end began, or made no later than ten seconds after it, the time an object needs to be there again, however many requests the clients make in it. Of the others (`stray` of the result), those during the deploy among them, 8 may, with the losses and without, one of each client, for what the platform fails by itself; and of the steps of the scenarios 16, as many as two ends find under way. An object that comes back as the old version after the deploy is ended again, a second later and for fifteen seconds at most, and then left as it is: that an end brings the new version is what the platform mostly does and not what it must (§21.2), so the run says whether the objects were the new version (`new_version`), how long it took (`new_version_ms`) and how often they were ended for it (`ended_again`), and holds nothing of it. The replacement of an object by a deploy is held by the `deploy` of §20, which waits for it. The run also says for each loss how many requests did not come through by it and how long after it the last of them was (`losses.at`; of the deploy, those that failed while it went on and by no end).

### 21.1 How to run it

`npm run clients -- [SEED] [--lose] [--save]`, against a deployment whose shard is open with its modules (`npm run bootstrap`, which a release runs); the deploy of `--lose` needs `RUNTIME_WORKER`, the name of the Worker at the address, and is not made without it. Without a seed one is taken from the clock. The run prints its seed, and a run that failed is run again with it: the scenarios are then the same, though not how the clients fall between each other. Both are parts of the remote suite (`npm run remote`), which a release with `--suite` runs.

### 21.2 What was found

Run on 2026-12-21 against a Worker that a release had just deployed (`cloudflare/runtime/results/clients.json`, `clients-lose.json`):

| Run | Seed | Requests | Answered with a total | Messages taken in | Failed or refused | Time |
|---|---|---|---|---|---|---|
| Eight clients | 269625 | 480 | 349 | 131 | 0 | 4.8 s |
| With the losses | 275925 | 1,029 (480 steps, 549 reads meanwhile) | 910 | 119 | 0 | 15.1 s |

- **Everything held in both**, and in seven runs besides, two of them as parts of the whole remote suite (without the losses, seeds 7, 8 and 454955; with them, seed 7 twice, 11 and 460972): every tally at the sum of what was added, no total twice, every client's totals in its order.
- **The losses cost the clients four requests in five runs**: the object was ended twice and the Worker deployed while they asked, and of some 4,600 requests four failed, two of them in one run. Each tally was then within what those requests may have added.
- **An object that is ended after a deploy was the new version at once**, in these runs (not in every run: below). The whole of the losses, the deploy with them, took about ten seconds.
- A tally that counts one more for each message, put in the place of the right one, was found at the fourth step of a client, in 162 places of one run.
- In the remote suite the two parts take some 20 s of its ten minutes.
- **The run with the losses failed now and then, by its own checks** (#172, #180: the previews of #170, #179 and #262, none of which changed anything of the runtime; in every one of those runs each tally ended at what was added to it). The objects were given forty tries, some ten seconds, to be the new version, and were ended again at every try, four times a second. A run in which they were not the new version by then failed ("the object is not the new version after the deploy"; the message was the same when an object did not say its version at all, so those runs do not tell a deploy that was late from an object that gave no answer, and the two have a message each now). Every one of those ends took with it the requests the eight clients had under way: in the preview of #262 the run that waited in vain also passed the 48 reads it was allowed, with 49, and the 52 of #179 are most likely of the same ends, though that run did not say when its reads failed. So #263 made the wait a minute, with an end a second (it is fifteen seconds since, for what is below), and a request that fails is held against the ends by when it was made and not by a count.
- **What a run with the losses is like on Cloudflare** (the preview of #263, 2026-12-30, with and without the upgrade of §36): the deploy took 5.3 and 8.7 s and no request failed while it went on, as §9.2 found; the objects were the new version 0.4 and 0.6 s after the end that followed it, with no end more; and an end took 37 to 52 ms and with it at most two of the requests under way, none later than that. Under `wrangler dev` an end took 35 to 75 ms and at most six requests.
- **An object that is ended after a deploy is not always the new version** (#172; the preview of #265, 2026-12-30, seed 362749). The deploy took 4.4 s. In the minute after it the two objects were ended 42 times, a second apart, while eight clients asked them some forty times a second: they answered every time, and never both as a new version: at least one of the two was the version from before each time. No client paid for it: of 2,943 requests 9 failed, none of a step of a scenario, and every tally was at what was added. The part after it deployed again 20 s later, and its objects were the new version 0.4 s after their end. So the wait of a minute that #263 gave was not what was missing: §9.2 has a busy object keep the old version for five minutes, an end usually cuts that short, and now and then it does not. Which of the two objects stayed, and when they changed, the run did not say. The check that failed the run is gone, since it held the platform to what it does not promise; what is held of a deploy is in §20.

### 21.3 What is not there yet

- The clients do not hold sockets open: there are none yet (#123).
- Objects that are left as the old version after the deploy are replaced by the platform later, within some five minutes (§9.2), at a moment the run has no mark for: requests that fail then are `stray`, of which 8 may, and with `--upgrade` the clients ask for up to four minutes more. The parts of the suite that follow use the same objects. No run has shown this; one that fails with strays and `new_version: false` is to be read so.
- Since §25 the tallies are on two shards, by the slots of their names, and the losses end both objects.
- A scenario is the same for a seed, but the order in which the requests of different clients reach the shard is the platform's: a failure that needs one order may not come again with the seed.
- The names of the tallies are atoms of the module `tally`, since a request holds no atom the shard does not know (contract 02 §5): ten clients at most as it is written.
- A shard that is open keeps the `tally` it has: a change to `tally.rasm` reaches a new deployment, and one that runs only when its shard's storage is cleared (§18, the bootstrap).
- No native test assembles `tally.rasm`: a mistake in it shows at the bootstrap of a release.
- How much a shard carries is #134.

## 22. What a shard holds and costs (issue #134)

The rest of M6's exit criterion (specification §15): bytes for an actor, actors for a shard, messages a second and what a million turns cost, measured in a Durable Object. The workloads are those of `calibration.md` §11 (`crates/ravm-core/benches/workloads/durable.rs`) and the actor examples; what a reduction costs here beside the other hosts is `calibration.md` §12.

`POST /shard/NAME/measure` makes steps of the boundary once, in an instance of its own as a script's is, and then others as often as it is told, and says what those wrote and read, what the shard counts afterwards (contract 07 §3.5), the size of the Wasm memory and of the database. What leaves the shard is taken after every slice, as the pump takes it. The clock of an object stands still while it computes (§3), so the time is taken by the caller: a call with its rounds, less the same call with none, both to an object that a call before them has made, the least of five. A time under 50 ms is given as none: the network's part of two calls differs by more than a few milliseconds.

### 22.1 How to run it

`npm run measure -- [turns] [messages] [bytes] [actors] [mailbox] [--save]`, against a deployment; without a part, all, which takes some forty minutes. It is no part of the remote suite: it measures, and holds only that every step was taken. Its inputs are `cargo run -p ravm-wasmtime --example transcript -- measure`.

### 22.2 What was found

Run on 21 December 2026 against a Worker that a release had just deployed (`cloudflare/runtime/results/measure.json`).

**Turns.** A message given from outside and its turn, committed before the next. The actor counts the message and does nothing with what it holds:

| The actor holds | Volatile turn | Durable turn | Durable turns a second | Rows written, read |
|---|---:|---:|---:|---|
| nothing | 2.7 µs | 25.5 µs | 39,200 | 2, 0 |
| a list of 1,000 integers | 2.6 µs | 194.9 µs | 5,100 | 2, 0 |
| a map of 1,000 records | 2.3 µs | 628.4 µs | 1,600 | 2, 0 |
| a binary of 64 KiB | 2.3 µs | 177.2 µs | 5,600 | 2, 0 |

- **A durable turn is two rows written and none read, whatever the actor holds** (§5.3, §12): its continuation and the shard's clock.
- **A commit costs some 20 µs of the object's time**: the turn of the actor that holds nothing is 3.7 µs over a store in memory in Wasmtime (`calibration.md` §12), and 25.5 µs here. That is the transaction of the object's SQLite, not the wait until it is durable, which the object does not wait for between turns: an answer waits for it at the output gate, 2 to 3 ms (§5.4), however many commits are before it.
- **With a hundred turns in a commit a durable turn is 5.6 µs**, 179,000 a second, and two rows for the hundred: 200,000 turns wrote 4,000 rows in 2,000 commits.
- **A durable actor pays for what it holds at every turn** (`calibration.md` §11.2): one that holds a map of 1,000 records takes a twenty-fifth of the turns a second of one that holds nothing.
- **The times of an object differ from run to run by a factor of two and more.** Two runs of the same day before this one gave 21.5 and 24.5 µs for the durable turn of an actor that holds nothing, but 79 and 143 µs with the list, 218 and 349 µs with the map, 95 and 205 µs with the binary, and 0.6 to 1.3 µs for the volatile turn. Those runs held each call against one that also made its object, which this run does not, so they are too low by that time; that is tens of milliseconds at most in loops of 130 to 500 ms, and not the difference. An object is on whatever machine the platform chose, beside whatever else runs there. The rows and the bytes were the same in every run.

**Messages between actors**, with no input from outside between them, volatile:

| Workload | Messages | Time | A message | A second |
|---|---:|---:|---:|---:|
| A ping that calls a pong 100,000 times (`ping_pong.rasm`) | 200,001 | 446 ms | 2.23 µs | 449,000 |
| Ten parents, each with 10,000 workers that send it one result (`fan_out.rasm`) | 100,000 | 670 ms | 6.7 µs (with the spawn and the end of a worker) | 149,000 |

The two runs before gave 955,000 and 987,000 a second for the first.

**Bytes for an actor**, of four hundred of each kind:

| The actor holds | Counted by the shard (`held`) | Wasm memory, volatile | durable | Stored: rows | bytes of keys and values | of the database |
|---|---:|---:|---:|---:|---:|---:|
| nothing | 88 | 1,475 | 1,475 | 2 | 73 | 123 |
| a list of 1,000 integers | 16,344 | 18,350 | 18,350 | 2 | 4,065 | 4,721 |
| a map of 1,000 records | 48,848 | 68,813 | 69,304 | 2 | 21,947 | 25,231 |
| a binary of 64 KiB | 66,664 | 68,485 | 69,140 | 2 | 65,612 | 66,232 |

- **The stored bytes are those of the native run to the byte** (`calibration.md` §11.5). The database takes more by its pages and the index of the keys: 50 bytes for an actor that holds nothing here, 25 with 500,000 of them (below), and some 650 to 3,300 for the others, whose values pass a page. The memory and the database grow by pages, of 64 KiB and of 4 KiB, so these are exact to 160 and to 10 bytes an actor.
- **An actor that holds nothing takes 1.46 KB of Wasm memory, and the shard counts 88 bytes of it**, a seventeenth (1,460 bytes each of 16,384 and of 60,000, below). The count is of its terms, frames and messages (specification §7.6). What it leaves out is what the runtime keeps for any actor: its record, and the least room of its vectors. For an actor that holds much the memory is 1.03 to 1.4 times the count.

**Actors for a shard, in memory.** Volatile actors that hold nothing, spawned until one is refused:

| | Actors | Counted (`held`) | Wasm memory | For each, over a shard with none |
|---|---:|---:|---:|---:|
| As a shard is opened (`max_actors` 16,384) | 16,384, then `system_limit` | 1.4 MiB | 24.0 MiB | 1,460 bytes |
| With room for a million (`max_actors` 2²⁰), 60,000 spawned | 60,000 | 5.0 MiB | 84.7 MiB | 1,459 bytes |

- **The budget does not bound small actors: `max_actors` does.** At 88 bytes counted, the budget of 48 MiB has room for 572,000 such actors, which are 816 MiB of memory: `wrangler dev` let a shard have them, and an isolate of Cloudflare would have been reset at a quarter of it (§8.2), which is why the run here stops at 60,000. With 16,384 actors that hold nothing, what they take beyond the count is some 23 MiB.
- So `max_actors` stays 16,384, and is **confirmed** as what it now is: the bound on what the budget does not count. Counting it, a constant for each actor in memory, would let the budget bound both, and `max_actors` be raised; that is not built (issue #166).

**Actors for a shard, waiting.** Durable actors that hold nothing and wait, 20,000 spawned in each call, in a shard with room for a million; before each call the object is another instance, activated over those before:

| Actors that wait | Database | In memory | Wasm memory | Activation, until the shard has recovered: rows read | A message to the first of them: rows read, written |
|---:|---:|---:|---:|---:|---|
| 20,001 | 1.9 MiB | 4,096 | 7.5 MiB | 181 | 6, 6 |
| 260,001 | 24.2 MiB | 4,096 | 7.5 MiB | 184 | 8, 4 |
| 500,001 | 46.6 MiB | 4,096 | 7.5 MiB | 184 | 8, 4 |

- **An actor that waits and is not in memory costs storage and nothing else**: 98 bytes of the database, for one that holds nothing. By that, a million of them are 98 MB, 0.02 USD a month at the documented price, and the 10 GB an object may store are a hundred million; 500,001 is what was held.
- **The memory does not grow with them.** The shard keeps 4,096 in memory (`max_loaded`) and drops the rest as it goes.
- **Neither does an activation**: 184 rows read whatever the number, as `tests/recovery.rs` holds natively, and a time that could not be told from the network's: every difference was under 10 ms, which the result gives as none.
- **A call that spawned 20,000 of them took 1.2 to 3.3 s**, 60 to 170 µs for each, with a commit for every 256: far more than a durable turn. Where the time goes was not looked into: beside the spawn and its rows, the shard drops actors from memory as it goes, 64 in a call (`calibration.md` §11.3). It is what filling a shard costs, not a time an actor waits.
- All of this is with `max_actors` raised. As a shard is opened it has 16,384 actors, waiting ones among them (contract 06 §8): the count of actors is what bounds a shard of actors that wait, not its memory nor its storage.

**A mailbox at its limits** (contract 05 §3.5), filled with no turn between, and so in the open transaction:

| | Messages taken | Counted (`held`) | Wasm memory, volatile | durable |
|---|---:|---:|---:|---:|
| Small messages, until `mailbox_full` | 10,000 | 20 KB | 3.1 MiB | 3.4 MiB |
| Messages of 64 KiB, until `mailbox_full` | 127 | 7.9 MiB | 9.4 MiB | 17.3 MiB |

- Both limits are met exactly. A full mailbox is at most a sixth of the budget by the count; in memory that of a durable actor is 2.2 times its count while its messages are also in the open transaction.
- **A backlog is written.** 10,000 messages given to a durable actor before it runs were taken in ten commits, with 1.8 rows written and 0.9 read for a message (89,717 and 44,831 for 50,000 messages), at 17 µs a message: a shard slice of 150,000 reductions is some 1,000 such turns, a slice that leaves the shard settled commits (contract 06 §6.1), and the messages that still wait are then rows, which are read and deleted when they are taken. Messages that are taken in the transaction they came in are never written (§5.3): a hundred or a thousand turns in a commit are two rows. A volatile actor takes such a backlog at 3.3 µs a message and no row.

### 22.3 What a million turns cost

At the documented prices beyond what the paid plan includes: 1 USD for a million rows written, 0.001 USD for a million rows read, 12.50 USD for a million GB-s of an object that runs, which at the 128 MB an object is billed for is 1.60 USD for a million seconds, and 0.15 USD for a million requests to an object.

| A million | Rows | Time of the object | Requests | In all |
|---|---:|---:|---:|---:|
| Volatile turns | none | 2.7 s: 0.000004 USD | | next to nothing |
| Durable turns, each committed alone (the actor holds nothing) | 2 million: 2 USD | 25.5 s: 0.00004 USD | | 2.00 USD |
| The same, the actor holds a map of 1,000 records | 2 USD | 628 s: 0.001 USD | | 2.00 USD |
| Durable turns, a hundred in a commit | 20,000: 0.02 USD | 5.6 s: 0.00001 USD | | 0.02 USD |
| Durable turns of a backlog (above) | 1.8 million written, 0.9 million read: 1.80 USD | 17 s | | 1.80 USD |
| Each turn a request from outside through the gateway (§18) | 2 USD | the time the object is awake, not that of the turn | 0.15 USD, and 0.30 USD for the Worker | 2.45 USD and the time awake |

- **A durable turn costs its commit, and a commit costs two rows.** What an actor holds, and how long its turn computes, hardly show: the object's time is three to five orders of magnitude cheaper than its rows.
- **What makes turns cheap is turns that share a commit**: a shard that is busy commits once for all that happened in a slice.
- An object is billed for the time it is in memory and cannot hibernate, not for the time it computes: a shard that is asked something every few seconds is billed for all of the time, 1.60 USD for a million seconds, some 4.15 USD a month. That, and not the turns, is the floor of what a shard costs; an idle one is dropped and costs nothing (§6.3).
- The last row is by the rows of a turn and the documented prices: what a request through the gateway writes was not counted here.

### 22.4 What was decided from it

| Value | Was | Now |
|---|---|---|
| `max_mailbox_messages` 10,000, `max_mailbox_bytes` 8 MiB (contract 05 §3.5) | Proposed until M6 | **Confirmed**: a full mailbox is within a sixth of the budget and 17 MiB of memory |
| `max_turn_messages` 100,000, `max_turn_message_bytes` 8 MiB, `max_monitors` 10,000 | Proposed until M6 | **Set, without a measurement of their own**: what a turn has sent is held against the budget as a mailbox is (specification §7.6), and nothing measured speaks against them. They were not driven to their limits here |
| `max_outbox_messages`, and `max_outbox_bytes`, which contract 08 §8 adds | Proposed until M6 | Proposed until M7, and **confirmed** there by a native measurement (`calibration.md` §13): a full channel is 8 MiB, a sixth of the budget, and leaves in three batches of at most 4 MiB, each far below the 32 MiB of a call. What a batch costs between two objects is §23 |
| `max_actors` 16,384 | A default | **Confirmed**, as the bound on the memory the budget does not count |
| `shard_bytes` 48 MiB (specification §7.6) | Measured in §15 | **Kept**, with what it does not bound said: of small actors it counts a seventeenth of what they take, which `max_actors` bounds at some 23 MiB; and the memory of a full durable mailbox is 2.2 times its count, more than the 1.7 of §15. A shard with both at their worst, 16,384 actors and six such mailboxes, would be some 127 MiB by these figures: over the 128 MB that are documented for an isolate (122 MiB), and under the 192 MiB at which a reset came (§8.2). The guard against that is the count of what an actor takes beyond its terms, which is not built |
| A shard's room (specification §10.6) | To have what M6 measures of storage | For actors that hold little, storage is far off: 500,001 waiting actors were 46.6 MiB of the 10 GB. For actors that store much it is the nearest bound: 16,384 actors of 600 KB each are the 10 GB, and an actor may store 8 MiB (`max_state_bytes`). So room is the count of actors, the budget and the bytes stored, which the object can read (`databaseSize`); how placement holds the last is decided with it, in M7 |
| The shard slice, 150,000 reductions | To be measured in an object | 3 to 6 ms in an object (`calibration.md` §12): kept |
| Writing only what a turn built (issue #103) | Open | **Worth building, for the time and not for the cost**: a durable turn of an actor that holds a map of 1,000 records is 218 to 628 µs against 21 to 26 µs, so such an actor takes a tenth to a twenty-fifth of the turns a second; in rows and in USD it changes nothing. Not a part of M6 |

### 22.5 What is not there yet

- One object at one place on one day, three times. The times differ by a factor of two and more between the runs; the rows and bytes do not.
- What an actor takes beyond the count is not counted by the shard (above): issue #166.
- `max_actors` counts actors that wait, which cost no memory when they are not loaded: whether it should is the same issue.
- Nothing bounds what a shard stores: a store that is full fails, and the shard stops (contract 06 §9.1). Placement is to count it (specification §10.6, M7).
- The limits of a turn's messages and of monitors were not driven to. The outbox was driven to its limit of records in an object with issue #190 (§27), and to its limit of bytes natively only (`calibration.md` §13).
- Throughput from outside, with many clients, is what §21 has (some 100 requests a second of eight clients in turn); how many requests a second one shard answers was not driven to its limit.

## 23. Shards that send to each other (issue #187)

A channel between two shards (contract 08) is, in Durable Objects, a call from one object to another. The module gives its host a batch and takes an answer (contract 08 §10); what the host does with them is contract 08 §11, and this is how the object does it.

**Which object is which shard.** A shard names another by its index, and an object is found by its name. Each object has a table of its own (`h_peers`, contract 07 §6.3: a table of the host's) that gives the name of the object of every shard of the namespace, itself among them. `POST /shard/NAME/peers` writes it, and the bootstrap gives it to every shard of `deployment.json`, at every run. A shard that has a batch for an index the table does not have reports it once and keeps its records, which fill the channel to its limit (contract 08 §6.4, §8).

**Sending.** After every commit, and when the pump finds nothing runnable, which is also where an activation leads, the object asks the module which channels hold records (`ravm_channels`). For each that has no call under way it begins one: it asks for the batch (`ravm_batch`), calls `deliver` of the other object through the one stub it keeps for that shard, and is answered with the mark. The answer is given to the module (`ravm_acked`) and its commit is waited for, as that of any input; then the next batch is asked for, until the channel holds none. So there is one call of a channel at a time, and the calls of different channels run beside each other and beside the pump. Nothing is waited for before a batch is sent: it holds committed records only, and the gate of the object holds the call until they are durable (§7.1).

**Taking.** `deliver` reads the sender from the head of the batch and refuses one that is no shard of the table, which is every batch for an object that was not told its peers. That the caller is that shard it cannot see: a call between objects does not say who made it, and only the Worker of the namespace, and the door behind its token, can make one. It tells the shard the time, gives it the batch (`ravm_deliver`), and has the pump run until `ravm_take` gives the answer for that sender, which it returns; the gate holds the return until the transaction with the mark is durable. A batch that meets one that is not yet applied (`busy`) is held until that one is, for five seconds at most, and then its caller is told to come again.

**When a call fails.** A call that throws, that is not answered in 30 seconds, or that is refused is made again, with a batch that is asked for anew: after 50 ms, and twice as long after each further failure, up to 30 seconds. After a call that threw, the stub is dropped and the next call has a new one: a stub whose object broke stays broken (§9.1). A batch that is refused as none (`bad_batch`) is reported by both objects, and tried again in the same manner.

**When the object ends.** That a channel is tried again must not depend on another event coming (contract 08 §11.1). Before a call leaves, the object arms its alarm for the time by which the call is given up, unless an alarm is armed for no later; while a channel waits to try again for a second or more, the alarm is armed for that time. The alarm is the one the shard's timers have (§14): it is armed for whichever is first. An object that ends with a call under way, or with records it had no time to send, is brought back by it; the activation finds the records in `outbox`, and they are sent. An alarm that finds the call still under way is put off by a second. When a channel is empty and no pump runs, the alarm is armed again for what is due without it, so that the object is not woken for nothing half a minute after it sent.

**What the shard dropped** of other shards' messages (contract 08 §6.3) is read with `ravm_channels` and written to the log when it grows.

### 23.1 How to run it

`npm run channels -- [carry] [outbox] [cut] [lost] [limit] [cost] [deploy] [SEED] [--save]` (`lost`, `limit` and `deploy` are §27). It makes three shards of its own, with the actors of `cloudflare/runtime/modules/far.rasm`: four gathers, each fed 400 numbers and then `done` from another shard and ending at a number that is not the next; and an actor that monitors a prey of another shard and one that is linked with one, which count what they are told when the prey is ended. All are durable. What each says at the end is held against what the runtime without Wasm gave for the same (`transcript -- channels 400`).

An actor learns the Pid of an actor of another shard in a message, and a host has none to give (contract 07 §3.4). So the script sends the first in a batch of a shard of its own, which has no object: through `POST /shard/NAME/deliver`, which is the call another object makes.

`POST /shard/NAME/network` gives the channels of one memory a list of faults, one for each of their next calls: `lose`, the call is not made; `forget`, its answer is dropped; `twice`, it is made twice; `late`, its batch is given once more after the next that was taken; `hold`, no call is made until the object ends; `cut`, every call is lost until the list is another.

- `carry`: each shard is given faults from the seed, and again after each time its object is ended, which is some ten times while the actors send.
- `outbox`: a shard that holds every call commits 401 messages for another, and its object is ended. Nothing is asked of it after that; the other shard is asked until everything has arrived. Then the other way: the object of a shard with a gather is ended, a feed of another shard is told its Pid, and only the sender is asked, until its call is answered.
- `cut` (issue #169): a shard whose every call is lost for four seconds commits 401 messages for another. The object says which shard it did not reach and since when (`channels.stalled` of `POST /shard/NAME/watch`: the shard, the time of the first call that failed in this memory, and how many have; a shard that refuses a batch counts as one that is not reached); then the calls go through again, of which the sender is told nothing.
- `cost`: without faults, a feed, which sends each number in a turn of its own, and a burst, which sends all in one.

It is a part of the remote suite (`npm run remote`).

### 23.2 What was found

Under `npx wrangler dev` (workerd on a laptop, 2026-12-24), seeds 7, 8 and 9:

- **Everything arrived, each number the next**, with 107 to 124 faults given and eight to eleven objects ended in a run: of 16 to 24 calls 8 to 16 failed, 19 to 29 batches were taken, no channel was left with a record, and no shard dropped a message.
- **An object that is ended with an outbox sends it in its next life**: nothing had arrived when it was ended, nothing was asked of it, and everything had arrived a second later, which is the time its alarm was armed for.
- **A shard that is not in memory takes a batch as the first event of its life**, with an actor to recover first: the sender was answered 0.15 s after the message that began it, and the shard was asked nothing. Before the pump looked for an input that came while it armed the alarm, that batch was taken and not run, and the sender gave the call up after 30 s; the part of the script for it was found to fail then.
- **A channel that is cut and mended loses nothing** (the part `cut`, added with issue #169, seed 7): seven calls failed in the 4.1 s of the cut, nothing had arrived, and the sender named the shard as not reached since the first of them. Everything arrived 2.6 s after the cut was mended, once, with no record left and none dropped: the sender calls again by itself, after the wait its failures had come to, which is 30 seconds at most.
- **A batch carries what the commits before it left.** (The feed of these figures and of the table below sent its numbers in one turn, as the burst did: §27.) 401 messages of a feed left in one call, a batch of 3.8 KB: a pump slice runs many turns before it commits (specification §9.5), so a turn for each message is not a call for each.

In the preview of this change, a Worker on the platform, the same day, as a part of the remote suite (26 s of it; seed from the clock, 86 faults, eight objects ended, everything arrived):

| 401 messages of 1 to 2 bytes, one shard to another | Feed | Burst |
|---|---|---|
| Calls between the objects | 1 | 1 |
| Bytes of the batch | 3,829 | 3,829 |
| From the Pid given to the feed until the gather said it had all | 265 ms | 254 ms |
| Rows the sender wrote, read; its commits | 825, 417; 5 | 825, 417; 5 |
| Rows the receiver wrote, read; its commits | 27, 14; 5 | 27, 14; 5 |

- **A message to another shard is two rows written by its sender** and 9.5 bytes of a batch: the row of `outbox` and its deletion when the answer comes (contract 08 §3). The receiver wrote 27 rows for all 401: a batch is applied in few transactions, and the messages of an actor that takes them in the same transaction leave no row of a mailbox.
- **What is billed** is those rows (§22 has what a row costs) and one request between objects for a batch, not for a message.
- The time is that of the script, with its own requests in it: the call of the herald, and a request to ask the gather. The outbox of an ended object arrived 1.2 s after, and a shard that was not in memory answered its sender in 0.24 s.

### 23.3 What is not there yet

- No actor of the deployment's two shards sends to the other yet: names reach both since §25, and the actors of the test are in shards of its own.
- A shard learns the Pid of an actor of another shard in a message only, and the first such message is the test's: an actor started on another shard is #189, and a name is never found across shards (§25).
- A shard that never answers again keeps its senders trying every 30 seconds for good, each with an alarm, until an operator can declare it gone: decided with #169 (specification §10.4), and not built (#203).
- One stub for each shard an object sends to is kept for the life of its memory; an object that sends to very many shards holds as many.
- The faults are made by the sender, in its memory: a call that the platform itself loses between two objects was not made to happen.
- The alarm is written when a call begins and no alarm is armed for no later, and again when the channel is empty: two writes for a burst of batches. A shard that sends all the time keeps one armed.
- An object that ends with a call under way is brought back by the alarm of that call, 31 s later: the script ends objects with calls under way, and does not wait for that alarm alone.

## 24. The registry in D1 (issue #188)

What is administrative of a deployment is in a D1 database (specification §10.3): the namespace, its shards, its slot table, its modules and its deployments. Before, the shards and the modules were a file of the repository that the bootstrap read, and the slot table was a list in the Worker's code.

**The schema** is `cloudflare/runtime/migrations/0001_registry.sql`:

| Table | What a row is |
|---|---|
| `namespaces` | A namespace: how many slots it has (4,096), the version of the slot table that holds, and its release. A Worker has one, `default`: a tenant has a Worker of its own (D11) |
| `shards` | A shard: its number, the name of its object, its parameters as JSON. It keeps all three for its life |
| `slots` | A range of slots on a shard, under a version of the table. The ranges of a version cover every slot once |
| `modules` | A module file the runtime took: its identity, its size, its key in R2 |
| `release_modules` | A module of a release, in its place |
| `deployments` | Each time a deployment was written: by which version of the Worker, and the release and the table it left |

**Who writes it.** `POST /modules` records a module it kept in R2. `POST /registry` takes a deployment, `{"shards", "modules"}` and, for a slot table, `"slots"`, and writes it in one transaction: shards that are new, a new version of the slot table if ranges are given that are not those that hold, a new release if the modules are not those of the last, and a row of `deployments`. Without `slots` the table that holds is kept. It refuses ranges that do not cover the slots once, a range on a shard the namespace does not have, a shard under the number or the object of another, and a module that was not kept; and, with `if_table_version`, a write when the table that holds is not that version. A shard that is there keeps its parameters: others for it are left out, and said. A transaction whose namespace another wrote since it was read fails as a whole. The bootstrap of a release is the one caller (`scripts/bootstrap.mjs`), and it writes twice: the shards and the modules of `deployment.json` first, then it opens the shards and gives them their modules from what the registry answered, and only when all are open the slot table, so that the gateway sends no name to a shard that is not open. So a deployment is what its registry has. Placement, which would add a shard, is not built (specification §10.6).

**Who reads it.** The gateway, for the shard of a name: the slot of the name, and the object of the shard that holds it. It keeps the table in the memory of its isolate, and when that copy is older than 30 seconds it reads one row, the version; the table is read again only when the version is another. So a new table is used by every isolate within 30 seconds of its writing while the database answers; one that it does not answer goes on with the table it has. A request to the gateway answers with the object it chose (`Ravm-Shard`). A namespace that has no table is answered `503 no_namespace`. A database that fails is answered `503 no_registry` only by an isolate that has no table: one that has goes on with it. `GET /registry` gives what the registry has. A shard reads none of it: the bootstrap tells it which object is which shard (§23), and a message between two actors reads nothing (specification §10.3).

**Migrations** are applied by a release before its deploy (`docs/engineering_setup.md` §7), to the database of its Worker, which it finds by its name or makes. A migration only adds, so the roll back of a release is that of the Worker alone.

### 24.1 How to run it

Under `npx wrangler dev` the database is a file of the state: `npm run dev` applies the migrations to it first (`npx wrangler d1 migrations apply ravm-registry --local`, with the same `--persist-to` as the server when one is given). Then `npm run bootstrap`, and `npm run registry -- [--save]`, which holds what the registry has against `deployment.json`, has deployments that are none refused, writes the same again, and, with `--move`, moves the slot of one name to the second shard and back, asking the gateway until it has chosen the new shard twenty times in a row. A release runs it after the gateway check, for every Worker; with the move for a preview and for staging only, since every name of the slot is asked of the other shard meanwhile.

### 24.2 What was found

Under `npx wrangler dev` (workerd on a laptop, 2026-12-24): the registry had the two shards, the one range and the two modules of the file; each of ten deployments that are none was refused and changed nothing; the same again, and one without a table, were the same table and release; and the gateway chose the second shard for the name after the new table, and the first again after the table was put back. Locally one isolate answers, and the write forgets its copy: the 30 seconds are a matter of the platform, where several do.

In the preview of this change, a Worker on the platform, the same day: the release made the database `ravm-registry-pr-N`, applied the migration and deployed; the bootstrap wrote the registry and opened both shards; the check passed, and the remote suite after it.

- **A new slot table was used 29.8 s after it was written**: the gateway chose the second shard for the name twenty times in a row from then on, which is the age of its copy.
- **The table that was put back was used 0.13 s after**: the isolate that takes the write forgets its copy, and it answered the requests that followed.

### 24.3 What is not there yet

- Nobody is told of a new slot table: the gateway finds it within the age of its copy, while the database answers. A request in that time is sent by the table before. The bootstrap waits that time out after a table that replaces another (§25); a slot that moves leaves its actors behind (§25.3).
- A shard holds no slot table, and needs none: it is asked whether it has a name, never which shard has it (specification §10.3).
- One namespace for a Worker. Several tenants are several Workers.
- The registry does not say what a shard has: a module is given to a shard by the bootstrap, and a shard that runs keeps the module it has of a name (§16). Releases of actor code, and a shard that follows a release, are M8 and M9 (since then: §34, §35).
- Nothing removes a shard, a module or an old version of the table, and nothing changes the parameters of a shard: the bootstrap says when `deployment.json` has others than the registry.
- A roll back leaves the slot table the release wrote. The table of `deployment.json` does not change yet; when it does, a release that fails after its bootstrap is to put the table before back.
- From the first deploy of a Worker with the registry until its bootstrap has written the table, the gateway answers `503 no_namespace`: for a deployment that served before, once, the time from the deploy until its address answers and its modules are kept (the bootstrap writes the table first when its shards are open already, and what it assembles the modules with is built before the deploy); for a new one, the time of the bootstrap. It was not measured: the first release of staging with the registry is the first such.
- A preview has a database of its own, made at its first release and deleted with it: an account has a bound on its databases (ten without a paid plan), which open pull requests count against.
- The check of a migration is by its words (`DROP`, `RENAME`, `DELETE`, `UPDATE`), not by what it does to the Worker before.
- What a read of D1 costs a request of the gateway was not measured by itself: it is one row every 30 seconds for an isolate.

## 25. Names and shards (issue #151)

A shard has its own names, and a name that comes from outside is asked of the shard that holds its slot and of no other (specification §10.3, decided with this). So the same name may be held in two shards by two actors that do not see each other, and only the one in the shard of the slot is found from outside.

`deployment.json` gives the first 2,048 slots to the first shard and the rest to the second, so the names of a deployment are on two objects. The scripts that end or ask the object of a name find it by the registry (`homes` of `scripts/door.mjs`): the gateway check its counter's, the clients those of their tallies, of which six are on the second shard and four on the first.

A new table in the place of another is used by all the gateway's isolates only when their copies of the old are past their 30 seconds (§24). The bootstrap waits 31 seconds after it wrote one, so that what a release runs after it finds one table everywhere the database answered meanwhile.

**A table that moves a slot is written only when asked.** The actors that hold the names of a slot stay in their shard when the slot is given to another, and are not found from outside after. So the bootstrap writes a table that gives any slot to another shard than the table that holds only with `--move-slots`, and fails without it, with the table before kept. A release passes it for a preview and for staging, whose actors are the tests'. A deployment that served before the registry has no table there and had every slot on the object `0`: the bootstrap writes it that table first, and holds the file against it in the same way. A release of production with such a table fails and is rolled back: the table is written by hand first (`npm run bootstrap -- --move-slots`), when it is known that nobody holds a name of the slots that move.

### 25.1 How to run it

`npm run names -- [--save]`, against a deployment whose shards are open (`npm run bootstrap`). It uses two names of `modules/tally.rasm` that are on different shards and that the clients leave alone, `c8` and `c9`:

- `c8` is started through the gateway: the shard of its slot has the name, the other does not, and a request through the gateway finds the tally.
- A tally is started by the slot of `c8` and registers `c9`, whose slot is on the other shard. Its shard has the name; a message to `c9` through the gateway is answered `404 no_actor`, by the shard of the slot.
- `c9` is then started through the gateway: a second actor, on the shard of the slot, which counts by itself while the first keeps the name in its shard.

It is a part of the remote suite.

### 25.2 What was found

Under `npx wrangler dev` (workerd on a laptop, 2026-12-24): all of it as above. `c8` was found on the first shard with what was added to it; `c9`, registered in the first shard, was not found, and the second shard was the one asked; the `c9` started through the gateway counted from nothing. The gateway check, the check of the registry and the clients, with and without the losses, held with their names on two shards.

### 25.3 What is not there yet

- **A slot that is given to another shard leaves its actors behind.** The table of a deployment that served before changes with this: the counter of the gateway check and six tallies of the clients were on the first shard and are now asked of the second, where they are started anew; the old ones stay in the first shard, durable and unreachable by their names. They are the tests' own. For a namespace with actors of a user, a table is only changed for slots whose names nobody holds; moving the actors of a slot is not designed (specification §10.6, #189).
- **While a new table spreads, two isolates may ask two shards for one name** for up to 30 seconds: a `start` in that time may put an actor where the name is no longer asked. The bootstrap waits it out; a table written through `POST /registry` by hand does not.
- **Nothing refuses a registration in the wrong shard.** An actor that registers a name whose slot is elsewhere is told nothing; it is found by Pids and by its shard's actors, and not from outside.
- The names of a request are those the module knows as atoms (contract 02 §5), so the test has the names of `tally.rasm` and no others.

## 26. Placement (issue #189)

A root actor without a name is started on the fullest shard that has room, and is reached afterwards by its address (specification §10.6, decided with this).

**The fill.** A shard's fill is the greatest of three shares, in thousandths: its actors of `max_actors`, what spawning is held against of `shard_bytes`, and what its object stores of 10 GB. The module gives the first two and their caps with `ravm_status`, with the shard's number (contract 07 §3.5; the boundary is number 7 with this), and the object reads `databaseSize`. After a commit and when it goes idle the object holds the fill against the one it last said, and says it to the registry when the two are 50 apart, or when the fill has reached the mark of 750 and the last said had not: one row of the table `fill` (`migrations/0002_fill.sql`), under the shard's number, written only for a shard the registry has under the name the object was told (`h_peers`), so the shards of a test write none. Nothing waits for the write. What was said last is kept in the object's database (`h_fill`), so a later life does not say the same again, and a shard that never said anything is taken as empty.

**The placement.** `POST /gateway/start` takes what `start` takes. The gateway reads the shards and their fill from D1 into a copy that it uses for 10 seconds, orders those below the mark by their fill, the fullest first, and asks the first to place the actor (`Shard.place`). A shard that is at its mark by then refuses, is noted as full in the copy, and the next is asked; one that is not open is passed over. One that has stopped, or whose call fails, ends the placement with that (`503` `stopped` or `unknown`), since it may have spawned the actor first. A shard below its mark that refuses the actor itself (`system_limit`: arguments that do not fit, a durable actor on a shard that is not settled) ends the placement with that refusal. When none is below the mark, those that said they are full are asked, the least full first. At most eight shards are asked for one placement, and `503` `no_room` is the answer when none took it, `503` `no_shard` when none of them said that it is full. The answer to a placement is the serial, the number of the shard, and the address, `SHARD.SERIAL`.

**The address.** `POST /gateway/SHARD.SERIAL/send` gives the message to the actor with that serial (`ravm_send`), and `/request` spawns the request actor with that serial after its arguments (`ravm_spawn` with `about`, contract 07 §3.4), so that its function is given the Pid first. The object of the shard is found by its number in the same copy of the shards, which is read again at once for a number that is not in it.

`deployment.json` has a third shard for this, with 40 actors at most and no slot, marked `"test"`: the bootstrap takes it only with `--test-shards`, which a release passes for a preview and for staging and not for production, where it would be the first shard that root actors without a name go to. The file also has the module `modules/room.rasm`, whose `wait/0` is the root actor of the test and `ask/1` the request about it.

### 26.1 How to run it

`npm run place -- [--save]`, against a deployment whose shards are open, the small one among them (`npm run bootstrap -- --test-shards`). It gives the small shard four actors through the door, waits until every copy of the gateway has read that, and places actors until one goes elsewhere; then it asks and stops actors by their addresses, on both shards, and asks addresses that are of no actor and of no shard. Its actors are durable, since an object that is left idle loses what is in its memory only, and end by themselves after two minutes when a run has died. It is a part of the remote suite.

### 26.2 What was found

Under `npx wrangler dev` (workerd on a laptop, 2026-12-24):

- With four actors the small shard said 100 of 1,000, and each of the next 26 placements went to it. The 31st actor went to another shard, as did the one after, and the registry had the small shard at 750.
- An actor on either shard answered a request by its address. The address of an actor that was stopped was answered `404 no_actor`, for a request and for a message, as was a serial that never was; a shard that is none `404 no_shard`.
- With its actors stopped the small shard said that it is empty.
- A first version of the test had volatile actors, and lost the four of the door in the eleven seconds it waits: an object that is left idle for ten seconds is dropped from memory under workerd, and the next life had none of them. The count of the placements showed it.

### 26.3 What is not there yet

Issue #201 has these.

- **An actor started on another shard from inside a group** is decided in outline and not built.
- **No shard is added without a deploy.** When no shard has room a placement is refused.
- **What a shard does is not in its fill**, only what it holds.
- **A shard that lost its volatile actors with its memory says nothing until it is next in memory**, and is passed over while another has room. That costs nothing but the order; it is asked itself when no other has room.
- **An isolate of the gateway may place by a copy that is up to 10 seconds old.** The mark is kept all the same, since the shard holds a placement against it; what an old copy costs is one call to a shard that refuses.
- **A placement that is asked for again may be made twice.** When the call to a shard fails after the actor was spawned, the gateway asks no other shard and answers `503`; a client that sends the request again starts a second actor, and nobody has the address of the first. A durable one stays and counts in the fill. A request has nothing yet that says it is the same as one before.
- **A report is written once whether the registry took it or not.** A shard the registry does not have under the name it was told says its fill to nobody and takes it as said; it says it again when the fill has moved by a step.
- The fallback to shards that said they are full, and `no_room`, are not in the test: they need every shard of the deployment full.

## 27. Several shards in Durable Objects (issue #190)

The exit criterion of M7 (specification §15) is two-shard and many-shard tests with injected RPC failures and duplicates, in which ordering and exactly-once application hold. It is held natively by the simulation of several shards (`engineering_setup.md` §6.3), and here in Durable Objects, in three ways that complete each other:

| What | How | The network | Held against |
|---|---|---|---|
| The cases across shards | `npm run conformance` | The script: every batch and answer is carried when both shards rest | What the line of each case says, and every answer of every call of the runtime without Wasm (`transcript -- conformance`) |
| The plans of the simulation | `npm run plans` | The script: it gives a shard the batches and answers of the others as the plan has them | Every answer of every call, and the rows of every shard, of the runtime without Wasm (`transcript -- plan`) |
| Shards whose objects call each other | `npm run channels` (§23) | The platform, with faults the sender makes | What each actor says at the end, of the runtime without Wasm (`transcript -- channels`) |

**The cases across shards.** `crates/ravm-wasmtime/tests/suite/` is a suite in the manner of the semantic suite: a case is a function that is given the Pid of a partner of another shard and whose line says how it must end. `across.rasm` has what contract 08 §4 and contract 05 §4 say of two actors in two shards: a message, a monitor, a link and an exit signal, each with a partner that is there, that has ended (`noproc`) and that is lost with the memory of its shard (`shard_restart`), a relation that was removed, and an exit told from either side. `library.rasm` has the standard library across shards: `call:call/3` answered, to an actor that has ended, that ends first, that does not answer in time and that is lost; and a supervisor whose child is an actor of another shard. The runtime without Wasm and the module in Wasmtime run them in `ravm-wasmtime`'s `tests/wasm.rs`, held against each other by every call of both shards; `npm run conformance` replays the tape of each in two objects, after the suites of one shard (§19).

**The plans.** A plan (`crates/ravm-core/tests/common/net.rs`) is what is done to each of several shards and what the network does with their batches and answers: lost, twice, late, into a cut that is mended, and with shards that lose their memory between two steps or at a write. Its tape is the calls of the boundary each shard was given, each with its shard, in the one order they were made. The script gives each shard an object and replays the tape: the steps of a shard up to those of another are one request. A life of a shard is many requests, so `POST /shard/NAME/script` takes `?life=first` and `?life=next`: the instance of a script is kept for the next, and `409 no_life` says that the object lost it meanwhile, after which the tape is replayed from its beginning in other objects. Where the plan loses a shard its object is ended. A tied plan, of two shards and of three, has actors that say what reached them and how often, messages, monitors and links; a wild one, of three, has the world of the simulation of one shard with Pids of every shard.

**The parts of `npm run channels` that are new with this** (§23.1 has the others):

- `lost`: every channel holds records that no call carried (`cut`), with monitors and links that have not arrived, and then a shard computes until the platform moves it, or takes memory until it is reset; left idle for 170 s the shards have only their links and monitors, since an object with a call to make is brought back by its alarm. Then the calls go through and the preys are ended.
- `limit`: a sender of 12,000 messages, each in a turn of its own, and one that sends them in one turn, with every call cut: contract 08 §8 in an object.
- `cost` also sends 10,000 messages, the most a channel holds, for how many a second it carries, and times an exit that is told an actor of another shard, five times for a monitor and for a link.
- `deploy`: two shards send each other a number every quarter of a second while the Worker is deployed anew by the losses of the remote suite (§20), beside which it runs. Each object is replaced by the new version in its own time, so for a while a shard of one release sends to one of the other (specification §11.4).

The clients of §21 use tallies on two shards since §25, by the slots of their names, and the losses of `clients -- --lose` end both objects.

A `feed` of `far.rasm` and of the simulation's world sent its numbers in one turn until this: `YIELD` does not end a turn (contract 05 §2.1), and both said it did. Each now ends its turn at a receive that waits for nothing, so that a batch is cut between the commits of one sender, and a loss between them. The two actors of the simulation's tied world that link, unlink and link again, and that monitor, take the monitor away and monitor again (`fickle` and `peeker` of `tests/common/net.rs`), did their three steps in one commit for the same reason until issue #205. A receive would take a message they are to count, so each step ends its turn at a receive that waits for nothing on a reference of the actor's own, which no message has: a plan can now cut a batch between the link and the unlink, and lose a shard there (`tests/network.rs` holds that each step is a commit).

### 27.1 How to run it

`npm run conformance -- across` for the cases across shards alone; `npm run plans -- [FIRST [COUNT]] [--save]`, the seeds 0 to 9 without numbers; `npm run channels -- [lost] [limit] [cost] [deploy]`. The remote suite of a release (`npm run remote`) runs the plans of three seeds and every part of the channels, `deploy` beside the losses.

### 27.2 What was found

Under `npx wrangler dev` (workerd on a laptop, 2026-12-25):

- **Every case across shards ended as its line says, the same in two objects as natively**: 25 cases, 19 of the semantics and 6 of the library, 6,285 calls.
- **Every plan was the same as the native run**: ten seeds, thirty plans, 135,064 calls in 4,156 requests, 219 lives of shards and 1,023 batches, in 22 s. Every answer and the rows of every shard at the end were those of the runtime without Wasm.
- **A channel at its limit ends the sender that passes it, and keeps what was committed.** With every call cut, a sender of 12,000 messages in turns of its own ended at the 10,001st and the 10,000 before it arrived when the cut was mended, in 0.36 s and nine calls; one that sent 12,001 in one turn ended with none sent. Both as the runtime without Wasm.
- **10,000 messages from one shard to another took 0.45 s** sent in turns of their own, in 11 calls, and 0.23 s sent in one turn, in one call of 102 KB: 22,000 and 44,000 a second, with the script's own requests in the time.
- **An exit was told an actor of another shard in 9 ms** (the median of five; 8 to 10 ms), by a monitor and by a link alike: from the message that ended the one until the other said so, asked every 5 ms.
- **Shards left idle for 170 s lost their memory, all three, and their monitors and links held**: the preys were ended after, and each watcher was told once.
- workerd moved no object and reset none.

In the preview of this change, a Worker on the platform, 2026-12-24, as parts of the remote suite (12 parts, 13 minutes; the conformance run 27 s, the plans of three seeds 76 s, the channels 234 s, of which 170 s are the idle wait):

- **The cases across shards and the plans were the same as the native run**: 25 cases in two objects each, 6,285 calls, and nine plans.
- **A shard that was moved, left idle or reset with records for another lost nothing.** The shard that computed for 3.5 s was moved, with every channel cut and holding records; all three lost their memory in 170 s left alone; the one that took 320 MiB was reset. Each time everything arrived once when the calls went through, each watcher was told once, and no record was left or dropped.
- **Two releases sent to each other.** The deploy of the losses replaced the two objects 187 s after the part began, and for 11 s one was of the old version and one of the new while a number crossed every quarter of a second, each way. Each gather had every number, the next each time, and went on after: 772 and 771.

| One shard to another, on the platform | In turns of their own | In one turn |
|---|---|---|
| 10,000 messages: time, and a second | 0.84 s, 11,900 | 0.89 s, 11,200 |
| Calls between the objects, bytes of the batches | 2, 101,633 | 1, 101,627 |
| 12,001 messages with every call cut | 10,000 kept, the sender ended with `outbox_full` | None sent, the sender ended |
| The 10,000 kept, after the cut was mended | 1.6 s, 11 calls, 207 KB | |

| An exit told an actor of another shard (five times, ms) | Median | All |
|---|---|---|
| By a monitor | 146 | 139, 139, 146, 148, 196 |
| By a link | 129 | 125, 125, 129, 133, 152 |

- **The times are the script's**, from a runner of the pipeline: a request to end the one, the call between the objects, and a request every 5 ms to ask the other. On a laptop, where a request takes a millisecond, the same was 9 ms; what the platform adds is mostly the script's own two requests.
- **A channel carries some 11,000 messages a second** with one sender and one receiver, each message a row written and deleted by a durable sender (§23.2). 401 messages took 0.34 s: a batch is one call whatever it holds, so the time is that of the calls and commits, not of the messages.
- **The limit of a channel is kept in an object as natively**: at the 10,001st record the turn is refused and its sender ends, the records before it stay, and nothing is dropped.

### 27.3 What is not there yet

- The cases across shards are those two actors can show from inside. What needs a hand on the shard is native only (`ravm-core`'s `tests/far.rs`): a record for what is not there, a reason that does not decode, an exit cut into slices, a link that crosses an unlink. The trees of `ravm-std`'s `tests/supervision.rs` with faults injected are native only too; one supervisor with a child of another shard is a case.
- A case that waits for a time is told that it has passed before anything was carried (`tests/suite/README.md`): the cases wait for messages, and what a timeout does beside a channel is not in them.
- The network of a plan is the script. A call that the platform itself loses or repeats between two objects was not made to happen; the faults of `npm run channels` are the sender's.
- A plan's shard that is lost at a write is, in an object, one whose store fails at that write and whose object is then ended (`fuse`): the platform losing an object in the middle of a transaction is §13's.
- Two releases that differ in what they send were not there to deploy: the deploy of the test is the same code under another version. What a release may send the one before it is specification §11.4 and contract 08 §9.
- How many messages a second a channel carries was measured with one sender and one receiver, on one day. Many channels of one shard at once, and a receiver that is busy, were not.
- `max_turn_messages` and `max_monitors` were not driven to in an object (§22.5).


---

## 28. Host calls in a Durable Object (issue #212)

An actor reaches what is outside its shard by a host call through a capability (contract 09). The shard only says what is to be done: a request is a record of `ravm_take` once the turn that asked is committed, and the object makes it and gives the result back as an input (contract 09 §9.4; `cloudflare/runtime/src/calls.ts`, and `#begin` and `#request` of `shard.ts`).

**The resources.** An object is told its resources before it is opened, as the input of `ravm_resources`, and what stands behind their names, which the shard is not told: `POST /shard/NAME/bind` takes `{"NAME": {"binding": …, "headers": {"Header": {"secret": …, "prefix": …}}}}`. A binding is one of the Worker (an R2 bucket, a D1 database, or for `http` a service that is called in the place of the network; one that is left out is the network), and a header the host adds is a secret of the Worker after a prefix. Both are kept in the object's database beside what it activates itself from (the tables `h_resources`, the input, and `h_bound`, the bindings as JSON: the names of secrets, and no secret), in the commit of its opening, and every life is given them. A shard of `deployment.json` is given those of the registry, by the bootstrap (§29). The Worker has a database for the resources of kind `d1`, apart from that of the registry (the binding `DATA`, `ravm-data`), which a release finds or makes as it does the registry's.

**A request.** The pump takes the records after every commit. A request waits in the object until it is one of the six that are under way at once (what the platform lets an event hold open of connections; the others wait, and their time runs), and then:

1. The alarm is armed for two seconds on, unless one is armed for no later: an object that ends with the request under way is brought back by it and activates the shard, whose recovery gives the request to the object again, or answers it `interrupted` if it was marked begun (contract 09 §5.3). Without it the object would come back at the request's time, which the shard's next timer counts.
2. A request that is made once at most (`d1.query`, and `http.fetch` with a method that writes to a resource that is not `keyed`) is marked begun (`ravm_begun`), and the commit of the mark is waited for.
3. The request is held against the resource as the object has it (kind, rights, scope), and made. `http.fetch` sends the URL only if the platform writes it as the bytes that were checked, does not follow a redirect, adds `Idempotency-Key` to a method that writes (the id of the object, then the key of contract 09 §5.1) and the headers of the resource; `r2.*` and `d1.query` are calls of the binding.
4. The result is an input (`ravm_result`), and its commit is waited for. One the shard does not take as a term is given again as `{failed, …}`, so that the actor is not left without its reply.

A request the shard says is no longer wanted (its actor ended, or its time passed) is dropped: a fetch is aborted, and the result of anything else is not given. An instance that is dropped takes its requests along; nothing of a request is kept by the object itself.

**What the platform makes of the contract.**

- D1 gives the rows of a statement as objects, so `columns` are the names of the first row: a statement that gave no row has no columns, and two columns of one name are one. A number of a row that is whole is an Integer, whatever the type of its column.
- An Integer of a row past 2^53 is given by the platform as the number nearest it, which is no term: the result is `{failed, …}`. The rows of a statement are held against 1 MiB as they are read, by their texts and blobs, and a result past it is `too_large`: the platform has read it by then, since it gives a statement's rows at once.
- An answer of `http.fetch` whose body is lost while it is read is `{failed, …}`, since the service answered; `unavailable` is for a call that did not come back at all, of which the platform does not say whether it was sent. A request with a header `Host` is `invalid`.
- A call of a bucket or a database cannot be ended. One that is no longer wanted is left to end by itself, and holds no place among the six meanwhile.
- What D1 throws is `{failed, Text}` with what it said, whether it refused the statement or could not run it: nothing tells the two apart, and what was asked may have happened.
- An answer of `http.fetch` or an object of `r2.get` past 1 MiB, the most `max_message_bytes` may be, is `too_large` without being read to its end; one below that and past the shard's own `max_message_bytes` is so by the shard. A part of an object (`offset`, `length`) is held against the object's size first, with a call of its own: one that begins at or past the end is no bytes. The part is read only of the object that was measured (by its ETag), and the two calls are made again, three times at most, when the object was written between them.
- A header the resource is said to add and the object was given nothing for is `unavailable`, as one whose secret is not set: the service is not asked without its credential.
- A binding that is not there, and a header whose secret is not set, are `unavailable`: the service was not asked.

### 28.1 How to run it

`npm run hosts -- [--save[=AS]]`, against `npx wrangler dev` or a deployment; it is a part of `npm run remote`. Its shards are its own (`hosts-…`), opened with three resources: `data` (the binding `DATA`), `files` (the bucket of the modules, under `hosts/RUN/`) and `web` (the entrypoint `Echo` of the Worker, `ctx.exports.Echo`, with a header from `RUNTIME_TOKEN`; it answers with what it was asked and is reached by nothing from outside). Its actors are of `modules/calls.rasm`: started with `ravm_start`, durable, each makes the calls it is told one after the other and keeps the replies, which a request reads. `POST /shard/NAME/mishaps` has the object do something to the next requests, for the test: answer without the service, wait 400 ms before it, give the result a second time, and end itself at a step.

### 28.2 What was found

In the preview of this change, a Worker on the platform, 2026-12-25, as a part of the remote suite:

- **The replies are what the services gave.** An object written, read whole, in part and past its end, listed whole, with a limit and from a key, deleted, and then `not_found`; a row written with an Integer, a Float, a text, a blob and NULL and read back the same, and a statement the database refuses as `{failed, …}`; a `GET` sent as asked without a key, a `POST` with its body and a key, both with the header of the resource, a 404 and a redirect each as its status. 20 requests of three actors in 4.2 s, of which 6 were begun first.
- **The runtime without Wasm, given the same results, ends with the same replies** (`transcript -- hosts`, for the requests of the bucket) and asks for the same.
- **One reply each**: `unavailable` for a service that was not reached; one reply for a result given twice, the second answered 0; `timeout` for a request that was held back past its time, which the object dropped.
- **The object ended at every step of a request, and its alarm brought it back** 2.1 to 3.7 s after the start, with nothing asking it meanwhile. A request that may be made again (`r2.put`, then `r2.get`) was made again and answered, wherever the object ended: when it was taken, when the service had answered, when the result was given and not committed, and when it was. A statement of `d1.query` was made in the next life when the object ended before the mark; when it ended at any step after the mark and before the commit of its result, the next life was not given the statement, and its actor was answered `interrupted`. Its row was there once when the service had been asked, and not at all when the object ended between the mark and the call.
- **Sixteen requests of eight actors, each held back 400 ms**: six under way at most, the others waiting, all answered.

| One request, of twenty in a row by one actor | By the clock of the script (ms) | Commits | Rows written |
|---|---|---|---|
| `r2.put` of 1 KiB | 653 | 2.5 | 7.8 |
| `r2.get` | 204 | 1.6 | 5.2 |
| `r2.delete` | 227 | 1.6 | 5.3 |
| `d1.query` (`SELECT 1`) | 54 | 2.2 | 5.6 |
| `http.fetch` of the entrypoint | 49 | 1.2 | 4.6 |

- **A request is one commit, and one that is made once is two**: the turn that takes a reply asks for the next, so its commit is that of the result too, and the mark of a request that is made once is a commit of its own before the service is asked. The fifth of a commit more is the start and the reading. The rows are those of the durable actor and of its request (`host_call`, contract 09 §7.2), written and deleted. Against `npx wrangler dev` on a laptop every kind but `d1.query` was 1.2 commits; the bucket's were more on the platform, where its calls take long enough for the alarm of two seconds to ring between them. What a ring commits was not looked into.
- **An immediate call** (contract 09 §4.1) is made in the instruction and has no request, no commit and no row of its own. What one takes is measured since issue #217 by an actor that makes it many times in a row (`often/3` of `calls.rasm`), beside one that only loops as often, each timed by the script from its start until the shard rests, the least of three. Under `npx wrangler dev` (29 December 2026): a turn of the loop 1.0 µs; `clock.now` 0.20 to 0.24 µs more, of 200,000; `random.bytes` of 32 bytes 1.1 µs more; `log.write` of a line of 64 bytes 190 to 240 µs, of 5,000 (and of 20,000 in a run by hand), which is the console of `wrangler dev`. What the platform gave is §36.2.
- **The time is the service's.** On a laptop, where a service is a file, a request took 3 to 5 ms: that is what the object adds. On the platform a call of the bucket took 200 to 650 ms, of the database and of the entrypoint some 50 ms, each with the commits around it.

### 28.3 What is not there yet

- A bound on what `d1.query` reads: the platform gives the rows of a statement at once, so a result of tens of MiB is in the object's memory before it is answered `too_large`. A statement cannot be run a second time with a limit, since it is made once.
- A service that knows keys (`keyed`): no request was of the class Keyed, and what the host does with one whose resource is not `keyed` any more (`interrupted`) was not run.
- `http.fetch` over the network: the service of the test is an entrypoint of the Worker, by a binding. A URL the platform would write otherwise, and a body past the bound, were not sent.
- A request that is under way when a release replaces the object is one that ends with its object, as at any step above; it was not run beside a deploy.
- The window between the commit of a turn and the alarm that guards its requests: an object lost in it comes back at the time of the request, or with the next event, and not after two seconds.
- `container.request` (contract 09 §4.6) is §31, and `sandbox.*` §30.

---

## 29. Keys, entries and the resources of a deployment (issue #211)

What contract 09 §2.6 and §8 need of a deployment of Durable Objects: where its resources and entries are kept, who gives a shard its resources, and who may ask the gateway for what.

**Where they are.** The registry (§24) has three more tables (`migrations/0003_capabilities.sql`): `resources`, `entries` and `keys`. `deployment.json` has the first two, and the bootstrap writes them with the shards: a list in a write takes the place of the one before, and a write without one keeps it. A resource is written with what stands behind its name, the binding of the Worker and, for a header the host adds, the name of a secret of the Worker and a prefix; the registry refuses a header that is given anything but such a name, and a list that `ravm_resources` would not take, which it asks an instance that opens nothing. A key is written by `POST /keys` with the SHA-256 of its secret. Neither a secret of a key nor one of a service is in the registry or in the repository.

**Who gives a shard its resources.** `POST /shard/NAME/resources` has the Worker read the resources of the registry, put them into the input of `ravm_resources`, and give them to the object, which keeps them in `h_resources` and `h_bound` (§28): the tables it activates itself from. The bootstrap does it for every shard, before it brings the shard into memory. So a life that begins after has the list, an opening too; a shard that runs keeps the list of its life until that ends, as contract 09 §2.4 says, and the object holds the requests it makes against the new one at once. Nothing ends an object for a new list: a deployment that must have it sooner ends the object.

**The gateway.** It finds the key of a request by the SHA-256 of its bearer token, in a copy of the keys that an isolate holds for 10 seconds, and the entry a body names in a copy of the entries beside it; one that the copy does not have is looked for in D1 at most once a second. What the key allows is settled before a shard is found. A start through an entry is `ravm_start`, with the names the entry grants, and its answer says how many were left out; a request through an entry is the same call with an actor that is not durable.

### 29.1 How to run it

`npm run keys -- [--save[=AS]]`, against `npx wrangler dev` or a deployment that was bootstrapped with `--test-shards`; it is a part of `npm run remote`. It makes four keys with secrets of its own run and takes them away at the end, and uses the entries of `deployment.json` that are marked `"test"`, of the module `modules/keeper.rasm`: a keeper that is granted the resource `notes`, the bucket of the modules below `keys/`. `npm run registry` holds the resources and the entries of the registry against the file, and has lists that are none refused.

### 29.2 What was found

Run against `npx wrangler dev` and, as a part of the remote suite, against the preview of the pull request (26 December 2026), where it took 43 seconds.

- **Without a key nothing is answered, and beyond a key nothing is asked.** A request with no token, with a secret that is no key's, or with one shorter than a key's is `401`. Fourteen requests beyond their keys are each `403`: the registry, the keys and the door of a shard by a key that is not the deployment's; a start by a module and a function, through an entry the key does not list, and by a key that starts nothing; a message and a request to a name outside the key's prefixes, a request through an entry it does not list, a name by a key of addresses and an address by a key of names. An entry the deployment does not have is `404` `no_entry`, for a key that may ask for it.
- **An entry grants.** A keeper that was started through the entry with the bucket puts and gets by its capability, and the start says that nothing was left out. One that was started through an entry without the grant answers `absent`: it was given an empty map. A request through an entry that grants the bucket to the request itself reads the object, and the resource that entry names and the deployment does not have is left out of its map without a failure. A message that is written as a capability is `400` `bad_term`.
- **The capability is good in the next life.** The object of the keeper was ended, and the next request was answered with the object the keeper had put, and a put after it with `{ok, true}`.
- **A resource that is taken away.** With the list of the registry written without the bucket and given to the object, which ran: the next get was answered `{error, denied}`, by the host, since the shard still had the list of its life. With the object ended, the keeper's call raised `denied` in the next life, and the keeper ended with it; a request through the entry that grants the bucket was given a map without it. With the bucket declared again and a keeper started again, the object that was put at the beginning was read: the name had its capability still.
- **A key that is taken away** was refused with `401` eleven seconds later.
- **What a key costs** was not seen beside a request. On the preview, thirty rounds of the same request, a get of the keeper, which reads an object of R2: by a key 255 ms at the median (240 at the least, 305 at the ninth decile), and by the token of the deployment 253 ms (237, 301). The copy of the keys is in memory, and the lookup is a SHA-256 of the token.

### 29.3 What is not there yet

- A key's secret is made and kept by whoever makes the key: nothing here issues one, rotates one, or says when one was last used.
- A key that is taken away is good for up to 10 seconds more, in an isolate that has its copy, and for up to a minute where the registry is not reached; after that minute a request that needs the keys or the entries is `503` until it is.
- The names a key may reach are held against the name a request is sent to, which chooses the shard, and not against what the function of its entry then does: it runs with the arguments of its caller, and can find any actor of that shard (contract 09 §8). An entry whose function takes a name as an argument, as those of the test do, is one for callers that may reach every actor of the shard.
- The rights of a key are entries and prefixes of names. A limit on how much a key may ask, by time or by cost, is not there.
- A resource of `deployment.json` is the same for every shard of the namespace, and its headers come from secrets of the Worker: a secret for each tenant is a Worker for each tenant (D11).
- A shard that is added between two bootstraps has no resources until the next one.

---

## 30. The sandbox through a capability (issue #218)

A sandbox is a Linux user space in a Durable Object of its own (the component `sandbox/`; contract 09 §4.5). An actor runs a command in one, and reads and writes its files, by a host call through a capability of kind `sandbox`, which names the sandboxes whose names begin with its scope. The object of a shard makes such a request as it makes the others (§28): after the commit of the turn that asked, six at once, with its alarm armed, and for a command of a sandbox that knows no key after the mark that it was begun.

**How the object reaches a sandbox.** By a binding of the Worker to the sandbox's class (`{"name": …, "class_name": "Sandbox", "script_name": …}` beside the binding of the shards), which the resource names (`POST /shard/NAME/bind`, or the `binding` of a resource of `deployment.json`). The object of a sandbox is found by the name the actor gave, as the sandbox's own Worker finds it, and is called by its methods: `exec`, `execStored`, `fileRead` and `fileWrite`. So nothing of it goes through the door of the sandbox's Worker, and its bearer token is not needed: who may reach which sandbox is the capability, and the binding is the deployment's.

**What becomes the reply** (`sandboxed` of `calls.ts`):

| The sandbox | The reply |
|---|---|
| A command that ended, was ended by a signal, reached its limit of instructions or its deadlock | `{ok, #{status, code, stdout, stderr, truncated}}`; `stdout` and `stderr` are each cut to half of 1 MiB less 1 KiB, and `truncated` is `true` then |
| A file read, a file written | `{ok, Bytes}`, `{ok, true}` |
| `no_file` | `not_found` |
| `too_large` (a file past what the sandbox reads at once, or past 1 MiB) | `too_large` |
| `invalid_path`, `invalid_arguments`; a command or its input that is no text | `invalid` |
| `image_missing`, `not_available`; the object did not take the call (`overloaded`) | `unavailable` |
| `no_room`, and any other code (`too_late` of a command that reached the sandbox past its time) | `{failed, Code}` |
| The object was ended for its memory | `{failed, out_of_memory}` |

**A sandbox lost under a call.** The platform ends an object under a request (a deploy, a reset; the sandbox's specification §7 has how often), and what it had stored outlives it. The call then throws, and the object of the shard takes a new stub, since one that failed stays broken, and:

- reads or writes a file again, three times at most, half a second and a second apart, and answers `unavailable` after them;
- asks the sandbox what is known of a command that is made once at most (`execStored`, with the key of the request, which the sandbox was given as the command's identifier). Nothing stored and nothing done outside the sandbox: the command is run again, as the sandbox's own Worker does. Anything else is `interrupted`: the changes are there, the output is lost, and the command is not run twice;
- sends a command of a `keyed` resource again with its key, and takes what the sandbox answers: what came of the first run, or `unknown_exec`, which is `interrupted`.

The object of the shard may be ended meanwhile too. Its alarm, set for two seconds after a request is begun, brings it back, and the recovery gives it the request again or answers it `interrupted` if it was begun (contract 09 §5.3): a command of a sandbox that knows no key is then not run again, and one of a `keyed` sandbox is asked again with the same key.

**The stand-in.** The class `Stand` of the Worker (`src/stand.ts`, the binding `STAND`) has the four methods, files that last and a handful of commands (`echo`, `cat`, `count`, `put`, `spin`, `wait`, `print`, `exit`), and keeps the keys of its commands as §4.5 of the contract asks of a `keyed` sandbox. It can be told to be lost at a step of its next calls (`POST /stand/NAME/troubles`: `lose-before`, `lose-after`, `outside`, `memory`), which the sandbox itself cannot be made to do at a chosen time. It is reached by the door of the tests alone, and is no part of a deployment's resources.

**The sandbox itself.** The Worker binds the class of the sandbox's own Worker too (the binding `SANDBOX`, to the class `Sandbox` of the script `agentexes-sandbox`, which is therefore deployed first; `sandbox/worker/`). That class keeps the key of a command with what came of it since 26 December 2026 (the table `kept`, written with the command's changes; the sandbox's specification §7), so a resource of it may be declared `keyed`. A sandbox of a test (`sb-…`, and no other) is deleted by the door `POST /sandbox/NAME/clear`. The sandbox gives the output of a command as text, so bytes that are no UTF-8 arrive as U+FFFD.

### 30.1 How to run it

`npm run sandbox -- [--save[=AS]]`, against `npx wrangler dev` or a deployment; it is a part of `npm run remote`. Its shards are its own (`sandbox-…`), opened with two resources of the stand-in under a prefix of the run: `box`, which knows no key, and `kbox`, which does. Its actors are those of `modules/calls.rasm`. With `--binding=SANDBOX --real` the resources are those of the sandbox's own class and the commands those of a shell: the parts that lose the sandbox at a chosen step are left out, and the object of the shard is still ended under a command, which computes then, since a sleep in a sandbox takes no time of the world (`--loop=N` is the turns of a shell's loop for a second, 5,000 in local `workerd`). `npm run remote` runs both, the second as its part `sandbox-real`. Locally the sandbox's Worker runs beside this one (`npx wrangler dev --local --port 8799` in `sandbox/worker`, with its image put in its bucket), and `wrangler dev` here finds its class.

### 30.2 What was found

On Cloudflare, 26 December 2026, by the remote suite of a preview (the Worker of pull request #230, the sandbox's Worker of that day), nothing wrong in either part.

| A call, from the actor's request to its reply (20 of each) | The stand-in | The sandbox |
|---|---|---|
| `sandbox.write` of 1 KiB | 28 ms | 92 ms |
| `sandbox.read` of it | 20 ms | 41 ms |
| `sandbox.exec` of `echo hi`, made once | 30 ms | 53 ms |
| `sandbox.exec` of it, of a `keyed` resource | 31 ms | 45 ms |

A command that is made once has a commit more in the shard, for its mark (2.2 commits a call against 1.2), and 5.6 rows written against 4.6. The stand-in's figure is what the call itself takes between two objects; the rest of the sandbox's is its own (a file system and a shell). The first call of a new sandbox reads its image and is not in these: three calls of one took 1.5 s together.

- **The sandbox lost** (the stand-in, at each step, of a resource that knows no key and of one that does): one reply for each command, and its count of runs 1 every time; 16 requests taken, 16 answered, none late.
- **The object of the shard ended under a command.** The stand-in: back after 2.3 s, the command of the resource without a key answered `interrupted`, that of the `keyed` one with what came of its first run. The sandbox itself, under a command that computed for some seconds: the same two answers, 8.5 s and 7.8 s after the request, the command run once.
- **Two sandboxes that compute.** A quick command of one sandbox was answered after 1.1 s while a command of another computed for 6.5 s: on Cloudflare the one does not wait for the other, as in local `workerd` it does (§30.3). With the stand-in, whose long command waits and does not compute: 0.3 s beside 4.1 s.

### 30.3 What is not there yet

- **The sandbox lost at a chosen step.** Only the stand-in can be told to be lost; the sandbox's own class is held by its smoke test (`sandbox/worker/smoke/keyed.mjs`) and by the shard ended under its command.
- **Two sandboxes that compute.** A command computes without a return to the event loop, and objects of one class may share a thread: in local `workerd` a quick command of one sandbox waited for a long one of another. Cloudflare did not have it wait (§30.2), which is one run and no promise.
- The grants of the sandbox's tools on other systems: no command of an actor is passed one (contract 09 §4.5, §12).
- Checkpoints, transfers, the store and the deletion of a sandbox are not host functions: a program reaches them by the guest's own commands, and a deployment by the sandbox's Worker.
- A command cannot be ended: one that is no longer wanted runs to its end in the sandbox, and its result is dropped.

## 31. Containers through a capability (issue #213)

A Container is where work goes that is too heavy for an isolate or needs programs an isolate has not (specification §12.3; contract 09 §4.6). An actor makes a request of the server in one, as one of HTTP, by a host call through a capability of kind `container`, which names the Containers whose names begin with its scope. The object of a shard makes such a request as it makes the others (§28).

**How the object reaches a Container.** A Container belongs to a Durable Object class of the Worker (`"containers"` of `wrangler.jsonc`: the class and its image), and there is an instance for every object of that class. The class is `Vessel` (`src/vessel.ts`, the binding `VESSEL`), which a resource names as its binding. Its object is found by the name the actor gave and has one method, `request`: it starts the instance when none runs (`ctx.container.start`, without a way to the Internet), asks `GET /health` of the port 8080 until the server answers, has the instance end when it is left alone for a minute (an alarm of the object, set once for the time alone; §33.2), and hands the request on. An instance that ends by itself is seen (`monitor`), and one whose request failed is asked for its health before the next. The object stores one thing: which of its instances a request with a key was sent to (the table `sent`, a number that is counted up at every start), until a minute past the time of the request. Nothing of the package `@cloudflare/containers` is used: the API of the object is enough, and the package is marked as deprecated.

**What becomes the reply** (`contained` of `calls.ts`):

| The Container | The reply |
|---|---|
| The server answered, with any status | `{ok, #{status, headers, body}}`, as of `http.fetch` |
| The body of the answer is past 1 MiB | `too_large` |
| The instance did not start in 30 s or by the time of the request; the resource has no binding, or a header it adds has no secret | `unavailable`: the server was not asked |
| A method, a body or a header the platform does not send | `invalid`, before an instance is started |
| The object of the Container was lost under the request | Made again for a `GET` or a `HEAD`, and with its key for a `keyed` resource, three times at most; `interrupted` for a request that is made once |
| The instance ended under the request | Made again for a `GET` or a `HEAD`, by the new instance; `interrupted` for a `keyed` resource, whose key the new instance never saw; `{failed, Text}` for a request that is made once: it was sent |
| A request with a key that was tried and cannot be tried again | `interrupted`, and not `unavailable`: it may have been made |

**The object of the shard ended under a request** is the exit criterion of M8 (specification §15). Its alarm, set for two seconds after a request is begun, brings it back, and the recovery gives it the request again unless it was begun as one that is made once (contract 09 §5.3). The instance has gone on meanwhile: a `GET` is made a second time, a request of a `keyed` resource arrives with the key of the first and is answered with what came of the first, and one that is made once is answered `interrupted` and was made once at most (in the runs below once: the object was ended after the request had left).

**Nothing in a Container lasts.** An instance that ended starts from its image, and the keys its server knew are gone with it. So a `keyed` request whose instance ended is not given to the new one, which would make it a second time: it is `interrupted`, and the program decides. A Container whose work must be found again after its own end keeps it elsewhere.

**The image** of this Worker is the server of the tests (`container/`: Node on Alpine, some 50 MB), which says what it was asked, counts, waits and computes. `wrangler deploy` and `wrangler dev` build it, so both need Docker, and a release has every instance on a new image at once (`--containers-rollout=immediate`). A release names the Container after its Worker (`NAME-vessel`), and the job that removes a preview deletes it by that name.

### 31.1 How to run it

`npm run containers -- [--save[=AS]] [--starts=N]`, against `npx wrangler dev` (with Docker running) or a deployment; it is a part of `npm run remote`. Its shards are its own (`containers-…`), opened with three resources of the binding `VESSEL` under a prefix of the run (`vs-RUN-`): `tank`, which knows no key, `ktank`, which does, and `rtank`, which may only be read. Its actors are those of `modules/calls.rasm`. An instance of a test is ended by the door `POST /vessel/NAME/stop`, which takes a name of a test alone (`vs-…`).

### 31.2 What was found on Cloudflare

From the previews of the pull request (26 December 2026; an instance of `lite`, the image of the tests), four runs of the suite, of which the last had every part right.

| | Found |
|---|---|
| The first requests of a new Container: ten, with its start | 1.5 to 2.6 s for all of them |
| A request of an instance that runs, by an actor: `GET`; `POST`, made once; `POST` with a key; `POST` of 8 KiB | 50 to 78 ms; 44 to 77 ms; 64 to 86 ms; 69 to 93 ms (each the mean of twenty, in three runs). 5 to 9 ms under `wrangler dev` |
| The object of the shard ended under a request of 3 s | Back after 2.1 s in every run. The `GET` answered after 8.2 s, made a second time; the `POST` with a key after 6.3 s, with what came of the first, counted once; the `POST` made once `interrupted` after 5.2 s, counted once |
| An instance ended under a request | The `GET` answered by a new instance; the `POST` with a key `interrupted`; the `POST` made once `{failed, "Error: Network connection lost."}` |
| A start right after the instance of the same object was ended | 1.4, 12.8 and 25.8 s in the run that had them: far longer than a first start |
| An actor answered while a request of another computes for 4 s | After 0.16 to 0.26 s |

- **A start after an end is slow, and not as `wrangler dev` has it** (0.25 s there). Within a second of `destroy`, the platform takes 1 to 26 s until the new instance answers, and a port that was taken before the instance listened never came to answer: in the first runs the request waited its 30 s and was `unavailable`, and the next one, with a port taken anew, was answered at once. So the object takes the port at every try of the health (`#ready` of `vessel.ts`). An instance that slept after a minute alone and is asked again is in §33.2.
- **A call costs some 50 ms more than under `wrangler dev`**, the way from the object of the shard to that of the Container and into the instance. A statement of D1 costs the like (§28.2).
- The requests of the table are of one instance. Many instances at once, and what a start takes with a large image, are not measured.

### 31.3 What is not there yet

- The hand-over from a sandbox is §33.
- **One image.** Every resource of kind `container` names the one class of this Worker. A deployment with several kinds of work has a class for each, which is a line of the configuration and a subclass.
- **The size of an instance** is that of the configuration (`lite`: 1/16 of a processor, 256 MiB), for every request.
- **A rollback** of the Worker (`wrangler rollback`) does not bring back the image before.
- A request cannot be ended: one that is no longer wanted runs to its end in the Container, and its answer is dropped.

## 32. What the remote suite writes

Rows written are what a deployment on Workers Paid is billed for first: 50 million a month are included, and a million more is a dollar, where a million rows read is a tenth of a cent. On 26 December 2026 the account had written 59 million in ten days and its Durable Objects were stopped at the limit of its spending, twice. Nothing ran but the suite: the deploy workflow had ended 168 times in six days, most of them with a run of it.

What a run writes, counted under `wrangler dev` (every statement of `store.ts`, summed over the objects; without the part `sandbox-real`, whose rows are the sandbox Worker's, and without the deploy of the losses):

| Part | Rows written |
|---|---|
| `conformance` | 343,807 |
| `channels` | 187,974 |
| `plans` | 9,986 |
| `hosts` | 4,452 |
| `losses` | 4,244 |
| `sim` | 3,695 |
| `containers` | 2,938 |
| `sandbox` | 2,474 |
| `pump`, `clients`, `clients-lose`, `keys`, `place`, `replay`, `names` | 6,345 together |
| `clients-upgrade` (since issue #217, not in the sum below) | Not counted as these were: the chain's upgrade alone is some 2,000 (§36.2), and its 1,001 durable actors are started and stopped beside it |
| All | 565,915 |

- **The conformance run** is 510 cases, each in an object of its own that stores the library again: opening a shard writes 222 rows, and a case 674 on average.
- **The channels** are driven to their limits and timed, which is many records, each a row or more.
- A hundred runs are the 57 million. No object that writes by itself between runs was looked for, since the objects were stopped; the count needs none.

So the pipeline leaves out what a change does not call for (`scripts/light.mjs`, `docs/engineering_setup.md` §7): a preview runs the conformance run and the channels only for a change to what they hold, which leaves some 34,000 rows, and staging runs no suite for a merge that changed nothing of the runtime. Not done: a conformance run whose cases share the library of one object.

That left a change to the core crates with the whole suite at every push and once more at its merge: the pull request of the releases (#246) ran it twice as a preview, a third preview was stopped by hand, and staging ran it again, some 1.7 million rows for one change. Three more rules of the same script, since:

- **A preview runs what came since the last preview that passed.** The paths are those between the last commit of the branch whose job "Preview" passed and this one, when there is such a commit: a push that mends one file of the Worker runs the parts that file calls for, and one that only brings `main` in, with nothing of the runtime, runs no suite. The first preview of a pull request, and every one until one passes, is held against `main` as before (a branch whose name an earlier pull request had is held against that one's last commit that passed).
- **A preview runs 50 of the cases of the conformance run** (`--sample=N` of `conformance.mjs`, chosen by the name of the Worker, so the same at every push of a pull request and others for the next; the examples of durable actors always). Every case runs through the same module in Wasmtime on every pull request (`tests/wasm.rs`), so what an object adds is its store under the cases, which 50 of them use as 510 do. At 674 rows a case that is some 34,000 rows in the place of 344,000. Staging runs them all.
- **Staging does not run again what the preview ran.** When the tree of a merge is the tree of the last commit of its pull request (a branch that was up to date, squashed), that commit held all of `main` as it was before the merge, and its preview passed, staging runs the conformance run alone, in full, and that only for a change to what it holds. A merge for whose last commit no preview passed has the suite as before. So the lists of `light.mjs` alone now say whether the conformance run and the channels are run for a change, where staging ran both for any change to the runtime: they name the crates, the object of a shard and its door, and how the module and the Worker are built and released, and a path that one of the two goes through is added there.

A change to the core crates is then some 256,000 rows as a preview (the channels with it, since the shard is what they go through) and 344,000 at staging, about 600,000 for the pull request where it was 1.1 million and more with every push. What it gives up: a case of the conformance run that fails in an object alone, and is not of the sample, is found at staging, after the merge; and the losses and the channels are run on the Worker of the preview and not on staging's for such a merge, so nothing but the checks of a release runs over the objects the release before left on staging. Not done: staging holds a merge against the commit before it alone, so a staging run that was stopped leaves its change to the next, which may call for less. The label `full-suite` on a pull request has its previews run everything, and a version is released from a commit for which all of it ran: the workflow started by hand on `main` runs the whole suite on the staging Worker (the check "Full suite"), and the job of a version tag does not begin without it.


## 33. From a sandbox to a Container (issue #213)

A sandbox says when work does not fit it (contract 09 §4.5: `no_room`, `out_of_memory`, or how full it is), and the work then goes to a Container. The two exchange files: the transfers of the sandbox, of 16 MiB at most, and its store, for what is larger (`sandbox/docs/sandbox/specification.md` §5.7, its contract 03). Both are objects of the bucket of the sandbox's Worker, under the sandbox's name.

**How a Container reaches them.** A Container has no binding, and its instances are started without a way to the Internet. What an instance asks of the host `sandbox.files` by HTTP, the platform routes to an entrypoint of the Worker (`ctx.container.interceptOutboundHttp`, which the object of the Container calls before the first request that may ask for files, and again in each of its lives; `Files` of `src/files.ts`). The entrypoint is made for one sandbox, the one of the instance's name, and answers from the bucket (the binding `FILES`, the bucket of the sandbox's Worker): `GET`, `PUT` and `DELETE` of `/transfer/NAME` and `/store/NAME`, a body passed on as it arrives, in either direction, and refused before anything is written when it is past what the sandbox allows (a transfer of more than 16 MiB, more than 32 transfers, a store past 1,024 MiB or 1,000 objects: the bounds of `sandbox/worker/src/transfers.js` and `store.js`, which are written a second time in `files.ts`). An instance that was not given the files finds no such host. The platform bounds the body of one request an instance sends out at 100 MiB.

**Who is given them.** A resource of kind `container` names the bucket beside its binding (`"files"` in `deployment.json` and in `POST /shard/NAME/bind`; the column `files` of the registry). A Container and a sandbox of one name belong together, so the scope of such a resource is a scope of sandboxes too (contract 09 §4.6). An instance keeps the route until it ends: one that was started through a resource with files and is then asked through one without still has it.

**The way** is three calls of an actor, with what it holds between them in its own state: `sandbox.exec` with a command that ends in `transfer put NAME` (or `store-put`), `container.request` of the Container of the same name, whose server reads the file, works and puts its result, and `sandbox.exec` with `transfer get NAME`. A result past what a transfer holds is put in the store by the Container, and read by the sandbox in parts (`store get NAME OFFSET LENGTH`, 8 MiB at most in one). Nothing moves by itself: the host does not start a Container when a sandbox refuses.

### 33.1 How to run it

`npm run handover -- [--real] [--sizes=1,10,100] [--no-sleep] [--save[=AS]]`, against a deployment; it is a part of `npm run remote`, with `--real`. Its shard is its own (`handover-…`), with two resources of the binding `VESSEL` under a prefix of the run (`sb-RUN-`), `tank` with the files and `bare` without, and with `--real` the sandboxes of the binding `SANDBOX` under the same prefix. The server of the tests puts, reads and deletes files of a size (`/make`, `/take`, `/drop`), reads a transfer and puts its bytes as another (`/work`), and makes the same bytes without a file (`/local`). The files of a test are deleted by the door `POST /files/NAME/clear`, which takes a name of a test alone.

Under `npx wrangler dev` an instance asks the files of the Worker on the address of the Docker bridge. A firewall of the machine that drops what comes from the bridge (as `ufw` does by default) leaves such a request without an answer, and the part needs a rule for it (`ufw allow in on docker0`); the parts without files run as they are.

### 33.2 What was found on Cloudflare

From the previews of the pull request (27 December 2026; an instance of `lite`, 1/16 of a processor; the image of the tests), two runs, of which the second had every part right. The times are of an actor's request, from its start to its reply.

| | Found |
|---|---|
| The first request of a new instance that asks for a file (one that is not there) | 1.6 and 1.8 s, with the start |
| A file put into the store by the Container: 1, 10, 100 MiB | 1.0 to 1.2 s; 1.8 to 2.6 s; 9.9 to 10.6 s |
| The same read from the store | 0.6 to 0.8 s; 0.8 to 0.9 s; 11.7 to 18.5 s |
| A transfer put: 1, 10 MiB | 1.1 to 1.4 s; 2.1 to 2.4 s |
| A transfer read | 0.6 to 1.3 s; 1.8 to 2.6 s |
| 1 MiB read by an instance that runs, and by one that is started for it | 0.4 to 0.7 s; 1.4 to 2.1 s |
| 1 MiB read after 75 s alone, by a new instance | 1.9 s |
| The whole way with 1 MiB, the instance not running: the sandbox puts a transfer, the Container reads it and puts its bytes back, the sandbox takes them in | 2.7 + 3.3 + 1.1 = 7.0 s, and 2.4 + 3.1 + 1.2 = 6.7 s (the first part is of a new sandbox; of the second 1.3 to 1.8 s are the files, the rest the start) |
| The whole way with 10 MiB, the instance running | 9.2 + 3.9 + 7.2 = 20.3 s, and 11.0 + 4.7 + 2.8 = 18.5 s |
| The same bytes made and read in the Container alone: 1, 10 MiB | 0.18 to 0.23 s; 0.14 to 0.15 s |
| An instance of another name, and one that was not given the files | The first finds no such file (404), the second no such host |
| A transfer of 17 MiB | Refused (413), nothing written |

- **The files cost a tenth to a fifth of a second for each MiB**, through the Worker, with an instance of this size, and half a second or more for each file whatever its size. The 100 MiB are at the bound of what an instance sends in one request.
- **Most of the way is the sandbox's.** Of the 18 to 20 s for 10 MiB, 14 to 16 are the two commands of the sandbox, which carries every byte through its guest; the Container's part is 4 to 5. Against the same bytes in the Container alone the whole way is a hundred times longer. So work that is known to be large begins in a Container, with its files put into the store from outside, and the way from a sandbox is for work that turned out not to fit: some seconds for a megabyte, and not for hundreds.
- **A start adds 0.7 to 2 s** to the first request, as in §31.2, and so does an instance that slept: it is started anew.
- **An instance left alone was not ended after 75 s** in the first run. The platform counts the time an instance is left alone from when its object is at rest, and an object that watches its instance (`monitor`) is kept from that for minutes. So the object ends the instance itself, by an alarm set once when a request ends and set again while requests go on (`alarm` of `vessel.ts`); the time the platform is told is for an instance whose object is gone. In the second run the instance was a new one after 75 s.

### 33.3 What is not there yet

- **The files are an instance's until it ends.** An instance is found by its name alone, so one that was given the files through one resource keeps them when it is asked through another of the same names without them, and after the deployment took the files from the resource. Resources that name different buckets for the same names would take the route from each other; a deployment has one bucket of sandboxes.
- **The bounds are written twice.** `files.ts` has those of the sandbox's Worker as numbers, and what a store holds as a variable of this Worker (`FILES_STORE_MB`, 0 for no store), which a deployment sets as it sets `STORE_MAX_MB` of the sandbox's Worker: neither Worker reads the other's.
- **A bound can be passed by what is written at once**, as in the sandbox's Worker: the objects are counted, then the body is written, and two writes that count together both pass.
- **Nothing is moved by the host.** An actor that is answered `no_room` moves its work itself. A host call that names a sandbox and has a Container take over would need two capabilities in one request (contract 09 §12).
- A Container has the files of one sandbox, the one of its name. Work over the files of several is several instances, or files the actor carries.

## 34. Releases (issue #214)

A release is a number of the namespace and the modules it names (specification §11). This section is how one comes to a shard on Cloudflare, and what was seen of it; what a release is to the runtime is contract 07 §3.1.

**In the registry** a release is the rows of `release_modules` under its number, the table the bootstrap has written since M7 for the modules of `deployment.json`: no table was added. `POST /releases` with `{"modules": […]}`, the identities of modules that were kept by `POST /modules`, registers them under the number after the last. Before that the Worker asks the runtime whether they are a release: an object that opens no shard reads each from R2, holds it (`ravm_hold`) and declares them (`ravm_release`), so two modules of one name are answered 422 `bad_release` and one that R2 has not 404 `absent`, and nothing is written. A release is its modules whatever their order: the same modules as the release that was registered last are that release, and no new one. Registering one gives no shard anything, and leaves the release of the deployment (`namespaces.release`, which the bootstrap gives the shards as that, §35) what it was; a deployment whose modules changed is the release after the last that was registered, whoever registered it. `GET /releases` lists the last twenty. A release has 64 modules at most beside the standard library, all of which are in the memory of the object that checks it.

**To a shard** a release comes by `POST /shard/NAME/release` with `{"release": NUMBER}`: the Worker reads its modules from the registry, and the object of the shard reads from R2 those it does not have, checks each against its identity, holds it, and declares the release, to the shard that runs or to the instance a host is to open. The root actors that are started from then on are of the release of the greatest number the shard was given; the actors there are stay on theirs, and a child is of its parent's. Nothing in the shard waits for it. A shard that is open comes to the release of the deployment by itself (§35).

**In the next life.** The shard stores which release each durable actor is of (contract 06 §5.3) and no release. The object keeps what it was given in a table of its own, `h_releases`, beside what it activates the shard from: each module file that was held and each input of `ravm_release`, in the order they came, written in the event of the call for a shard that runs, and in the commit of the opening for what came before it. An activation loads the modules, holds and declares these, and opens the shard. The table is apart from `h_activation` for the reason `h_resources` is: a release of the runtime before it, which a rollback brings back, opens the shard without it. Such a runtime does not open a store that has an actor of a release, though (the format 4), so a deployment that has given a shard a release and started a durable actor in it is not rolled back past this one.

### 34.1 How to run it

`npm run releases -- [--save[=AS]]`, against a deployment or `npx wrangler dev`; it is a part of `npm run remote`. Its module is `cloudflare/runtime/modules/versions.rasm`, whose keepers answer with what the module `lib` of their release says, and two modules `lib` that say 1 and 2 (`transcript -- releases`, which puts the runtime without Wasm through the same first). It registers the two releases, has what is none refused, gives a shard of its own the first and then the second with a durable keeper and its child started after each, asks all four and a new root actor, ends the object and asks again, and gives a shard its releases before its opening. Each run leaves two releases in the registry: nothing takes one away yet.

The same through every call is a tape of the conformance run (`npm run conformance -- examples`; the example `releases`, from `common::releases` of `ravm-wasmtime`'s tests, which `tests/wasm.rs` runs through the module in Wasmtime): a shard that is declared a release before its opening and one while it runs, with what is no release refused, and a second life that is given both.

### 34.2 What was found

Under `npx wrangler dev` (27 December 2026): every expectation held. The keepers that were started in the first release answered 1 and those of the second 2, side by side, their children as they, and a new root actor 2; after the object was ended each answered as before. Giving a shard that runs a release of two modules that R2 had took 14 ms. The tape of the conformance run was the same as the native run in all its calls.

On Cloudflare, in the preview of the pull request (27 December 2026): the same, every expectation of the part held and the tape of the conformance run was the same as the native run. Giving a shard that runs a release of two modules that R2 had took 605 ms, the two reads of R2 and the registry among it; one run, so no more than an order of size.

### 34.3 What is not there

- An actor changes its release only when its own code runs `REBIND` (contract 05 §10.1), which a server of the library does when it is sent `{upgrade, Release}` (specification §11) and an actor that is none only if its program says so. Nothing of the Worker sends that message by itself: a shard comes to the release of the deployment (§35), and asks none of its actors to go there. The gateway takes that message from the key that may do everything alone (contract 09 §8). A shard keeps a release for as long as an actor of it is of it, and a module for as long as a release names it or an actor stands in it (§35.4).
- The check of `POST /releases` and the registration are two steps: two callers at once may both be told the same number, of which the second is refused (409) and asks again.
- The number of a release is the registry's, and a shard takes any number it is told: a caller of the door that gives two shards other modules under one number has shards that disagree. The door reads the modules from the registry, so that is only a caller of `call/release`.
- A root actor is of the release of the greatest number its shard was given, and finds its module there alone. So a release that a caller of the door gives a shard of the deployment, and that does not name the modules of its entries, leaves every later start through the gateway on that shard `undef`, and nothing takes a release back: the way out is a release of a greater number that names them, which the next release of the deployment is (§35). The door does not hold a release against the entries; the shards of the tests are their own.
- What `POST /releases` asks of the runtime is asked of an instance that opens nothing, which reads a module as its bytes and not against a shard: a module that names a host function the build has not, or whose atoms a shard's table has no room for, is registered, and refused (422 `bad_module`) by the shard that is given it. `POST /modules` is so too.

## 35. A namespace that follows a release (issue #216)

The modules of `deployment.json` are a release: the registry has had them as one since M7 (`namespaces.release`, the **release of the deployment**), and the bootstrap now gives them to the shards as that, and no longer by name. This section is how every shard of a namespace comes to the release of the deployment, while it runs and after it lost its memory, and what it reads for it.

**What the bootstrap does.** It keeps the modules in R2, writes the deployment to the registry (modules other than those of the release before are the next release, of the number after the last that was registered), opens every shard that is not open, with the standard library alone, and gives each the release (`POST /shard/NAME/release`, §34): the object reads from R2 the modules it does not hold, holds them and declares the release. From then on the root actors of that shard are of it. A shard that was opened before this, with the modules of its deployment loaded by name into the base release, is given the release in the same way; the modules it has by name are not read again, and its actors stay in the base release, where they find the same modules.

**What a shard does by itself.** A shard that the bootstrap did not reach (its object failed, the run was broken off, the shard lost its memory in the middle) comes to the release when it is next asked for something:

- **The gateway says the release with every request.** It reads `namespaces.release` with the version of the slot table, in the one query of one row it makes every 30 seconds (`TABLE_AGE_MS`), and gives the number to the shard with the call (`give`, `request`, `place` of `shard.ts`). A shard that was declared that release or a greater one does nothing: one comparison in memory. Another comes to it before it does what was asked (`follow`).
- **A shard says its release with every batch** it sends another (`deliver`), and the receiver comes to it, if it is a release of the deployment, before it looks at the batch. So a shard that takes no request from outside follows the shards that send to it.
- **`POST /shard/NAME/follow`** with `{"release": NUMBER}` asks the same of one shard from outside.

**What a shard reads to come to a release**: one row of the registry, the release of the deployment, when it was told the number and not asked through the door; one query of the registry, for the identities of its modules in their order (`release_modules`); one object of R2 for each module it does not hold, checked against its identity; and it writes one row of `h_releases` for each of those and one for the release, in the event of each call. A request that comes meanwhile waits for the same coming, and is then done. Nothing is read by a shard that is of the release, and nothing in the shard itself waits: the object does this before it gives the runtime the input.

**A shard that cannot come to it** (the registry or the bucket fails, the release names a module that R2 has not) stays on the release it has, answers the request on it, writes why to its log (`follows` of `POST /shard/NAME/watch`), and tries again with a request that comes 5 seconds later or after (`FOLLOW_AGAIN_MS`). A release is no reason to refuse what a shard can do.

**A shard that is ended in the middle.** The modules are held and the release is declared in events of their own, each kept in `h_releases` as it is done. An object that ends after some modules and before the release has those modules in its next life and is of the release before; it comes to the new one with the next request, and reads from R2 only what it had not held. One that ends after the release is of it in its next life. A shard goes to no release of a lesser number than one it was declared.

**Two releases at once.** Between the write of the registry and the last shard that comes to it, shards of two releases send to each other, and actors of two releases share a shard for as long as they are not asked to go (§34.3). What a message may hold meanwhile is what it may always hold: terms, of which only a closure names code, and that by the identity of its module (contract 02 §5.2), not by a release. A shard has the modules of every release it was declared, and comes to the release of a sender before it takes its batch, so a closure of a module of either release is called in the shard it arrives in. A closure of a module that the receiver does not hold (of a release before the receiver was opened, or one that was taken away from it) is waited for by the actor that calls it, and fetched (§35.4) of issue #216.

### 35.1 How to run it

`npm run follow -- [--save[=AS]]`, against a deployment whose shards are open (`npm run bootstrap`) or `npx wrangler dev`; it is a part of `npm run remote`. It uses the modules of `npm run releases`. Shards of its own are asked to follow a release, ended between the modules and the release and after it, and asked for a release that is none. Then the deployment is written with two modules more, which is its next release, and after the 31 seconds in which every place the gateway answers from reads the registry again, a request through the gateway to a name of each shard that holds slots must find that shard of the new release, and its new root actor too; one shard has its object ended first, and another is ended in the middle of coming to the release. A shard of the test is given a batch with that release for its sender's, and one with a release that was registered after. At the end the deployment is written as it was, which is a release again, so a run leaves two releases of the deployment and three others in the registry.

### 35.2 What was found

Under `npx wrangler dev` (27 December 2026): every expectation held, over shards that the bootstrap opened with the release and over shards that a bootstrap before this one had opened with their modules by name. A shard that runs came to a release of two modules that R2 had in 14 to 20 ms. Every shard that holds slots was of the new release of the deployment after its first request through the gateway, the one that had lost its memory and the one that was ended in the middle among them, and a new root actor answered with the module of that release. The scripts that use the shards of the deployment (`gateway`, `names`, `place`, `keys`, `adopt`, `hosts`, `clients` with and without losses, `registry`) passed over shards that hold their modules as a release, and so did `losses` but for its part `reset`, which needs the memory limit of the platform.

On Cloudflare, in the preview of the pull request (27 December 2026): every expectation of the part held, and the other parts of the remote suite passed over shards that hold their modules as a release. A shard that runs came to a release of two modules that R2 had in 544 ms, the reads of the registry and of R2 among it; one run, so no more than an order of size.

### 35.3 What is not there

- A shard that holds no slots and is sent nothing comes to a release only when the bootstrap or a caller of the door gives it one: it has nothing to do that would need it.
- The gateway knows the release of the deployment within 30 seconds of the write, as it knows the slot table; a root actor that is started in that time may be of the release before.
- The actors of a shard stay on their release until the deployment asks them to go: `{upgrade, Release}` to the actors it names, through the gateway, by the key that may do everything. No shard asks its actors by itself, and nothing tells a deployment which actors are left on a release but `POST /shard/NAME/retire`, which says whether the release went.
- **A roll back of the Worker does not take a release of actor code back.** The bootstrap of a release of the runtime gives the shards the release of `deployment.json` before the checks run; when they fail and the Worker is rolled back, the shards are still of that release, in `h_releases`. The way back is a release of a greater number with the modules before, which a bootstrap of the commit before writes. And a module that the runtime before does not take (one that uses an instruction or a host function it has not) stops the activation of every shard that holds it under that runtime, until the Worker is rolled forward: such a module is released after the runtime that has what it needs is kept (`docs/engineering_setup.md` §7).
- **A shard is declared 1,024 releases at most at a time** (`MAX_RELEASES` of `code.rs`): those that an actor is still of, since the others are taken away when it comes to a release (§35.4). A shard at that limit comes to no further release. A shard with more than 10,000 durable actors takes none away (`RETIRE_ROWS`), and has that limit for its whole life.
- A request waits 10 seconds at most for its shard to come to a release (`FOLLOW_MS`), and is then done on the release the shard has, while the coming goes on.
- A shard says the greatest number it was declared, whoever declared it, and a shard that is told a number by a request or a batch comes to it only if it is no greater than the release of the deployment, which it reads from the registry then (one more query of one row): a release that a caller of the door gave one shard stays with that shard.
- A deployment that is written without modules, after one that had some, keeps the release it had: no modules name no release, and the release of the deployment is always one a shard can come to.
- `POST /registry` asks the runtime whether the modules of a deployment are a release, as `POST /releases` does, and writes none that are not (422).
- A release of the deployment that leaves out a module of the release before is no harm to the actors that are of that one: they keep finding it. A new root actor finds only what the new release names.

### 35.4 Releases that are taken away, and modules that are waited for

**What goes.** When a shard has come to a release, its object asks it what no actor needs any more (`retire` of `shard.ts`; `ravm_retire`, contract 07 §3.10): the releases that no actor is bound to, but the one of the greatest number, and of the modules that no release names then, those that no actor stands in. The shard reads the `actor` row of every durable actor for it, and the first piece of its continuation when a module could go; it does nothing while a commit is under way or a release is being given, and nothing with more than 10,000 durable actors (`RETIRE_ROWS`), so that the call is not long. The object deletes the rows of `h_releases` of the releases that went, so that the lives after this one do not declare them. **The row of a module that was forgotten stays for now**: a release of the runtime before this one, which a rollback brings back, holds what the rows say and fetches nothing, so an actor of it that calls a closure of a module whose row went would find `undef`; a rollback is a deploy (specification §11), and a later deploy turns the deletion on. Until then the lives after this one hold such a module again, in no release, until the shard next comes to a release. `POST /shard/NAME/retire` asks the same from outside, and says what went; with `?rows=1`, for a test, the rows of the modules go too. Nothing is deleted from R2 or from the registry: a module is its identity, and may be wanted again.

**What is waited for.** The pump tells the shard that its host gives modules (`ravm_fetching`), in every life. An actor that calls a closure of a module the shard does not hold then waits in its turn (contract 05 §10), and the object is told the identity (`#news`): it reads the module from R2, checked against its identity, keeps it in `h_releases` as a module that is held, holds it, and runs the shard, whose actor goes on. A module R2 has not is `ravm_absent`, and the call is `undef`. A bucket that fails says nothing of the module: it is asked again, a second after the first time and each time after twice as long, up to 30 seconds, until it answers, and the actor waits. An object that is ended meanwhile has answered nothing: its alarm, armed for two seconds ahead while a module is fetched, brings it back, and its next life runs the turn of a durable actor again, from its last commit, and asks again; a volatile actor that waited is lost with the instance, as any is. What was waited for and what went is in `fetched` of `POST /shard/NAME/watch`.

**What was found.** Under `npx wrangler dev` (27 December 2026), by `npm run releases`: a shard with a lender of one release and two holders of the next took nothing away while the lender lived; with the lender ended, the release and its module went, from the shard and from `h_releases`. In the next life of the object, which was activated without either, a holder that was asked called its closure of that module, waited, and answered with what the module gives, 27 ms after the request, the activation, the read of R2 and the row among it; the object had fetched once. The module went again, and the second holder waited for it again.

## 36. An upgrade under load, and what M8 measured (issue #217)

The exit criteria of M8 (specification §15) are an upgrade under load without losing a message, and a Container-backed call that survives the loss of its shard. This section is the first on Cloudflare, says where the second is, and has in one place what was measured of the milestone.

| Criterion | Natively, and through the module in Wasmtime | In Durable Objects |
|---|---|---|
| An upgrade without losing a message | `ravm-core`'s `tests/releases.rs` (`REBIND`, the row of the actor); the log `sim::upgrades()`, in which an actor counts its steps before and after the message that sends it to a release, with the shard lost at every write (`tests/crash.rs`, `ravm-host`'s `tests/simulation.rs` over the file, `ravm-wasmtime`'s `tests/wasm.rs` through the module); `ravm-std`'s `tests/upgrade.rs`, a supervised server with `code_change`; the example `supervise`, whose faults ask actors of a tree to go to a release | The same log as a tape of the conformance run (the example `upgrades`, §19), every call held against the runtime without Wasm; and the clients of §21 while a release is rolled out, below |
| A call of a Container survives the loss of its shard | `tests/requests.rs` and the log `sim::requests()` under the same losses: a request that was begun is answered `interrupted`, one that was not is given to the host again, and one with a key is made again with it | `npm run containers` (§31): the object of the shard ended under a request of each class, and the instance ended under one; `npm run hosts` (§28) ends the object at every step of a request |

**The clients while a release is rolled out** (`npm run clients -- --upgrade`). The eight clients of §21 count on ten durable **ledgers** in the place of the tallies, on the two shards their names fall to: a ledger is a tally that says the number of its module with every total, and goes to a release when it is sent `{upgrade, Release}`. There are two modules `ledger`, one for each of two releases (`modules/ledger.rasm`, `ledger2.rasm`): the state of the first is the total, that of the second `{v2, Total}`, and an actor that goes to a release calls `ledger:changed/1` by name, which is then the function of the module of that release and makes the one state of the other. That is the `code_change` of a server of the library (`library-conventions.md` §5.5) written out, because the library has no durable server. The script:

1. writes the deployment with the first `ledger` beside its modules, which is its next release, gives it to the shards, and starts the ledgers and a chain of 1,001 durable actors, each of which holds the next, in it;
2. lets the clients play; after a quarter of their steps it ends the objects of both shards, **writes the deployment with the second `ledger` in the place of the first**, and gives that release to one shard through the door, as a bootstrap that was broken off after its first shard would have: the other comes to it with a request of the gateway (§35);
3. from then on sends every ledger `{upgrade, Release}` through the gateway and reads it, again every half second, until it says it is of the second module: a ledger whose shard has not come to the release stays as it is (`REBIND` raises, and it catches that);
4. deploys the Worker meanwhile, where there is one to deploy, and ends both objects again, as `--lose` does;
5. keeps the clients adding to the ledgers all the while, a step every quarter of a second each beside their scenarios, and lets them finish when every ledger has gone and the objects were ended;
6. after the clients, asks the chain to go to the release, by one message to its head that each member passes on before it goes, with a count behind it that the last member answers; and asks each shard what it takes away (`POST /shard/NAME/retire`).

What must hold, beside what holds of the clients without it (§21: a tally ends at the sum of what was added, no total is answered twice, and what one client sees comes in its order): **no client sees a ledger of the first module after it saw it of the second**; every ledger is of the second module at the end, with all that was added to it in either; every member of the chain went; and each shard takes the release before away, since nothing is of it.

### 36.1 How to run it

`npm run clients -- [SEED] --upgrade [--crowd=N] [--save[=AS]]`, against a deployment whose shards are open (`npm run bootstrap`) or `npx wrangler dev`; it is the part `clients-upgrade` of `npm run remote`. `--crowd=N` is the members behind the head of the chain, 1,000 without it. At the end the deployment is written as it was, which is a release again, so a run leaves three releases in the registry. The conformance tape alone is `npm run conformance -- "examples upgrades"`.

### 36.2 What was found

Under `npx wrangler dev` (workerd on a laptop, 29 December 2026), three seeds:

- **Everything held.** 480 steps of eight clients in 6.5 to 6.7 s, two to six of them not answered when the objects were ended and none wrong; each ledger at the sum of what was added to it, at most what was perhaps added more; 131 to 136 totals answered by the first module and 230 to 244 by the second, in that order for every client and every ledger.
- **A shard was given a release of five modules, one of which it did not hold, in 108 to 152 ms**, and all ten ledgers were of the second module 1.0 to 1.1 s after the release was written, each asked once: the gateway of `wrangler dev` is one isolate, which reads the registry again after a write of its own. On Cloudflare the places it answers from each read it within 30 seconds (§35.3).
- **The chain of 1,001 durable actors was started in 0.15 to 0.17 s and went to the release in 0.23 to 0.24 s**, after the clients, the count behind the upgrade among it; a count alone took 0.06 s. It wrote 2,016 rows for that: two for an actor, its row with the release and its continuation.
- **Each shard took the release before away**, in 62 to 65 ms the shard of the chain and in 21 to 23 ms the other, of each of which it reads a row or two.
- **The tape of the conformance run** (`upgrades`) was the same as the native run in all its calls.
- **`--crowd=10000`, by hand, in a run that asked the chain while the clients still added**: 10,001 actors were started in 2.4 s, counted in 1.7 s, and went to the release in 2.4 s, the count among it, with 26,090 rows written. Their shard then has more durable actors than it reads the rows of (`RETIRE_ROWS`, §35.3): asked what it takes away, it answered that it had not looked, in 0.48 s, and kept its releases; the other shard took its own away.

On Cloudflare, in the preview of the pull request (29 December 2026), as the part `clients-upgrade` of the remote suite, which took 22 s:

- **Everything held, with the Worker deployed anew in the middle.** 689 requests in 15.1 s, of which 209 were those the clients made while they waited for the losses; 17 were not answered when the objects were ended and replaced, three of them steps of the scenarios, and none was wrong. 276 totals were answered by the first module and 218 by the second, in that order for every client and every ledger, and each ledger ended at the sum of what was added to it.
- **A shard was given the release in 337 ms, and all ten ledgers were of the second module 2.1 to 2.2 s after the release was written**, each asked once, on both shards: the shard that was not given the release had come to it by the first request the gateway sent it.
- **The chain of 1,001 durable actors was started in 0.26 s and went to the release in 0.30 s**, the count behind the upgrade among it, with 2,016 rows written; a count alone took 0.11 to 0.15 s.
- **Each shard took the release before away**, in 106 ms the shard of the chain and in 55 ms the other.
- **The tape `upgrades`** was the same as the native run in all its calls.
- **The immediate calls** (`npm run hosts`, of the same preview): a turn of the loop 0.70 µs; `clock.now` nothing that could be told from the loop (27 ns less, of 200,000); `random.bytes` of 32 bytes 0.31 µs; `log.write` of a line of 64 bytes 4.0 µs, of 5,000. The asynchronous ones of that run: `r2.put` 835 ms, `r2.get` 225 ms, `r2.delete` 240 ms, `d1.query` 38 ms, `http.fetch` 31 ms, as in §28.2.

One run, so each figure is an order of size and no more.

### 36.3 What M8 measured

| What | Where | On Cloudflare | Under `wrangler dev` |
|---|---|---|---|
| A shard that runs comes to a release of two modules | §35.2 | 544 ms | 14 to 20 ms |
| A shard takes a release away, with a thousand durable actors | §36.2 | 106 ms | 62 to 65 ms |
| 1,001 durable actors go to a release | §36.2 | 0.30 s, two rows each | 0.23 to 0.24 s, two rows each |
| A module that an actor waits for, from R2 | §35.4 | | 27 ms with the activation |
| `clock.now`, `random.bytes` of 32 bytes, `log.write` of 64 | §28.2, §36.2 | Under 0.1 µs, 0.31 µs, 4.0 µs | 0.2 µs, 1.1 µs, 190 to 240 µs |
| `r2.get`, `r2.put` of 1 KiB, `r2.delete` | §28.2 | 204, 653, 227 ms | 9 to 15 ms in the run of this day, with the script's requests; 3 to 5 ms for the request alone |
| `d1.query`, `http.fetch` of an entrypoint | §28.2 | 54 ms, 49 ms | 10 to 12 ms, as above |
| `sandbox.exec`, `sandbox.read`, `sandbox.write` of 1 KiB | §30.2 | 53, 41, 92 ms | |
| `container.request` of an instance that runs; with its start | §31.2 | 44 to 93 ms; 1.5 to 2.6 s | 5 to 9 ms |
| A file of 100 MiB put into the store of a sandbox by a Container | §33.2 | 9.9 to 10.6 s | |
| What a key costs beside a request | §29.2 | Not seen: 255 ms against 253 ms | |

The limits that were driven to in an object: six requests of a shard under way at once, with the others waiting (§28.2); a request held back past its time (`timeout`, §28.2); a service that is not reached, and a result given twice; the 10,000 durable actors above which a shard takes no release away (§36.2, by hand); and, of M7, a channel at its 10,000 records (§27.2).

### 36.4 What is not there yet

- **The two modules of the test differ in their state and in nothing they send.** An upgrade whose new code sends what the old does not take is the program's to order (specification §11.4); the gateway and the request actors here are of the new release while a ledger is of the old, and both take the same three messages.
- **A server of the library is volatile**, so the upgrade of one with `code_change` is native only (`ravm-std`'s `tests/upgrade.rs`), and its actors are lost with their shard, not upgraded across a loss. The ledgers do by hand what its loop does.
- **Nobody asks the actors but the script.** A deployment sends `{upgrade, Release}` to the actors it names (§35.3), and learns that a shard is done from `POST /shard/NAME/retire`; nothing lists the actors that are left on a release.
- **The chain goes one actor after another**, each in a turn of its own, in one shard. Many shards that are upgraded at once, and actors that are busy with requests of their own when they are asked, were the ten ledgers alone.
- **The limits that are held natively only**: the 1,024 releases a shard is declared (`MAX_RELEASES`), the 1,024 modules it remembers as absent, the bounds of the arguments of a host call (contract 09 §4, `tests/requests.rs`), and a result that is too large for its actor. `d1.query` has no bound on what it reads (§28.3).
- **The time of an immediate call is a difference of two times of a script** (§28.2), so no better than some hundred nanoseconds, and a line of the log is the time of the console it is written to, which is not the platform's under `wrangler dev`.
- A request that is under way when a release of actor code comes to its shard is answered as before: a release changes no request. It was not looked for one that failed because of it.

---

## 37. Quotas (issue #277)

What contract 10 §2 fixes, as the Worker has it.

### 37.1 How it is built

**Declared.** A quota is a row of the registry (`migrations/0005_quotas.sql`): its name, the key it is of or nothing for the namespace, and the amount. `POST /quotas` writes one and takes one away, `GET /quotas` gives them with what the counter has, all by the key that may do everything (`limit`, `declaredQuotas` of `registry.ts`). They are not in `deployment.json`: a bootstrap leaves them as they are, as it leaves the keys.

**The counter** is one Durable Object of the namespace (`src/quotas.ts`, the class `Quotas`, the binding `QUOTAS`). It has a row for each rate that was asked for: the window, what is used of it, and the amount the window began with, which is why a change holds from the next window. `take` gives a share and writes the row before it answers; `named` keeps the names of sandboxes and of Containers of a day. It reads the quotas from the registry itself, a copy of ten seconds, so a place that asks says a name and a number and no amount.

**The holders** (`src/share.ts`) are the gateway, in the memory of its isolate, and the object of a shard, in the memory of its life. A holder asks for one use the first time, for twice as many when its share was used up before its ten seconds, and for what it used when the share ended with some left. It gives nothing back: what an isolate or an object held when it ended is spent, which the contract allows, and is little by how it asks. A quota that is not declared costs a shard one call of the counter in ten seconds for each kind of host call it makes, and the gateway none: it knows the quotas by its copy of the registry.

**The gateway** holds a request after its key and what that allows are settled and before a shard is asked (`bounded` of `gateway.ts`): `requests` of the key and of the namespace, then for a start `actors` and `stored` against the sum of what the shards last said, and `starts` of both when those let it through (`amountsOf` of `registry.ts`, the copy of ten seconds the placement has). **A shard's object** holds a host call after `ravm_take` gave it and before `ravm_begun` (`#counted` of `shard.ts`, `countedAs` of `calls.ts`): a request of a resource it has not, or of another kind, is refused as before and counts for nothing, and so does one of a resource with nothing behind it, for a key its service does not know any more, or for a name that is not the resource's. Over a quota it gives `{error, quota}` as the result, and `{error, unavailable}` when the counter was not reached; the module takes both for a request of the class Once that is not begun from the boundary 11 on (`Shard::result`).

**Refusals** are counted by the holder and told to the counter once a second at most, so a caller that is refused again and again writes one row a second, not one a request. What a holder had not told when it ended is lost: the count is a lower bound.

**A counter that is not reached** refuses what is counted (`503` `no_quota` at the gateway, `{error, unavailable}` for a host call). A kind of host call that had no quota when the shard last asked stays free for it meanwhile.

### 37.2 What was seen

`npm run quotas -- [--save[=AS]]`, against `npx wrangler dev` or a deployment that was bootstrapped with `--test-shards`; it is a part of `npm run remote`. It forgets the counts before and after, so it is for a deployment of tests.

Under `npx wrangler dev` (1 January 2027), every expectation held:

- A name that is no quota's, a quota of the namespace for a key, and an amount that is no whole number from 0 are refused when declared.
- With `actors` at 0 a key starts no root actor and is answered `429` without `Retry-After`; its actors are asked as before, and the key that may do everything starts one.
- A key with `starts` at 2 and `requests` at 5 starts two actors and is refused the third, with `Retry-After`. Of 20 requests at once it is then answered 2, which is what the three starts left of its requests, and the other 18 are refused for `requests` of the key. A key without a quota is answered all 20.
- After the object of the counter was ended it has the 5 as used, and the refusals by quota and by key.
- With `calls.d1` at 3, two statements are made; the object of the shard is ended; of three more the first is made and two are answered `{error, quota}`; the object of the counter is ended, and the next is answered `{error, quota}`. A statement is of the class Once, so these are answered before `ravm_begun`.
- With `names.sandbox` at 1, a command in one sandbox runs, one in a second is answered `{error, quota}`, and one more in the first runs.

### 37.3 What a quota costs a request

The same request of a keeper through the gateway, 30 rounds, by the token, by a key without a quota and by a key with one it does not come near:

| | Under `wrangler dev`: median, ninth decile | On Cloudflare: median, ninth decile |
|---|---|---|
| The token | 10.1 ms, 11.3 ms | 54.2 ms, 69.8 ms |
| A key without a quota | 10.0 ms, 11.2 ms | 54.6 ms, 60.7 ms |
| A key with a quota of its requests | 10.2 ms, 12.3 ms | 58.2 ms, 104.7 ms |

One run each (1 January 2027; on Cloudflare the preview of pull request #289, whose run of `quotas` held every expectation). Under `wrangler dev` no cost is seen. On Cloudflare the key with a quota is 4 ms slower in the median and 35 to 44 ms in the ninth decile: a key that is asked one request after the other asks the counter for 1, 2, 4 and so on, so 30 requests in a row take five calls of the counter and five rows, by how a holder asks (not counted in the run), and those few requests pay a call of another object each. The first request of a key in ten seconds pays one such call for each quota it is held against, and the others none.

### 37.4 What is not there yet

- **No share is given back.** The contract lets a holder give back what it did not use; these holders do not, and the counter has no call for it. `Retry-After` is still 10 at most while a share is out.
- **Two isolates of the gateway** each hold shares. The rate is not passed, since every share is counted when given, but a key whose requests come to many isolates may be refused with some uses held elsewhere and not made. Not seen under `wrangler dev`, which has one.
- **The amounts are as old as the fill**: ten seconds of the gateway's copy, on what the shards said when their fill changed by a step (§25).
- **`clear` and `end` of `POST /quotas` are for tests**, and are the token's alone like the rest of that door.
- **The gateway's copy of the quotas is not gone by when it is old** (`quotasOf` of `registry.ts`): a registry that fails answers every request of a key `503` `no_quota` after ten seconds, also with no quota declared, where the keys go on for a minute. Every request that finds the copy old reads it for itself.
- **A shard whose store has as many atoms as it may** (`max_atoms`) is not opened by a build that registers one atom more, as this one does with `quota` (contract 10 §10). Not seen: the default is 65,536.
- The counter is one object: every share of a namespace is a call to it. How many a second it gives was not driven to.

---

## 38. Overload (issue #278)

What contract 10 §3 fixes, as the runtime and the Worker have it.

### 38.1 How it is built

- **The shard says its load** (`Shard::busy` of `ravm-core`, `ravm_busy` of the boundary, whose number is 12 with it): how many actors are runnable, the time since which the one that has waited longest has had no slice, and how many requests of host calls are unanswered. An actor is in its run queue with the shard's time when it joined it, and the queues are in the order in which they were joined, so the three come from the heads of the queues and a count, and are the same whatever the shard has in memory: the simulation records them after every step, and the replays through the boundary hold them between the runtime without Wasm, the module in Wasmtime and an object. What was refused from outside for the budget or a full mailbox is counted by the runtime behind the boundary (`Runtime::busy` of `ravm-cf`), and the two counts of what was dropped are those the shard had.
- **The object decides** (`#strained` of `shard.ts`) when something of the gateway's is asked of it, by its clock and the marks of contract 10 §3.2: the actor that waited longest has had no slice for two seconds, or sixteen or more have been runnable at every slice of the pump for half a second (`#crowd`, which the pump calls after each slice). Then a start, a send, a request and a placement of the gateway are answered with a result of its own (`LOADED`, −101, no result of the module) before the shard is told the time, follows a release or is given anything: no row is made. What the door is asked, a batch of another shard, a result, a timeout and the alarm do not go that way.
- **It says so with every answer to the gateway** (`busy` of an answer), and the gateway (`overloaded`, `heard` of `gateway.ts`) goes by that for a second, in a table of the isolate by the object of the shard, and answers `503` `overloaded` with `Retry-After: 1` without asking. A placement leaves out the shards that said so and asks the next when one says so now; when none is left for that reason it is answered the same. A message `{upgrade, Release}`, which the gateway lets only the key with `admin` send, is given to the shard whatever was said, and the shard takes it.
- **Nothing of it is stored**: the marks, what was last decided and how many were turned away are of the memory of the object. `POST /shard/NAME/watch` gives the load, whether the shard is overloaded, how many of the gateway's requests this memory refused for it (`turned`), and the counts of what was refused and dropped; `POST /shard/NAME/strain` sets the marks, for a test.

### 38.2 What was seen

`npm run overload` (`scripts/overload.mjs`), under `wrangler dev` on 1 January 2027, one run (`results/overload-local.json`); every expectation held. A request of the test computes 200,000 steps (`work/1` of `modules/room.rasm`) and takes 45 ms alone, through the gateway.

**A shard held overloaded** by an actor of the priority `max` that computes, beside one of the priority `normal` that so gets no slice, with the marks at 300 ms and 100 ms:

| | |
|---|---|
| A request, a send and a start by a name, six of each kind and of an addition to a tally | Every one `503` `overloaded`, `Retry-After: 1`; 15.2 ms in the median, 16.9 ms in the ninth decile |
| Of those 24, asked of the shard itself | 2: the others were refused by the gateway from what it was told |
| Three placements | All on another shard |
| A request of another shard meanwhile | 86 ms in the median; 46 ms before. The two objects share one thread under `wrangler dev`, which computes for the first |
| A call at the door, and `{upgrade, Release}` through the gateway to the two actors | Taken; the two ended by the message |
| Until a request is answered again, after the message | 283 ms |
| The tally of the shard afterwards | What the answered requests added, and nothing of those refused |

**A shard given more than it does**, requests at a rate for six seconds each, by how many times the rate at which it answers them one after the other:

| Marks | Rate | Asked | Answered | Median, ninth decile of those | Refused | Median of those | Most runnable |
|---|---|---|---|---|---|---|---|
| 2,000 ms, 500 ms, 16 | 2 times | 266 | 88 | 2.2 s, 2.5 s | 178 | 29 ms | 38 |
| | 8 times | 1,064 | 104 | 7.8 s, 7.8 s | 960 | 39 ms | 104 |
| 300 ms, 100 ms, 16 | 2 times | 266 | 85 | 1.5 s, 1.5 s | 181 | 29 ms | 20 |
| | 8 times | 1,064 | 60 | 4.0 s, 4.3 s | 1,004 | 40 ms | 34 |

Nothing else was answered: no failure, and none of another kind of refusal. After each the shard came to rest, a request took 44.5 ms in the median again, and the tally had every addition that was answered, once.

- **How long an actor waits for a slice does not show this load.** Before the mark on the runnable actors was there, 32 requests under way at once took 1.9 s each in the median, forty times what one takes, and the longest an actor had waited for a slice was 44 ms, as the script saw it; with 4 under way it was 31 ms. Actors take their slices in turn, so each is served soon and all end late. So the first mark of the contract alone never refused anything here, and the third was added (contract 10 §3.2). The first still shows what the third does not: an actor that gets no slice at all.
- **What is taken is answered late all the same.** A shard refuses when sixteen have been runnable for half a second, and in that half second it takes what comes: at 8 times its rate some 90 requests, which then share the shard and end together, after 7.8 s. With the marks of time lower it took 60 and answered in 4 s. The bound on an answer is so what is taken before the mark, times what one request computes; a shard does not know the second.
- **A refusal costs the shard nothing once the gateway knows**: 960 refusals in six seconds beside 104 answers, 39 ms each under `wrangler dev`, where the gateway shares the machine with the shard that computes.

### 38.3 What is not there yet

- **On Cloudflare it ran once, at a small size** (the preview of #297, 1 January 2027; every expectation held). Held overloaded: 24 refusals, 13.6 ms in the median and 321 ms in the ninth decile, 4 of them by the shard itself; the other shard answered in 112 ms, as before (114 ms); a request was answered again 300 ms after the message. A request that computes takes 128 ms alone there, most of it the way to the object, so requests at 4 times that rate for three seconds were all answered (94, 222 ms in the median) and none refused: at most one actor was runnable when the shard was asked. So the rate of the script is by the time of an answer and not by what a request computes, and a shard was not given more than it does there: that is left to #295. In the preview before, the part ended at its first call at the door, which found an object that a deploy of a part before it had replaced (§9.2); the script makes such a call again now.
- **The marks are proposed, not tuned** (#295, with a bound on what a shard takes before it refuses). Sixteen runnable for half a second refuses a shard whose actors compute for long by their nature, and lets a burst of many short requests in. What a deployment wants depends on what its requests compute; the marks are constants of the Worker (`STRAIN` of `shard.ts`) and not yet a parameter of a deployment.
- **One key can have a shard refuse the others** (#294). Sixteen requests that compute, kept under way by one key, have the shard refuse what every key asks of it for as long; before, the others were slowed and not refused. A quota of requests is a rate and bounds no such number (contract 10 §2.1). A request through the gateway is of the priority `normal`, so no key can keep an actor from its slices as the test does through the door.
- **The requests under way and the channels are no mark** (contract 10 §3.2): the shard says its unanswered requests, and nothing is decided from them. A mailbox that fills from another shard, and a channel at its limit while its peer is slow, were not driven here: the channels part of the suite holds them (§24), without the gateway.
- **An inspection through the gateway** (contract 10 §3.3) is refused with the rest, but for the key that may do everything (§39); `npm run overload` does not ask one.
- **The counts begin at nothing in every life** of the object, and the gateway's own refusals are counted nowhere: a host that wants them over lives adds them up itself (contract 10 §3.1).

---

## 39. Introspection (issue #279)

What contract 10 §4 fixes, as the runtime and the Worker have it.

### 39.1 How it is built

- **Two host functions** (`inspect.actor`, `inspect.shard`; the numbers 14 and 15, of a resource of the kind `inspect`, 9) give a Map of counts, sizes and states, and nothing an actor holds. A call needs what the instruction cannot reach, the other actors and the store, so **the shard answers it**: the process stops in front of its call (`Outcome::Asks` of `interp.rs`), the shard says what it asked about (`Shard::seen`, `Shard::whole`), and the instruction runs again and makes the Map of the answer. The actor goes on before the others of its queue with what was left of its slice (`rest` of an actor in `shard.rs`; a second pick of an actor of the priority `high` in one slice is not counted as another of its runs), so a question costs it no place in the schedule and gives it no more than one slice between two of another. It is charged 4, as an immediate call, and the second run of the instruction nothing.
- **Nothing of an answer depends on what is in memory.** An actor that is in the store only is loaded for the question (`Shard::present`), as for a message, and a durable actor that waits is the process its continuation gives in both cases, so its `words` are the same too. One whose rows cannot be read ends by the question and is `undefined`; the actor that asked goes on when that exit has begun.
- **What a turn has done is said from its commit on**, of the actor that asks too: a name it registered, a link, a request, a child. Its `words` and `status` are as they are at the call. A message its turn took is counted until that turn commits.
- **From outside** it is `ravm_inspect` of the boundary (whose number is 13 with it), which the object gives as `inspect` of `shard.ts`: no input and nothing to wait for but a recovery: an object that was ended recovers first, by its pump, and is asked once more. The pump is started after every question about an actor, which drops one that was read for it again when the rule of the shard says so (one in memory beyond what the shard keeps there, or that has waited for its time), and ends the transaction one that could not be read leaves open. The gateway has `POST /gateway/NAME/inspect`, the same of an address, and `POST /gateway/inspect` for a shard (`inspect` of `gateway.ts`), held against the right `inspect` of a key (`rightsOf` of `registry.ts`), counted as a request of the quotas and refused while the shard is overloaded, but for the key that may do everything. A name is looked up first (`ravm_whereis`), so an inspection by a name is two calls of its shard.
- **The simulation asks too**: after every step it records what the shard says of itself and of one of its actors, so the runs that load actors differently, over a store and without one, and with a shard lost at every write, are held against each other in it (`tests/common/sim.rs`); a replay through the boundary asks `ravm_inspect` of the shard and of its first actor at every time it is told (`tests/common/mod.rs` of `ravm-wasmtime`), natively, through the module in Wasmtime and in a Durable Object.

### 39.2 What was seen

Under `wrangler dev` on 2 January 2027 (`npm run keys`, `results/keys-local.json`; every expectation held): what the keeper `k0` is, is answered in 15.8 ms in the median (18.5 ms in the ninth decile) under its name, and what a shard is in 11.9 ms (13.5 ms), where a request of the same keeper, which spawns an actor and waits for its end, takes 19 ms. The keeper was said to be the same after its object was ended, read from its rows, by its name and by its address, and the shard said what it is in a life that began with the question. The 63 cases of the host calls in Durable Objects (`npm run conformance -- hosts`), `replay -- --check`, `sim -- 0 3` and `pump -- lost` were the same as the native run.

### 39.3 What is not there yet

- **It was not run on Cloudflare** before the preview of its pull request; the times above are of one machine.
- **No list of the actors of a shard**, and nothing of another shard (contract 10 §11): a key that may inspect addresses is told what the actor of an address it guesses is, and not which addresses there are.
- **The standard library has nothing for it**: its conventions (`library-conventions.md`) name no function of introspection, and a supervisor that wants the mailbox of a child calls `inspect.actor` with a capability it was given. A function of `supervisor` that says what its children are is a later issue, when a program needs it.
- **What a turn has done so far is not said to its own actor** (§39.1): BEAM's `process_info(self())` says it. It would need a walk over the effects of the turn at every call, charged by their number.

## 40. Tracing (issue #280)

What contract 10 §5 fixes, as the runtime and the Worker have it.

### 40.1 How it is built

- **The shard makes a record where the thing happens** (`trace.rs` of `ravm-core`; `Shard::note`): a slice, a turn at its commit and at its abort, a message sent, taken, and one of another shard that arrived, a host call, a reply, an exit, and the time before the first record after it changed. A record holds sizes and identities and no term. The flag is a set of kinds and at most 64 actors (`Shard::tracing`), of the instance, and the shard holds `max_trace_records` records, drops the oldest and counts them (`Shard::traced`).
- **A shard with a trace on does what it does with it off.** A hook reads nothing of the store, charges nothing and changes no actor, and the trace is no part of what the shard counts of its memory. Every sweep of `tests/crash.rs` loses a shard at every write with the trace on, and one test holds a run with it, one without and one that holds three records against each other, over a store and with shards lost; a replay through the boundary turns it on in every life and takes it at every time it is told, natively, through the module in Wasmtime and in a Durable Object (`npm run sim`), where the three gave the same.
- **Through the boundary** it is `ravm_tracing` and `ravm_trace` (contract 07 §3.13; the number of the boundary is 14 with them), neither an input.
- **The object keeps what its shard is traced by** in a table of its own (`h_tracing`; `POST /shard/NAME/tracing`), since the flag is of the instance, and tells every instance it makes, at its opening, so that a batch which wakes the object is in the trace. Its pump takes the records after every slice into the object's memory (`#traced` of `shard.ts`): four mebibytes of them at most, the oldest dropped and counted, and **no row**. `POST /shard/NAME/trace` gives the oldest of them as JSON (`src/trace.ts`), a quarter of a mebibyte of records an answer, says whether more are left, and forgets what it gave: a long trace is not made into objects at once in the memory its shard has. Both are of the door, which the key with `admin` alone reaches: a trace says what did not commit too, and how large the messages of every actor are.
- **Where the records go** is so far the one who asks for them. Nothing is written to the log of the Worker, to a tail or to a bucket: each would cost for every record of a busy shard, and none is needed to follow a request, which is asked for afterwards. A trace is lost with the memory of its object, as the contract has it (§5.3).

### 40.2 What was seen

Under `wrangler dev` on 2 January 2027 (`npm run trace`, `results/trace-local.json`; every expectation held):

- **A request through the gateway is followed from the trace of its shard**: the request actor sent the waiting actor a message of 13 bytes, which that took, its answer of 7 bytes was sent and taken, and the request ended as the gateway said it did, in that order, in 13 records.
- **Messages are followed across two shards**: a feed of one shard sent a gather of another three numbers and `done`; the four records of what was sent in the one trace are, in their order and as large, the four that arrived in the other and the four the gather took. What the herald of the test sent the feed is in its trace as arrived from that shard.
- **No request from outside crosses shards by itself.** No term from outside holds a Pid (specification §10.6), so a request of the gateway has no actor of another shard to ask, and the two shards above are of the test's own and not of the deployment. The issue asked for a request of the gateway followed across two shards; what is shown is the two halves of it.
- **The next life of an object is traced** without being asked again, and a trace that was turned off gives nothing. A trace of one actor alone had records of no other.
- **A request that computes 200,000 steps** took 45 ms in the median of twenty with the trace off and 45 ms with it on, and in two earlier runs 56 and 47, and 94 and 95: what the trace costs a request is below what two runs differ by here. What it costs a shard's time is `calibration.md` §18: up to a tenth with every kind on, and nothing that is told apart with it off.

### 40.3 What is not there yet

- **It was not run on Cloudflare** before the preview of its pull request; the times above are of one machine.
- **Nothing joins the traces for an operator**: the script does it by the order of the records (contract 10 §5.2), and the gateway has no route that gives the trace of a request. A request has no identity that its messages carry, so following one is reading the records of the actors it touched.
- **No record leaves the object by itself** (§40.1). A shard that is traced for long and read seldom drops its oldest records, and says how many.
- **Nothing of a trace is for a key** other than the one with `admin`.

## 41. When a shard gives its memory back (issue #281)

Wasm memory never shrinks, so the object of a shard ends itself to give it back (specification §7.6, §15 here). When it does was a first mark, from one measurement. This is what it is now, and why.

### 41.1 What the mark before it did

**It ended volatile actors that waited.** The mark of §15 asked how large the memory was against what the actors held, and whether something waited for the object, and not who was alive. Sixty-four volatile actors that each held a list took a memory to 66 MiB; sixty-three were ended, and one waited on, with nothing to do with the rest. The object ended itself, and a message to that actor was answered `noproc` (under `wrangler dev`, 2 January 2027). A volatile actor is lost with the memory of its shard (specification §8.4), which a program counts on happening when the platform does it, and not when its shard tidies up.

### 41.2 The mark

`MARK` of `shard.ts`, held against the memory by `#grown` when the pump finds nothing runnable, and again by the alarm that ends the object:

| | | |
|---|---|---|
| **When it costs nothing** (tried first, also past the ceiling) | The memory is more than 32 MiB (`floor`) and more than 2.5 times (`ratio`) what it was at the opening and what the shard counts now; **no volatile actor is alive**; **no channel holds a record** | A record of a volatile actor is in memory only (contract 08 §2.3), and a channel does not say which of its records are |
| **When the platform is about to** | The memory is more than 120 MiB (`ceiling`), whatever is alive, and the object has not ended itself so in the last ten minutes (a row of its own, `h_recycled`, says when) | The platform documents 128 MB for an isolate and resets one over its limit with the events under way in it (§8.2); the object ends between two events, at its last commit |
| **Never** | While something waits for the shard or the object (`#quiet`): an event, a commit, an actor whose end a request waits for, a request of an actor to its host, a module that is fetched, a release the shard comes to, a batch that is applied or answered | Those fail when the object ends |

- **A shard says how many of its actors are volatile** for this: `volatile` of `ravm_status` (contract 07 §3.5; `Shard::volatile`; the number of the boundary is 15 with it). It is the actors that are alive less the durable ones, and does not depend on what is in memory.
- **The floor stays at 32 MiB.** What a memory that was given back is worth is room under the limit of the isolate, and nothing else: an object is billed for its time at 128 MB whatever it holds (§22), and memory that the allocator has free is used again by what comes next, as the durable actors below show. A quarter of what is documented is where a memory that is mostly dead begins to matter, and a restart costs too little (§41.3) for a finer figure to be worth measuring.
- **The ratio is 2.5, not 2.** A shard that is in use was measured at 1.4 times its count with binaries, 1.7 with lists (§15) and 2.2 with full durable mailboxes (§22): a ratio of 2 is met by the last of these with nothing dead in the memory, and an object that ends itself for it would load the same mailboxes and end itself again.
- **The ceiling acts once in ten minutes.** A shard whose load is past it by itself is there again when it has loaded what it needs, and would end itself at every idle moment, with its volatile actors each time. After one such end the platform's own limit is what is left.
- **A shard that recovers, or has a transaction open, is not ended at the floor**: what it says of its channels holds only of one that is settled (contract 08 §10.1).
- **The ceiling is 120 MiB**: under the 128 MB that are documented, which is 122 MiB, and far under the 192 MiB at which an isolate was reset (§8.2). It ends volatile actors, as the reset it comes before would, and says so in the log of the Worker. A shard at its budget was measured at 81 MiB (§15), so a ceiling is met only by what the budget does not count (§22; issue #166) or by memory that is dead while a volatile actor lives.

### 41.3 What was measured

`npm run memory -- shapes`: five shapes of load, each in a shard of its own, with a client that asks the durable counter of the shard, one request after another, from before the load until after the object has ended. Under `wrangler dev` on 2 January 2027 (`results/memory-local.json`; every expectation held):

| Shape | Memory, and what the shard counted | The object ended itself | Memory after | The client |
|---|---|---|---|---|
| `spike`: 64 volatile actors with lists, all ended | 67.6 MiB, 39.7 MiB | 0.9 s after the first was told to end | 1.3 MiB | 37 requests, none failed, 45 ms the longest |
| `bystander`: the same, and for four seconds none is ended; then all but one | 66.6 MiB, 39.7 MiB; with one alive 66.6 MiB and 0.6 MiB | **Not while one lived**, in eight seconds; about a second after it was ended | 1.3 MiB | 237 requests, none failed |
| `durable`: 250 durable actors with lists, which wait and are dropped from memory after ten seconds | 71.5 MiB, 41.9 MiB | 8.0 s after the last was spawned, when they were dropped | 1.2 MiB, and 251 actors alive | 212 requests, none failed, 109 ms the longest |
| `binaries`: 40 volatile actors that each hold a binary of 512 KiB, all ended | 43.1 MiB, 30.5 MiB | 0.6 s | 1.3 MiB | 18 requests, none failed |
| `ceiling`: 64 volatile actors alive, and the ceiling set to 48 MiB | 67.2 MiB, 39.7 MiB | 0.3 s after the mark was set, with all of them | 1.3 MiB | 27 requests, none failed, 43 ms the longest |

- **A shard after a spike is back under the floor without a request failing**, in every shape: the object ends when nothing waits for it, and the request that comes next builds it again.
- **What a restart costs a request** is not told apart from a request here: the longest answer the client had in a shape was 25 to 109 ms in this run and up to 183 ms in the runs before it, in shapes of every kind. §9.1 measured an object built again 14 ms later than a call, and an activation reads 184 rows whatever the shard holds (§22).
- **A shard that stays large is left alone.** With every actor alive the memory is 1.7 times the count, under the ratio. With one alive it is a hundred times the count, and stays, for as long as that actor lives: what a volatile actor costs a shard whose memory grew once is that memory, until it ends or the ceiling is met.
- **Durable actors that were dropped from memory leave it free, not given back**: a hundred of them spawned more slowly than they were dropped never took the memory past 25 MiB, each using what the one before had left. So the object ended itself only when 250 were in memory at once.
- `full` and `restart` of §15 gave what they gave, and `replay`, `sim` for the seeds 0 to 2 and `pump -- lost` the same as the native run. `npm run losses` held in every part but `reset`, which under `wrangler dev` cannot: nothing there resets an object for its memory (§22).

### 41.4 What is not there yet

- **It was not run on Cloudflare** before the preview of its pull request, whose suite runs the losses and not the memory test: the figures above are of one machine, and the ceiling was never met by a real load.
- **A volatile actor that lives for long keeps a memory that grew**, up to the ceiling. Nothing tells its shard's operator but `POST /shard/NAME/watch`, which says the memory, the count and the volatile actors.
- **No test has a record in a channel when the memory is past the floor**: that the object then stays is read from the code, and a fault in it passes `npm run memory`.
- **A channel that cannot be carried keeps it too**: an object whose peer is not reached holds its records, and does not end itself below the ceiling.
- **The budget against the ceiling** is #166: what the budget does not count of small actors (some 23 MiB at `max_actors`) and of full durable mailboxes (2.2 times their count) can take a shard that refuses nothing past 120 MiB, and the ceiling then ends its volatile actors where a budget that counted them would have refused a spawn.
- **The mark is of the build**, and for a test of an object's memory (`POST /shard/NAME/mark`): a deployment cannot set it.

## 42. The upgrade of the runtime (issue #282)

Contract 10 §6 fixed the rule: a build reads every form up to its newest level and writes those of the level its deployment is at. This is how it is built, and the rehearsal of it. The procedure is `engineering_setup.md` §7.2.

### 42.1 How it is built

- **A build says its levels** (`ravm_levels`, contract 07 §3.14; `LEVELS` of `shard.rs`): 1 to 1 for every build that is released so far. A shard is opened at one (`Config::level`, the parameter 18), writes the formats and the batch of it, and is refused below a level its store was committed at (`OpenError::Level`, `bad_input` at the boundary).
- **The level of the rehearsal.** No release has a second level yet, and the machinery is not to wait for one to be tried: with the feature `rehearsal` of `ravm-core` a build runs at the levels 1 and 2, and at 2 writes the format 5 of the store with its first commit and the batch `0x02`, both laid out as those before them. It is 85 bytes of the module more. A build without the feature refuses both, as it refuses any form after its newest: that refusal is what the rollback that cannot be made would meet.
- **The registry has the level** (the table `levels`, `migrations/0006_levels.sql`; 1 without a row), **the deploys** (`builds`: the build, its levels, when the versions changed, how long an object of the build before may run, and when it was kept) and **what each shard last said of its build** (`shard_builds`). `POST /level` notes a deploy, keeps a build and raises the level, each refused as contract 10 §6.4 says (`built`, `keepBuild`, `raiseLevel` of `registry.ts`); `GET /level` says all three and the build the Worker serves.
- **A build is the first sixteen digits of the SHA-256 of its module**, written beside it when it is built (`src/built/build.ts`, `scripts/module.mjs`).
- **The level is told with the release, as one number** (`told`, `heard` of `registry.ts`): the release, and 2³² more for each level after the first. So the gateway and a shard say it with every request and every batch without a new field, and at level 1 the number is what a Worker before the levels says and reads. The gateway reads the level with the slot table, within 30 seconds of the registry.
- **The object of a shard keeps the level it was told** (`h_level`, `#raise` of `shard.ts`), which goes up only, and opens every instance at it, or at the newest level of its build when that is less (`#opening`, `leveled`). An instance that is opened below what it could be opened at ends when it is settled, by the alarm that gives memory back (`#behind`; §41), and the next is opened at the level. A build whose oldest level is after the level of the deployment is not opened at all.
- **A shard says its build, the level its instance is opened at and the levels of its build** to the registry when one of them is not what it last said (`#say`), with the report of its fill and whether that has changed or not.
- **A release refuses a build that cannot run at the level** (`scripts/release.mjs`, with `scripts/levels.mjs`, which asks the module as a host does), and one that does not run to the newest level of a build that is kept, before it deploys anything; and tells the registry the build after the deploy.

### 42.2 The rehearsal

`npm run upgrade`: the build of the rehearsal is deployed under the clients of `scripts/clients.mjs` (eight at once, with `--beset`: the losses are another's), with the object of every shard of the deployment ended before each step, half a second into it and after it. Under `wrangler dev` on 2 January 2027, over a Worker and a state of its own, where a deploy is the module put where the Worker is served from (`results/upgrade-local.json`; seeds 7, 8, 9, 20, 31, 41 and 51 held):

| Step | What was seen |
|---|---|
| The build of the rehearsal is deployed | The shards are of the new build, opened at level 1, and their stores of the format 4. Keeping the build at once is refused (409), and so is raising the level |
| It is rolled back | The build before opens every shard the new one had committed in, at level 1: nothing of the new level was stored or sent. Keeping the build that is not deployed is refused, and so is keeping it when it is noted last and another build serves, as a release leaves it whose Worker was rolled back |
| It is deployed again | As the first time |
| It is kept, after the time an object of the build before may run | Kept. Raising the level by two is refused, and so is the build before, though the level is still 1 |
| The level is raised | The shards that run are opened at level 2 with the next request of the gateway, and their stores are of the format 5 |
| After it | Lowering the level is refused, and the build before; both shards said the new build at level 2 to the registry |

- **The clients held at every step**: no total that was answered was lost, with the objects ended three times in each.
- **"A release that would store a new form before it is kept is refused by a test"** is three tests: a shard of the build of the rehearsal at level 1 writes no format after 4 and no batch after `0x01` (`tests/channels.rs` of `ravm-core`, which CI runs with the feature); a store that was committed at level 2 is not opened at level 1, natively and through the boundary (`tests/runtime.rs` of `ravm-cf`); and the rehearsal, where the build before opens what the new build left.

### 42.3 What is not there yet

- **It was not rehearsed on Cloudflare.** The workflow "Rehearsal" releases a Worker for it and removes it, and was not run: there a deploy leaves the objects that are busy on the build before for minutes, which `wrangler dev` does not, and the fifteen minutes of the contract are waited.
- **The fifteen minutes are still Proposed**: three times the five that were measured once (§9.2).
- **A shard that is asked nothing and sent nothing stays at its level**, as the contract says. Nothing lists the shards that are behind but `GET /level`, by what they last said.
- **The build is of the module alone.** A release that changes the Worker and not the module is the same build to the registry, and its deploy is not noted again: the forms of the host are numbered with the level by rule, and nothing holds a Worker to it.
- **The level of the rehearsal is not a level a release may take**: a release that brings the level 2 gives it what that release writes, and the feature goes to the level after it.
