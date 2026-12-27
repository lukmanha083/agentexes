# A time-series database for agentexes: the plan, and the test that comes first

*27 December 2026. §1 to §5 were written and committed before the test was run.*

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
