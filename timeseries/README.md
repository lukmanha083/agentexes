# timeseries: a time-series database for agentexes

Keeps the readings of devices, a time and a number, and gives back a range of them or what they come to by minute, hour and day. It is made for a Durable Object, where a row written is what costs: many readings are packed into one row. It does not depend on RAVM.

**State**: the core and a store in a SQLite file, both native and tested. There is no Worker, so it does not run on Cloudflare yet. Why it is built this way, and the two tests that chose the layout, is in [research.md](research.md).

| Crate | |
|---|---|
| `timeseries-core` | The database, over any store of rows. `no_std`, no clock, no I/O, no dependency |
| `timeseries-sqlite` | The store in a SQLite file, native only |
| `timeseries-bench` | The test of `research.md` §7: one row for a reading against packed blocks |

## What it does

```rust
let mut db = Database::open(SqliteStore::open("site.db")?)?;
db.write(now, 7, &[(0, &temperatures), (1, &humidities)])?; // of source 7, durable when it returns
db.read(Series { source: 7, channel: 0 }, from, to, &mut readings)?;
db.summaries(Series { source: 7, channel: 0 }, Step::Hour, from, to, &mut hours)?;
db.close(now)?;                                             // once a day
db.delete_readings(now - 90 * DAY)?;
db.delete_summaries(Step::Minute, now - 365 * DAY)?;
```

- A **source** is a device, numbered below 32,768, and a **channel** one of its sensors, below 64. The numbers are the caller's; the database keeps no names.
- **Times** are milliseconds since 1970, before 2109, and days are those of UTC. The caller gives `now`.
- **The same readings sent again change nothing** and write no row. Of two readings of one series and time the last one stays.
- **Late readings** are taken. They go into the block they belong to, which is written again, and a day that was closed is summarized again.
- **Left out, and counted in the answer**: what is more than 10 minutes ahead of `now`, what is not a finite number, and what is of a day whose readings were deleted.
- **Summaries** are count, least, most and sum. `close` stores those of each day that ended an hour ago or earlier; those of later days are counted from the readings when they are asked for.
- **Only closed days are deleted**, so the summaries of a deleted reading are there.
- **After an error in a write** the database answers `Broken` until it is opened again. Nothing of the write is stored.

## The rows

Each table has a whole number as its key, so a row is one row billed.

| Table | Key | Row | Written |
|---|---|---|---|
| `block` | Series (21 bits), time of the last reading (42 bits) | 128 readings; one that took late readings has up to 255 | Once, when it is full |
| `open` | Source | For each channel: where its last block ends, and the readings since | At each arrival that brings something new |
| `summary` | Series, step (2 bits), day (16 bits) | The summaries of a day | Three for a series and day, at `close` |
| `meta` | 0 | Which days are closed and deleted | At `close` and at a deletion |

**An arrival is at least one row**, so a device should gather its readings and send many at once (`research.md` §3).

A block has its times as differences from the smallest step between them, and its values as differences of whole numbers when all of them have at most 6 decimals, and as the bits that changed when not. What is read is what was written, to the bit.

## Commands

In this folder: `cargo fmt --all`, `cargo lint`, `cargo test --release`, `cargo wasm-check`. The bench takes some 10 minutes and 400 MB: `cargo run --release -p timeseries-bench -- DIRECTORY`.

## Not there yet

- **The Durable Object**: the core as a Wasm module, a store over the object's SQLite, an alarm for `close` and the deletions, and who may read. How fast it is there is not measured.
- **The form of the readings** a device sends. Contract C6 §6 has the topic `telemetry/…` and leaves the payload open.
- **Names** for sources and channels, and days in the time zone of a site.
- **Old blocks in R2** as Parquet/Iceberg, for Basin or DuckDB.
- **The host calls** by which RAVM actors reach it, after M8.
