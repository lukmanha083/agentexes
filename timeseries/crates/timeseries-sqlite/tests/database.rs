//! The database over SQLite, held against a map of what was written.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use timeseries_core::{
    AHEAD, BLOCK, CHANNELS, Database, Error, GRACE, Reading, SOURCES, Series, Step, Store, Summary,
    TIMES, Table, Written, encode, summarize,
};
use timeseries_sqlite::SqliteStore;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// Midnight, 1 November 2026.
const START: i64 = 1_793_491_200_000;
const ONE: Series = Series {
    source: 0,
    channel: 0,
};

fn memory() -> Database<SqliteStore> {
    Database::open(SqliteStore::open(":memory:").expect("a store")).expect("a database")
}

fn readings(from: i64, step: i64, count: i64) -> Vec<Reading> {
    let of = |i| Reading {
        t: from + i * step,
        v: (i % 50) as f64 / 10.0,
    };
    (0..count).map(of).collect()
}

fn read<S: Store<Error: std::fmt::Debug>>(db: &Database<S>, from: i64, to: i64) -> Vec<Reading> {
    let mut out = Vec::new();
    let more = db.read(ONE, from, to, usize::MAX, &mut out);
    assert!(!more.expect("a range"));
    out
}

fn summaries(db: &Database<SqliteStore>, series: Series, step: Step) -> Vec<Summary> {
    let mut out = Vec::new();
    db.summaries(series, step, 0, TIMES, &mut out)
        .expect("summaries");
    out
}

/// A file that is gone with its test.
struct File(PathBuf);

impl File {
    fn new(name: &str) -> Self {
        let file = Self(std::env::temp_dir().join(format!("{name}-{}.db", std::process::id())));
        let _ = std::fs::remove_file(&file.0);
        file
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn open(path: &Path) -> Database<SqliteStore> {
    Database::open(SqliteStore::open(path).expect("a store")).expect("a database")
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: i64) -> i64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as i64
    }
}

/// Writes in order and out of it, days closed, readings and summaries
/// deleted, and the database opened again, at random: a range and the
/// summaries are always those of the map.
#[test]
fn it_holds_what_was_written() {
    for seed in 0..12 {
        let file = File::new(&format!("model-{seed}"));
        let mut db = open(&file.0);
        let mut random = Random(seed);
        let mut held: BTreeMap<Series, BTreeMap<i64, f64>> = BTreeMap::new();
        let mut now = START;
        // The first day that is not closed, and that still has readings.
        let (mut closed, mut kept) = (0, 0);
        for _ in 0..400 {
            now += random.below(2 * HOUR);
            match random.below(20) {
                0 => {
                    db.close(now).expect("closed");
                    closed = (now - GRACE) / DAY;
                }
                1 => {
                    let before = now - random.below(5 * DAY);
                    db.delete_readings(before).expect("deleted");
                    kept = (before / DAY).min(closed).max(kept);
                    for held in held.values_mut() {
                        held.retain(|t, _| t / DAY >= kept);
                    }
                }
                2 => {
                    drop(db);
                    db = open(&file.0);
                }
                _ => {
                    let source = random.below(3) as u16;
                    let late = [0, 0, 0, HOUR, 3 * DAY][random.below(5) as usize];
                    let mut sent = Vec::new();
                    for channel in 0..2 {
                        // Some times come twice, and not in order.
                        let one = |_| Reading {
                            t: (now - late - random.below(4 * HOUR)) / 1000 * 1000,
                            v: random.below(1000) as f64 / 10.0,
                        };
                        sent.push((channel, (0..90).map(one).collect::<Vec<_>>()));
                    }
                    let given: Vec<_> = sent.iter().map(|(c, r)| (*c, r.as_slice())).collect();
                    let written = db.write(now, source, &given).expect("written");
                    let mut old = 0;
                    for (channel, readings) in &sent {
                        let series = Series {
                            source,
                            channel: *channel,
                        };
                        for r in readings {
                            if r.t / DAY < kept {
                                old += 1;
                            } else {
                                held.entry(series).or_default().insert(r.t, r.v);
                            }
                        }
                    }
                    assert_eq!((written.kept, written.old), (180 - old, old));
                    let rows = db.store().written();
                    db.write(now, source, &given).expect("written");
                    assert_eq!(db.store().written(), rows, "the same again");
                }
            }
            for (&series, held) in &held {
                let from = now - random.below(9 * DAY);
                let to = from + [MINUTE, HOUR, 9 * DAY][random.below(3) as usize];
                let mut out = Vec::new();
                let limit = [3, 200, usize::MAX][random.below(3) as usize];
                let more = db.read(series, from, to, limit, &mut out).expect("a range");
                let right = held.range(from..=to).map(|(&t, &v)| Reading { t, v });
                assert_eq!(
                    more,
                    right.clone().count() > limit,
                    "{series:?} {from}..={to}"
                );
                assert!(
                    out.into_iter().eq(right.take(limit)),
                    "{series:?} {from}..={to}"
                );

                // From a day that still has all of its readings, to the
                // beginning of a step or any other time.
                let from = from.max(kept * DAY);
                let to = to - [0, to % HOUR][random.below(2) as usize];
                let step = [Step::Minute, Step::Hour, Step::Day][random.below(3) as usize];
                let mut out = Vec::new();
                db.summaries(series, step, from, to, &mut out)
                    .expect("summaries");
                let held: Vec<_> = held.iter().map(|(&t, &v)| Reading { t, v }).collect();
                let mut right = summarize(&held, step.millis());
                right.retain(|s| from <= s.t && s.t <= to);
                assert_eq!(out, right, "{series:?} {step:?} {from}..={to}");
            }
        }
        for (&series, held) in &held {
            let held: Vec<_> = held.iter().map(|(&t, &v)| Reading { t, v }).collect();
            for step in [Step::Minute, Step::Hour, Step::Day] {
                let mut told = summaries(&db, series, step);
                told.retain(|s| s.t / DAY >= kept);
                assert_eq!(told, summarize(&held, step.millis()), "{series:?} {step:?}");
            }
        }
    }
}

#[test]
fn an_arrival_is_a_row_and_a_block_another() {
    let mut db = memory();
    let all = readings(START, 10_000, 8640);
    for (i, new) in all.chunks(30).enumerate() {
        let now = START + (i as i64 + 1) * 300_000;
        let channels: Vec<_> = (0..8).map(|channel| (channel, new)).collect();
        db.write(now, 0, &channels).expect("written");
    }
    let blocks = 8 * (8640 / BLOCK);
    assert_eq!(db.store().written(), 288 + blocks);
    db.close(START + DAY + GRACE).expect("closed");
    assert_eq!(db.store().written(), 288 + blocks + 8 * 3 + 1);
    assert_eq!(read(&db, 0, TIMES), all);
}

#[test]
fn a_day_is_closed_an_hour_after_its_end_and_a_late_reading_counts() {
    let mut db = memory();
    let mut all = readings(START, MINUTE, 1000);
    db.write(START + DAY, 0, &[(0, &all)]).expect("written");
    let before = summaries(&db, ONE, Step::Hour);
    assert_eq!(before, summarize(&all, HOUR));
    db.close(START + DAY + GRACE - 1).expect("closed");
    let rows = db.store().written();
    assert!(db.close(START + DAY + GRACE).expect("closed") > 0);
    assert_eq!(db.close(START + DAY + GRACE), Ok(0));
    assert_eq!(db.store().written(), rows + 4);
    assert_eq!(summaries(&db, ONE, Step::Hour), before);

    let late = Reading {
        t: START + 30_000,
        v: 99.0,
    };
    db.write(START + 2 * DAY, 0, &[(0, &[late])])
        .expect("written");
    all.insert(1, late);
    assert_eq!(read(&db, 0, TIMES), all);
    assert_eq!(summaries(&db, ONE, Step::Hour), summarize(&all, HOUR));
}

#[test]
fn many_late_readings_part_a_block() {
    let mut db = memory();
    let all = readings(START, 1000, 4000);
    let (even, odd): (Vec<_>, Vec<_>) = all.iter().partition(|r| r.t % 10_000 == 0);
    db.write(START + DAY, 0, &[(0, &even)]).expect("written");
    db.write(START + DAY, 0, &[(0, &odd)]).expect("written");
    assert_eq!(read(&db, 0, TIMES), all);
    let mut largest = 0;
    let size = &mut |_, block: &[u8]| {
        largest = largest.max(block.len());
        true
    };
    db.store()
        .scan(Table::Block, 0, i64::MAX, size)
        .expect("blocks");
    assert!(largest < 1000, "{largest} bytes");
}

#[test]
fn summaries_outlive_the_readings() {
    let mut db = memory();
    let all = readings(START, MINUTE, 3 * 1440);
    let now = START + 3 * DAY + GRACE;
    db.write(now, 0, &[(0, &all)]).expect("written");
    assert_eq!(db.delete_readings(now), Ok(0), "no day is closed");
    db.close(now).expect("closed");
    let by_day = summaries(&db, ONE, Step::Day);
    assert_eq!(by_day.len(), 3);

    // The block across midnight stays, but not what it has of before.
    let blocks = 2 * 1440 / BLOCK;
    assert_eq!(db.delete_readings(START + 2 * DAY + HOUR), Ok(blocks));
    assert_eq!(read(&db, 0, TIMES), all[2 * 1440..]);
    let old = db.write(now, 0, &[(0, &all[..5])]).expect("written");
    assert_eq!((old.kept, old.old), (0, 5));

    db.delete_readings(START + 3 * DAY).expect("deleted");
    assert_eq!(read(&db, 0, TIMES), []);
    assert_eq!(summaries(&db, ONE, Step::Day), by_day);
    assert_eq!(db.delete_summaries(Step::Hour, START + 2 * DAY), Ok(2));
    assert_eq!(summaries(&db, ONE, Step::Hour).len(), 24);
    assert_eq!(summaries(&db, ONE, Step::Minute).len(), 3 * 1440);
}

#[test]
fn what_was_deleted_does_not_come_back() {
    let mut db = memory();
    let now = START + 2 * DAY + GRACE;
    db.write(now, 0, &[(0, &readings(START, HOUR, 48))])
        .expect("written");
    db.close(now).expect("closed");
    db.delete_summaries(Step::Hour, START + DAY)
        .expect("deleted");
    let count = |db: &Database<SqliteStore>, table| {
        let (mut rows, mut bytes) = (0, 0);
        let add = &mut |_, row: &[u8]| {
            rows += 1;
            bytes += row.len();
            true
        };
        db.store().scan(table, 0, i64::MAX, add).expect("rows");
        (rows, bytes)
    };
    // A late reading of the day whose hours were deleted.
    assert_eq!(count(&db, Table::Summary).0, 5);
    db.write(now, 0, &[(0, &readings(START + 1, 1, 1))])
        .expect("written");
    assert_eq!(count(&db, Table::Summary).0, 5);

    // Readings that are in no block are deleted from the open row.
    let before = count(&db, Table::Open).1;
    db.delete_readings(START + 2 * DAY).expect("deleted");
    assert!(count(&db, Table::Open).1 < before / 2);
}

#[test]
fn what_cannot_be_stored_is_left_out_and_told() {
    let mut db = memory();
    let at = |t| Reading { t, v: 1.0 };
    let sent = [
        at(START),
        at(START + AHEAD),
        at(START + AHEAD + 1),
        at(-1),
        Reading {
            t: START,
            v: f64::NAN,
        },
    ];
    let written = Written {
        kept: 2,
        old: 0,
        wrong_time: 2,
        not_finite: 1,
    };
    assert_eq!(db.write(START, 0, &[(0, &sent)]), Ok(written));
    assert_eq!(read(&db, i64::MIN, i64::MAX), sent[..2]);
    assert_eq!(db.write(START, SOURCES, &[]), Err(Error::Series));
    let channel = [(CHANNELS, &sent[..])];
    assert_eq!(db.write(START, 0, &channel), Err(Error::Series));
    // The largest numbers and times do not reach into another series.
    let last = Series {
        source: SOURCES - 1,
        channel: CHANNELS - 1,
    };
    let all = readings(TIMES - 200, 1, 200);
    db.write(i64::MAX, last.source, &[(last.channel, &all)])
        .expect("written");
    db.close(i64::MAX).expect("closed");
    let mut out = Vec::new();
    db.read(last, i64::MIN, i64::MAX, usize::MAX, &mut out)
        .expect("a range");
    assert_eq!(out, all);
    assert_eq!(summaries(&db, last, Step::Day), summarize(&all, DAY));
    assert_eq!(read(&db, i64::MIN, i64::MAX), sent[..2]);
}

/// A store that fails at the write of a given number, or at the commit
/// after the last.
struct Failing {
    store: SqliteStore,
    left: usize,
}

impl Failing {
    fn step(&mut self) -> Result<(), &'static str> {
        self.left = self.left.checked_sub(1).ok_or("lost")?;
        Ok(())
    }
}

impl Store for Failing {
    type Error = &'static str;

    fn put(&mut self, table: Table, key: i64, value: &[u8]) -> Result<(), Self::Error> {
        self.step()?;
        self.store.put(table, key, value).map_err(|_| "sqlite")
    }

    fn delete(&mut self, table: Table, from: i64, to: i64) -> Result<usize, Self::Error> {
        self.step()?;
        self.store.delete(table, from, to).map_err(|_| "sqlite")
    }

    fn scan(
        &self,
        table: Table,
        from: i64,
        to: i64,
        each: &mut dyn FnMut(i64, &[u8]) -> bool,
    ) -> Result<(), Self::Error> {
        self.store.scan(table, from, to, each).map_err(|_| "sqlite")
    }

    fn commit(&mut self) -> Result<(), Self::Error> {
        self.step()?;
        self.store.commit().map_err(|_| "sqlite")
    }
}

#[test]
fn a_write_that_is_lost_leaves_nothing_and_can_be_sent_again() {
    let first = readings(START, 1000, 300);
    // Into the blocks that are there, and enough for new ones.
    let second: Vec<_> = readings(START + 500, 1000, 700);
    for left in 0.. {
        let file = File::new(&format!("lost-{left}"));
        open(&file.0)
            .write(START + DAY, 0, &[(0, &first)])
            .expect("written");
        let store = SqliteStore::open(&file.0).expect("a store");
        let mut db = Database::open(Failing { store, left }).expect("a database");
        let written = db.write(START + DAY, 0, &[(0, &second)]);
        if written.is_ok() {
            assert!(left > 5, "{left} writes");
            break;
        }
        assert_eq!(written, Err(Error::Store("lost")));
        let mut out = Vec::new();
        assert_eq!(db.read(ONE, 0, 1, 1, &mut out), Err(Error::Broken));
        assert_eq!(db.write(START, 0, &[]), Err(Error::Broken));
        drop(db);

        let mut db = open(&file.0);
        assert_eq!(read(&db, 0, TIMES), first);
        db.write(START + DAY, 0, &[(0, &second)]).expect("written");
        assert_eq!(read(&db, 0, TIMES).len(), 1000);
    }
}

#[test]
fn after_a_loss_nothing_is_told_as_done() {
    let now = START + 2 * DAY;
    type Change = fn(&mut Database<Failing>) -> Result<i64, Error<&'static str>>;
    let changes: [Change; 3] = [
        |db| db.close(START + 2 * DAY),
        |db| db.delete_readings(START + DAY).map(|rows| rows as i64),
        |db| {
            db.delete_summaries(Step::Hour, START + DAY)
                .map(|rows| rows as i64)
        },
    ];
    for (i, change) in changes.into_iter().enumerate() {
        for left in 0.. {
            let mut db = memory();
            db.write(now, 0, &[(0, &readings(START, MINUTE, 1440))])
                .expect("written");
            if i > 0 {
                db.close(now).expect("closed");
            }
            let store = db.into_store().expect("a store");
            let mut db = Database::open(Failing { store, left }).expect("a database");
            if change(&mut db).is_ok() {
                assert!(left > 1, "{left} writes");
                break;
            }
            assert_eq!(change(&mut db), Err(Error::Broken), "{i}, {left} writes");
            // Its open transaction may not be committed by another database.
            assert!(matches!(db.into_store(), Err(Error::Broken)));
        }
    }
}

#[test]
fn a_wrong_row_is_an_error() {
    let file = File::new("wrong");
    let mut db = open(&file.0);
    db.write(START + DAY, 0, &[(0, &readings(START, 1000, 200))])
        .expect("written");
    drop(db);
    let mut store = SqliteStore::open(&file.0).expect("a store");
    let last = START + 127 * 1000;
    store.put(Table::Block, last, &[9, 9, 9]).expect("put");
    store.commit().expect("commit");
    let db = Database::open(store).expect("a database");
    let mut out = Vec::new();
    assert_eq!(db.read(ONE, 0, TIMES, 1, &mut out), Err(Error::Corrupt));
    drop(db);

    // An open reading at 5, behind a last block that ends at 9.
    let block = encode(&[Reading { t: 5, v: 1.0 }]);
    let behind = [&[0, 10, block.len() as u8], &block[..]].concat();
    for (table, key, row) in [
        (Table::Open, 0, &[200, 1][..]),
        (Table::Open, 1 << 20, &[]),
        (Table::Open, i64::from(SOURCES), &[]),
        (Table::Open, 0, &behind),
        (Table::Meta, 0, &[200, 1]),
    ] {
        let mut store = SqliteStore::open(":memory:").expect("a store");
        store.put(table, key, row).expect("put");
        assert!(matches!(Database::open(store), Err(Error::Corrupt)));
    }
}
