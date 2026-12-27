# timeseries: a time-series database for agentexes

Keeps the readings of devices, a time and a number, and gives back a range of them or what they come to by minute, hour and day. It is made for a Durable Object, where a row written is what costs: many readings are packed into one row. It does not depend on RAVM.

**State**: the core, a store in a SQLite file, and a Durable Object with an HTTP door. Nothing is deployed; it was on Cloudflare once, to be measured (`research.md` §12). Why it is built this way, and the tests, is in [research.md](research.md).

| Crate | |
|---|---|
| `timeseries-core` | The database, over any store of rows. `no_std`, no clock, no I/O, no dependency |
| `timeseries-sqlite` | The store in a SQLite file, native only |
| `timeseries-cf` | The core as a Wasm module, over a store that its host gives it, and the batch of a device (`batch.rs`) |
| `timeseries-bench` | The test of `research.md` §7: one row for a reading against packed blocks |

`worker/` is the Worker, in TypeScript: `store.ts` the rows in the SQLite of an object, `module.ts` the calls of the Wasm module, `site.ts` the Durable Object `Site`, `index.ts` the door. `bench/` there is the measurement of `research.md` §9, and `bench/cloud/` that of §11.

## What it does

```rust
let mut db = Database::open(SqliteStore::open("site.db")?)?;
db.write(now, 7, &[(0, &temperatures), (1, &humidities)])?; // of source 7, durable when it returns
db.read(Series { source: 7, channel: 0 }, from, to, limit, &mut readings)?; // says whether there are more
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
- **After an error in a write** the database answers `Broken` until it is opened again, over a new store: it does not give back the one that has the failed write in its open transaction. Nothing of the write is stored.

## The Durable Object

An object `Site` is one device or one site, by its name. Another Worker calls its methods through a binding; from outside there is a door, for whoever has the secret `TOKEN`:

| | |
|---|---|
| `POST /sites/NAME/readings` | `{"source": 7, "channels": [{"channel": 0, "readings": [[1793491200000, 21.4]]}]}`, 1 MiB at most. Answers what was kept and left out |
| `POST /sites/NAME/batch?source=7` | A batch as a device sends it (below), 64 KiB at most. Answers the same, or `400` with `{"wrong": "cbor"}`, `"version"` or `"layout"` |
| `GET /sites/NAME/readings?source=7&channel=0&from=…&to=…` | `{"readings": [[t, v], …], "more": false}`, `limit` or 100,000 at most. With `more`, ask again from the last `t` + 1 |
| `GET /sites/NAME/summaries?source=7&channel=0&step=hour&from=…&to=…` | `minute`, `hour` or `day`; a range of 100,000 steps at most |
| `GET /sites/NAME/series` | Every source and channel there is |
| `PUT /sites/NAME/keep` | `{"readings": 90, "minute": 365}`: for how many days, 36,500 at most. What is not named is kept for good, which is so for all at first |

- **A write is one transaction.** If it fails nothing is stored, and the next call opens the database again from its rows.
- **The alarm** comes once a day, one to two hours after midnight UTC: it closes the day and deletes what is not kept. Each time is one more row. If it fails, it is logged and comes again an hour later, for as long as it fails.
- A key has 63 bits, which a number of JavaScript does not hold: it crosses as two halves and is put together in the statement.

The JSON of the door is for people and tests.

**What a device sends** is a batch: many readings of its channels in CBOR, 1.3 to 1.7 bytes a reading for slow sensors. Its layout is contract C6 §6.5 (`docs/edge/contracts/06-cloud-link.md`), and the test reads the example there. A Worker gives it to `Site.batch(source, bytes)`, which stores all of it or, if it is not of the layout, says what is wrong and stores nothing: that is an answer and not an error, because the device has to be told that it arrived. The CBOR is read by `edge-core`, the one crate used from outside this folder.

The largest batch, 61,440 readings, took 4 ms to read and store on this computer (native, in memory), all of it new. One into days that are closed costs three rows more for each channel and day, which is why a batch is of 7 days at most. The most a wrong one of 64 KiB was found to cost is 61 ms: maps of thousands of keys, in which each key is looked for among the others.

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

In this folder: `cargo fmt --all`, `cargo lint`, `cargo test --release`, `cargo wasm-check`, `cargo wasm-lint`. The bench takes some 10 minutes and 400 MB: `cargo run --release -p timeseries-bench -- DIRECTORY`.

In `worker/`: `npm ci`, then `npm run module && npm run types && npm run check && npm test`. `npm run dev` runs it here, with `TOKEN` from `.dev.vars`; `npm run bench` is the measurement, some two minutes. `npm run bench:cloud` deploys a Worker of its own to the account that is logged in, measures it and deletes it (`-- --local` tries it here).

## Not there yet

- **A deployment**: one token opens every site, and it makes an object wherever it is first asked for; the gateway of the devices chooses the place.
- **A bound on the first `close`**: it reads all that a series has since the last closed day at once, which years of old readings sent in one day would make much.
- **The way from a device**: the gateway that gives its batch to the object of its site is `edge/gateway/`, run locally only; nothing makes a batch on the device yet.
- **Names** for sources and channels, and days in the time zone of a site.
- **Old blocks in R2** as Parquet/Iceberg, for Basin or DuckDB.
- **The host calls** by which RAVM actors reach it, after M8.
