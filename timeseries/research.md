# A time-series database for agentexes: the plan, and the test that comes first

*27 December 2026. **Tested, and the pass mark was not reached (§6): short ranges are slower.** §1 to §5 are the plan as it was committed before the run.*

## 1. The question

Devices send readings: a time and a number, over and over. A Durable Object can keep them in its SQLite, and what that costs is rows written: 1 USD for a million, whatever a row holds (`docs/ravm/platform.md` §5.2). One device with 8 series, read every 10 seconds, is 2 million readings a month. **Does it pay to pack many readings into one row, and is reading then still as fast?**

What there is already:

| | Why not that alone |
|---|---|
| [Workers Analytics Engine](https://developers.cloudflare.com/analytics/analytics-engine/limits/) | Keeps data for three months, and samples when much is written. A reading may be missing |
| Basin (`memory/research.md` §23.1) | Files are written every 60 s at best; half of the queries take up to 0.95 s, and each is billed as 10 MB at least. Good for old data, not for "now" |
| One row for each reading | The simplest. It is what the test holds packing against |

## 2. The design

```
device -> sync (many readings) -> Durable Object of the device or site
                                   open row, one for each device     what came last, all its series
                                   blocks, one row for ~512 readings of one series
                                   summaries, one row for each series, day and step (minute, hour, day)
                                        | later
                                        v
                                   R2 as Parquet/Iceberg -> Basin, DuckDB
```

- **An arrival is durable before it is acknowledged.** The open row of the device is written again with what came, in one commit: one row, whatever it holds. The device keeps what is not acknowledged (contract C6 §6.2), so nothing is lost with the object's memory.
- **A block is full, and is written once.** Times and values are columns, each as differences from the one before, without loss: the number read is the number written, to the bit.
- **Blocks of a series do not overlap.** A late reading goes into the block it belongs to, which is then written again. This is not in the test.
- **A day's summaries are made when the day is over**: count, least, most and sum for each minute, hour and day. Those of today are counted from the readings. They stay when the readings are deleted.
- **Delete by age** drops whole blocks. A delete is billed as a row written, so packing saves there too.
- **The core is in Rust** (`no_std`, no clock, no I/O), in a workspace of its own, and knows nothing of RAVM. RAVM actors reach it by a host call after M8.

First version: store, read a range, summaries, delete old data. **Not in it**: joins, SQL of its own, R2, and a Worker that is deployed.

## 3. What packing cannot do

**An arrival is at least one row, so the saving is never more than the readings in an arrival.** A device that sends 4 readings at a time saves at most 4 times, and one that sends each alone saves nothing.

The object could wait and write several arrivals at once. An object that waits in memory is billed 1.60 USD for a million seconds (`platform.md` §22.3), so for one device a second of waiting costs more than a row. Waiting pays only where an object gets more than some two arrivals a second. So the readings are to be gathered **on the device**, as contract C6 §8.4 asks already.

## 4. The test

`timeseries/crates/timeseries-bench`, native, SQLite in a file, nothing of Cloudflare and no cost. Made-up readings from a fixed seed, 30 days, in the order they arrive, one commit for an arrival.

| Load | | Readings | In an arrival |
|---|---|---|---|
| **Device** | 8 series every 10 s, a sync every 5 minutes (the example of C6 §8.4) | 2.1 million | 240 |
| **Site** | 50 devices with 4 series every minute, each syncs every 5 minutes at a time of its own | 8.6 million | 20 |
| *Awake* | 4 series every 10 s, sent at once | 1.0 million | 4 |

The readings are like those of sensors: slow changes with noise, in steps of 0.01, 0.1 or 1, one series of *Device* with all the digits of a float, times that are some milliseconds off, and some readings missing.

| Layout | |
|---|---|
| **Rows** | `(series, t, value)`, key `(series, t)`, `WITHOUT ROWID`: one b-tree and one row billed for a reading, the best form of it I know. Without summaries |
| **Packed** | §2, blocks of 512, with the summaries of finished days |

The rows written of *packed* count its summaries, those of *rows* have none: this is against packing. A row counts as SQLite counts a change. That Cloudflare bills a put, also over an old row, as one was measured (`platform.md` §5.2).

Reading: ranges of 10 minutes, 1 hour, 1 day, 7 days and all 30 days of one series, at 200 random places and as the last of the data. Both layouts are asked the same, in turns, and give the same list of times and values; **every answer is compared, and a difference ends the test**.

## 5. The pass mark

Fixed before the run. For *Device* and *Site*, with blocks of 512:

| | Asked for |
|---|---|
| 1 | *Rows* writes **at least 10 times** as many rows as *packed* |
| 2 | For **every** length of range, at random places and at the end, the median time of *packed* is **no more than** that of *rows* |

Both, in both loads. If one cell fails, the test has failed: nothing more is built, and it is told.

*Awake* is no criterion, as §3 says beforehand that it cannot reach 10. It is told. So are the size of the file, blocks of 128 and 2,048, the time of a summary, and rows deleted.

**What the test cannot say**: how fast it is in a Durable Object. There each row of an answer passes from SQLite to the program one by one, which should be to the harm of *rows*; and the unpacking runs in Wasm, which is to the harm of *packed*.

## 6. What came of it: the mark was not reached

The whole output is `results/pack-2026-12-27.txt`. **Mark 1 is reached in both loads, mark 2 is not**: 14 of the 20 ranges are as fast or faster, and 6 are slower. So the test has failed and nothing more is built.

With blocks of 512; times are medians, in µs:

| | Device: rows | packed | Site: rows | packed |
|---|---|---|---|---|
| Rows written | 2,063,548 | 13,384, **154 times fewer** | 8,597,111 | 466,607, **18 times fewer** |
| 10 minutes, at random | 8.0 | 25.1, **slower** | 2.0 | 27.8, **slower** |
| 10 minutes, the end | 8.2 | 35.2, **slower** | 1.9 | 32.3, **slower** |
| 1 hour, at random | 42.4 | 37.6 | 6.9 | 30.1, **slower** |
| 1 hour, the end | 37.0 | 36.9 | 6.2 | 32.5, **slower** |
| 1 day, at random | 844 | 115 | 134 | 44 |
| 7 days, at random | 5,848 | 593 | 928 | 124 |
| 30 days | 24,162 | 2,288 | 4,010 | 418 |

Told, and no criterion:

| | Rows | Packed |
|---|---|---|
| Rows written, *Awake* | 1,031,815 | 261,572: 3.9 times fewer. §3 said at most 4 |
| Bytes for a reading, Device and Site | 20.5 and 21.5 | 10.8 and 15.5 |
| Rows deleted for the first 15 days, Device | 1,031,786 | 2,008 |
| Summaries by hour of 30 days, Device | 68 ms, counted from the readings | 0.08 ms |

**Why short ranges are slower.** It is mostly the table and not the unpacking:

- A block of 512 is some 1,045 bytes. In a table `WITHOUT ROWID` a row over about 1,000 bytes is continued on a page of its own: `platform.md` §4 says so, and the plan did not heed it. That is also why the file is large.
- To find a block took 23 µs before anything was unpacked. The likely reason is that SQLite reads such a row whole at each step of its search. Blocks of 128, some 260 bytes, have no such page, and 10 minutes at random in *Site* took 1.7 µs against 1.8 for rows.
- On a copy with one whole number as the key and the same blocks of 512, finding and reading them took 12 µs in place of 39 (asked from Python). This was after the run, and is a hint and no result.

**Blocks of 128 do not reach the mark either**: the last 10 minutes are slower, 13.2 µs to 6.7 in *Device* and 2.8 to 1.8 in *Site*. There the open row is read as well, which has every series of the device. They write 81 and 16.6 times fewer rows.

**How the run went.** The first run ended with an error in the summaries of *Site*. The fault was in the test: four devices had nothing new in their last sync, and so their last day was not summarized. That was mended and the whole test run again; layouts, loads and marks were not changed. The times of the first run show the same six ranges slower. Other programs ran on the computer meanwhile; both layouts are asked in turns, so both bear it.

**What is open, for a person to decide:**

1. **A second test with the same mark**: one whole number as key, blocks of 128, and the last readings answered from the memory of the object when it is awake. Fixed beforehand again, with another seed. A range of 10 readings may still be slower, since *rows* finds it in one search and 2 µs.
2. **Another mark for short ranges.** What was lost is some 30 µs, and a commit of an object takes 2 to 3 ms (`platform.md` §5.4). Whether 30 µs matter is no question a test can answer.
3. **Leave it**, and keep one row for each reading: 2.06 USD a month for *Device* and 8.60 for *Site* beyond what is included, against 0.01 and 0.47.

## 7. The second test: the plan

*Written and committed on 27 December 2026 before its code was run. The person chose the first way of §6.*

What is changed in *packed*, and why:

| | First test | Now |
|---|---|---|
| Key of a block | `(series, first)`, `WITHOUT ROWID` | **One whole number**, the `INTEGER PRIMARY KEY`: the series above, and below it in 42 bits the time of the block's **last** reading |
| Finding the start of a range | Two searches: the last block that begins before it, then from there | **One**: the first block that ends at or after it |
| Readings in a block | 512 | **128** |
| What is not in a block yet | Read from the open row | **From memory**, where an object that is awake has it anyway to pack it. If the range begins there, SQLite is not asked |

An `INTEGER PRIMARY KEY` is the table itself and no index beside it, so a block is still one row billed. 42 bits of milliseconds last until 2109.

What stays: the loads, the 30 days, the layout *rows*, what counts as a row written, the lengths and places of the ranges, asking in turns, every answer compared, **and the whole pass mark of §5**, now asked of blocks of 128: at least 10 times fewer rows, and no median above that of *rows*, for all 20 ranges of *Device* and *Site*.

New besides: other seeds for the readings and the ranges. The layouts are first held against the readings on three days of data by a test that tells no times. **Then one run decides.** It is repeated only if it ends in an error, and that is told.

Told, and no criterion: *Awake*; blocks of 256 and 512; and the ranges at the end when the object has lost its memory and reads the open row for each, which is to the harm of *packed*, as it does so once in a life.

It is an advantage of *packed* that it answers from memory and *rows* does not. *Rows* could keep the newest readings too, but has no need of it to store them.

**If it fails**: nothing more is built, and no third form is tried without being asked. **If it passes**: the first version of §2 is built on this layout.

## 8. What came of the second test: the mark is reached

One run, without an error; the whole output is `results/pack2-2026-12-27.txt`. Blocks of 128, medians in µs:

| | Device: rows | packed | Site: rows | packed |
|---|---|---|---|---|
| Rows written | 2,063,240 | 25,474, **81 times fewer** | 8,596,753 | 517,007, **16.6 times fewer** |
| Bytes for a reading | 20.3 | 5.2 | 21.3 | 8.8 |
| 10 minutes, at random | 8.1 | 1.7 | 2.3 | 1.2 |
| 10 minutes, the end | 6.5 | 0.1 | 1.9 | 0.1 |
| 1 hour, at random | 39.8 | 4.3 | 6.9 | 1.7 |
| 1 hour, the end | 35.4 | 2.9 | 6.5 | 0.1 |
| 1 day, at random | 871 | 66 | 151 | 12 |
| 7 days, at random | 6,007 | 428 | 1,022 | 77 |
| 30 days | 26,451 | 1,860 | 4,434 | 316 |

- **All 20 ranges are faster**, the nearest at 0.54 of the time of *rows* (10 minutes at random, *Site*). So it was the form of the table and not the packing that failed the first test.
- **It does not rest on the memory**: with the open row read for each range, the last 10 minutes take 2.3 µs against 8.0, and 1.7 against 2.0 in *Site*.
- *Awake* writes 3.9 times fewer rows, as §3 says it must. Its reading is as fast as that of *Device*.
- Blocks of 256 and 512 reach the mark too, with somewhat fewer rows. 128 was fixed beforehand and is kept.
- Beyond what is included, a month of *Device* is 0.03 USD of rows written against 2.06, and one of *Site* 0.52 against 8.60.

Not known still: how fast it is in Wasm and in a Durable Object. The first version is built on this layout; what it does is in `README.md`.

## 9. In a Durable Object: the plan

*27 December 2026, written and committed before its code. Local, in the runtime of Workers (`wrangler dev`, Vitest); nothing is deployed.*

What is built: `crates/timeseries-cf`, the core as a Wasm module, and `worker/`, a Durable Object `Site` with a store over its own SQLite, an alarm that closes the days and deletes by age, and a door over HTTP with a token.

**Keys.** A key has 63 bits, a number of JavaScript is exact to 53, and the object's SQL binds numbers as floats. So a key crosses as two halves of 32 bits and is put together in the statement, as whole numbers.

**A write is one `transactionSync` around the call of the module.** If it fails, the transaction is undone, and the instance is dropped and opened again.

What it has to show:

| | Asked for |
|---|---|
| 1 | **The rows Cloudflare's runtime counts (`rowsWritten`) are those counted here**: the day of 8 series of the native test, 288 arrivals, 536 blocks, then 24 summaries and `meta` |
| 2 | At least **10 times fewer rows written** than one row for a reading, by the same counter |
| 3 | **No range slower** than from one row for a reading, by the mean time of a range |
| 4 | Keys at both ends of their 63 bits come back exactly; a write that fails leaves nothing; an object that lost its memory answers as before |

2 and 3 are measured in one object that has both layouts (`worker/bench/`), with loads like *Device* and *Site* of §4 but 7 days long, and ranges of 10 minutes, 1 hour, 1 day and 7 days, at random places and at the end: 16 in all. Both give the same `Float64Array`, and the answers are compared. The clock of an object may stand still while it computes, so a script outside times requests of many ranges each, in turns, and takes off the time of an empty one. One run decides. If one of the 16 is slower, it is told, and nothing is tuned until it was.

**What it cannot say**: the times on Cloudflare's machines, and what a commit waits there.

## 10. What came of it: 1, 2 and 4 hold, 3 does not

One run, without an error: `results/object-2026-12-27.txt`. The rest is held by the tests of `worker/test/`.

| | |
|---|---|
| 1. The rows are those counted here | **Yes**, to the row: 824 for the day of 8 series, and 25 to close it |
| 2. 10 times fewer rows written | **Yes**: 80.9 times (*Device*, 5,949 for 481,400) and 16.6 times (*Site*, 120,603 for 2,005,911) |
| 3. No range slower | **No**: 14 of 16 are faster, 2 are slower |
| 4. Keys, failures, lost memory | **Yes** |

Mean time of a range in µs, in `wrangler dev` on this computer:

| | Device: rows | packed | Site: rows | packed |
|---|---|---|---|---|
| 10 minutes, at random | 28.9 | 32.8, **slower** | 44.7 | 55.8, **slower** |
| 10 minutes, the end | 25.6 | 5.9 | 11.1 | 1.6 |
| 1 hour, at random | 110 | 33 | 49 | 41 |
| 1 hour, the end | 107 | 13 | 26 | 7.8 |
| 1 day, at random | 2,393 | 229 | 428 | 55 |
| 7 days | 16,861 | 1,496 | 2,874 | 248 |

- **What is slower is a short look into the past**, by 4 and by 11 µs. The newest readings and all longer ranges are faster, the long ones some 10 times.
- Everything takes longer than natively, *rows* too: a statement and each of its rows pass into JavaScript.
- **Why the two are slower is not known.** Natively the same ranges took half the time of *rows* or less (§8). What packed does besides is to call the module, to pass a block of 128 through two memories for the 10 or 60 readings that are wanted, and to put its keys together in the statement. Which of these it is was not measured, and nothing was tuned.
- It was one run, on a computer that did other things too, with ranges drawn anew at each run.

**For a person to decide**: take the 4 to 11 µs, or look for them. A request to an object takes milliseconds beside them. Not known still: the times on Cloudflare's machines.

## 11. On Cloudflare: the plan

*27 December 2026, written and committed before the run. One deployment for it was agreed to, which is deleted at the end.*

`npm run bench:cloud` deploys the Worker `timeseries-measure` (`worker/bench/cloud/`: the door of §9 behind a secret made for the run, and calls of an object that the Worker times), measures, and deletes it with its objects. The readings are made up: 50 devices with 4 channels, one a minute for 7 days, sent as batches (contract C6 §6.5) with the last hour kept back for the writes that are timed. Each answer is held against what was sent.

There are two objects with the same readings: **near**, made without a hint by the first request from here, and **far**, with the hint `weur`. What lies between them is what the place of an object is worth.

| | Timed |
|---|---|
| From this computer | 10 minutes, 1 hour, 1 day, 6 days by hour, and a write of 20 readings, 100 times each, in turns; and the Worker alone |
| From the Worker | The same calls without the summaries, a call that does nothing, and 1 hour after the object lost its memory (20 times) |

The marks, for the near object, in ms:

| | At most |
|---|---|
| From the Worker, 1 hour, mean | 10 |
| From the Worker, 1 day, mean | 15 |
| From the Worker, a write, mean | 20 |
| From here, 1 hour, median | 100 |
| From here, a write, median | 100 |

One run decides, and nothing is tuned until it is told. The clock of a Worker has whole milliseconds, so its means say more than its medians. **What it cannot say**: other places than this one, many clients at once, and other databases, which were not deployed beside it.

## 12. What came of it: the marks are reached

One run, without a wrong answer: `results/cloud-2026-12-27.txt`. The Worker was deleted after it. It answered in Singapore, where the near object was too; the far one was in Paris.

| ms | Measured | At most |
|---|---|---|
| From the Worker, 1 hour, mean | 7.0 | 10 |
| From the Worker, 1 day, mean | 8.2 | 15 |
| From the Worker, a write, mean | 9.0 | 20 |
| From here, 1 hour, median | 34.4 | 100 |
| From here, a write, median | 35.8 | 100 |

- **The database is the small part.** From the Worker, a call that does nothing takes 6.8 ms. An hour of readings adds nothing that can be seen beside it, a day 1.4 ms, and a write 2.2 ms, its commit taken in.
- **From here most of it is the way to Cloudflare**: 30 ms to the Worker alone, and 5 to 8 ms more for an answer of the near object.
- **The place of the object is worth more than all else**: the same questions took 186 to 212 ms of the object in Paris, five to six times as long.
- **An object that lost its memory** took 36 ms from the Worker in the mean and 23 in the median, but one of the 20 or more took 193.
- It was one place, one client and some minutes of one day. Other databases were not deployed beside it, so this says nothing of being faster than one in the same city.
