//! The two ways to keep readings in SQLite. Each counts the rows it
//! writes as SQLite counts what a statement changed.

use crate::load::{DAY, HOUR, MINUTE, START};
use rusqlite::{Connection, params};
use std::error::Error;
use std::path::Path;
use timeseries_core::{
    Reading, Summary, decode_range, decode_summaries, encode, encode_summaries, summarize,
};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub trait Layout {
    /// Keeps what a device sent, in one commit.
    fn arrive(&mut self, now: i64, device: usize, new: &[&[Reading]]) -> Result<()>;
    /// The readings of a series from `from` to `to`, both taken in.
    fn range(&self, series: usize, from: i64, to: i64, out: &mut Vec<Reading>) -> Result<()>;
    /// The summaries by hour of whole days that are over.
    fn by_hour(&self, series: usize, from: i64, to: i64, out: &mut Vec<Summary>) -> Result<()>;
    /// Deletes what is older, and says how many rows that took.
    fn delete_before(&mut self, t: i64) -> Result<usize>;
    fn written(&self) -> usize;
    fn connection(&self) -> &Connection;

    /// The bytes of the database.
    fn size(&self) -> Result<i64> {
        let pragma = |name| {
            self.connection()
                .pragma_query_value(None, name, |row| row.get::<_, i64>(0))
        };
        Ok(pragma("page_count")? * pragma("page_size")?)
    }
}

/// A commit is not synced: what is measured is rows and reading.
fn open(path: &Path, cache_kib: i64, tables: &str) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.pragma_update(None, "synchronous", "OFF")?;
    db.pragma_update(None, "cache_size", -cache_kib)?;
    db.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    db.execute_batch(tables)?;
    Ok(db)
}

/// One row for a reading.
pub struct Rows {
    db: Connection,
    written: usize,
}

impl Rows {
    pub fn new(path: &Path, cache_kib: i64) -> Result<Self> {
        let db = open(
            path,
            cache_kib,
            "CREATE TABLE reading (series INTEGER, t INTEGER, v REAL NOT NULL,
             PRIMARY KEY (series, t)) WITHOUT ROWID",
        )?;
        Ok(Self { db, written: 0 })
    }
}

impl Layout for Rows {
    fn arrive(&mut self, _: i64, device: usize, new: &[&[Reading]]) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            let mut insert = tx.prepare_cached("INSERT INTO reading VALUES (?1, ?2, ?3)")?;
            for (series, new) in (device * new.len()..).zip(new) {
                for r in *new {
                    self.written += insert.execute(params![series as i64, r.t, r.v])?;
                }
            }
        }
        Ok(tx.commit()?)
    }

    fn range(&self, series: usize, from: i64, to: i64, out: &mut Vec<Reading>) -> Result<()> {
        let mut select = self.db.prepare_cached(
            "SELECT t, v FROM reading WHERE series = ?1 AND t BETWEEN ?2 AND ?3 ORDER BY t",
        )?;
        let mut rows = select.query(params![series as i64, from, to])?;
        while let Some(row) = rows.next()? {
            out.push(Reading {
                t: row.get(0)?,
                v: row.get(1)?,
            });
        }
        Ok(())
    }

    fn by_hour(&self, series: usize, from: i64, to: i64, out: &mut Vec<Summary>) -> Result<()> {
        let mut select = self.db.prepare_cached(
            "SELECT t / 3600000 * 3600000 AS hour, count(*), min(v), max(v), sum(v) FROM reading
             WHERE series = ?1 AND t >= ?2 AND t < ?3 GROUP BY hour ORDER BY hour",
        )?;
        let mut rows = select.query(params![series as i64, from, to])?;
        while let Some(row) = rows.next()? {
            out.push(Summary {
                t: row.get(0)?,
                count: row.get::<_, i64>(1)? as u64,
                min: row.get(2)?,
                max: row.get(3)?,
                sum: row.get(4)?,
            });
        }
        Ok(())
    }

    fn delete_before(&mut self, t: i64) -> Result<usize> {
        Ok(self.db.execute("DELETE FROM reading WHERE t < ?1", [t])?)
    }

    fn written(&self) -> usize {
        self.written
    }

    fn connection(&self) -> &Connection {
        &self.db
    }
}

/// Blocks of columns, an open row for each device, and summaries of the
/// days that are over.
pub struct Packed {
    db: Connection,
    written: usize,
    /// How many readings make a block.
    block: usize,
    sensors: usize,
    /// What the open rows hold, by series: what an object that is awake
    /// has in memory.
    open: Vec<Vec<Reading>>,
    /// Whether reading may use `open`, or has to read the open row.
    pub awake: bool,
    /// The first day of each device that is not summarized.
    day: Vec<i64>,
}

impl Packed {
    pub fn new(
        path: &Path,
        cache_kib: i64,
        block: usize,
        devices: usize,
        sensors: usize,
    ) -> Result<Self> {
        let db = open(
            path,
            cache_kib,
            "CREATE TABLE block (key INTEGER PRIMARY KEY, data BLOB NOT NULL);
             CREATE TABLE open (device INTEGER PRIMARY KEY, data BLOB NOT NULL);
             CREATE TABLE summary (series INTEGER, step INTEGER, day INTEGER,
             data BLOB NOT NULL, PRIMARY KEY (series, step, day)) WITHOUT ROWID",
        )?;
        Ok(Self {
            db,
            written: 0,
            block,
            sensors,
            open: vec![Vec::new(); devices * sensors],
            awake: true,
            day: vec![START; devices],
        })
    }
}

/// The bits of a key that are a time.
const LAST: i64 = (1 << 42) - 1;

/// The key of the block of a series whose last reading is at `t`, a time
/// from 1970 to 2109.
fn key(series: usize, t: i64) -> i64 {
    (series as i64) << 42 | t
}

/// The open row: for each series of the device, the length of its block
/// in four bytes, and the block.
fn pack_open(open: &[Vec<Reading>]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for readings in open {
        let block = encode(readings);
        out.extend_from_slice(&u32::try_from(block.len())?.to_le_bytes());
        out.extend_from_slice(&block);
    }
    Ok(out)
}

fn block_in_open(mut open: &[u8], nth: usize) -> Option<&[u8]> {
    let mut block = open;
    for _ in 0..=nth {
        let (len, rest) = open.split_first_chunk()?;
        (block, open) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
    }
    Some(block)
}

impl Layout for Packed {
    fn arrive(&mut self, now: i64, device: usize, new: &[&[Reading]]) -> Result<()> {
        let of_device = device * self.sensors..(device + 1) * self.sensors;
        let tx = self.db.transaction()?;
        for (series, new) in of_device.clone().zip(new) {
            let open = &mut self.open[series];
            open.extend_from_slice(new);
            while open.len() >= self.block {
                let full: Vec<Reading> = open.drain(..self.block).collect();
                self.written += tx
                    .prepare_cached("INSERT INTO block VALUES (?1, ?2)")?
                    .execute(params![key(series, full[full.len() - 1].t), encode(&full)])?;
            }
        }
        if has_any(new) {
            self.written += tx
                .prepare_cached(
                    "INSERT INTO open VALUES (?1, ?2)
                 ON CONFLICT (device) DO UPDATE SET data = excluded.data",
                )?
                .execute(params![
                    device as i64,
                    pack_open(&self.open[of_device.clone()])?
                ])?;
        }
        tx.commit()?;

        while self.day[device] + DAY <= now {
            let day = self.day[device];
            self.day[device] += DAY;
            for series in of_device.clone() {
                let mut readings = Vec::new();
                self.range(series, day, day + DAY - 1, &mut readings)?;
                for step in [MINUTE, HOUR, DAY] {
                    let data = encode_summaries(&summarize(&readings, step));
                    self.written += self
                        .db
                        .prepare_cached("INSERT INTO summary VALUES (?1, ?2, ?3, ?4)")?
                        .execute(params![series as i64, step, day, data])?;
                }
            }
        }
        Ok(())
    }

    fn range(&self, series: usize, from: i64, to: i64, out: &mut Vec<Reading>) -> Result<()> {
        let open = &self.open[series];
        if !self.awake || open.first().is_none_or(|first| from < first.t) {
            let mut select = self.db.prepare_cached(
                "SELECT data FROM block WHERE key BETWEEN ?1 AND ?2 ORDER BY key",
            )?;
            let mut rows = select.query([key(series, from), key(series, LAST)])?;
            while let Some(row) = rows.next()? {
                if decode_range(row.get_ref(0)?.as_blob()?, from, to, out)? {
                    return Ok(());
                }
            }
        }
        if self.awake {
            let from = open.partition_point(|r| r.t < from);
            let to = open.partition_point(|r| r.t <= to);
            out.extend_from_slice(&open[from..to]);
            return Ok(());
        }
        let mut select = self
            .db
            .prepare_cached("SELECT data FROM open WHERE device = ?1")?;
        let mut rows = select.query([(series / self.sensors) as i64])?;
        if let Some(row) = rows.next()? {
            let block = block_in_open(row.get_ref(0)?.as_blob()?, series % self.sensors);
            decode_range(
                block.ok_or("no such series in the open row")?,
                from,
                to,
                out,
            )?;
        }
        Ok(())
    }

    fn by_hour(&self, series: usize, from: i64, to: i64, out: &mut Vec<Summary>) -> Result<()> {
        let mut select = self.db.prepare_cached(
            "SELECT data FROM summary WHERE series = ?1 AND step = 3600000
             AND day >= ?2 AND day < ?3 ORDER BY day",
        )?;
        let mut rows = select.query(params![series as i64, from, to])?;
        while let Some(row) = rows.next()? {
            decode_summaries(row.get_ref(0)?.as_blob()?, from, to - 1, out)?;
        }
        Ok(())
    }

    fn delete_before(&mut self, t: i64) -> Result<usize> {
        // A block that has something younger stays until that is old too.
        let mut deleted = 0;
        for series in 0..self.open.len() {
            deleted += self.db.execute(
                "DELETE FROM block WHERE key >= ?1 AND key < ?2",
                [key(series, 0), key(series, t)],
            )?;
        }
        Ok(deleted)
    }

    fn written(&self) -> usize {
        self.written
    }

    fn connection(&self) -> &Connection {
        &self.db
    }
}

/// Whether a sync brought a reading.
pub fn has_any(new: &[&[Reading]]) -> bool {
    new.iter().any(|new| !new.is_empty())
}

/// The rows of a table.
pub fn count(db: &Connection, table: &str) -> Result<i64> {
    let select = format!("SELECT count(*) FROM {table}");
    Ok(db.query_row(&select, [], |row| row.get(0))?)
}
