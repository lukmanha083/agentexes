//! The database: readings come in, are packed into blocks, summarized by
//! day, read by ranges, and deleted by age. The layout of the rows is
//! `timeseries/README.md`; why it is so, `timeseries/research.md`.

use crate::bytes::{Cursor, put_column, put_varint};
use crate::store::{Store, Table};
use crate::{Corrupt, Reading, Summary, decode_range, decode_summaries};
use crate::{encode, encode_summaries, summarize};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// The readings of a full block.
pub const BLOCK: usize = 128;
/// How far ahead of `now` the time of a reading may be.
pub const AHEAD: i64 = 10 * 60_000;
/// How long after its end a day is closed.
pub const GRACE: i64 = HOUR;
/// Sources are numbered below this.
pub const SOURCES: u16 = 1 << 15;
/// The channels of a source are numbered below this.
pub const CHANNELS: u8 = 1 << 6;
/// Times are below this, in the year 2109.
pub const TIMES: i64 = 1 << TIME_BITS;

const TIME_BITS: u32 = 42;
const DAY_BITS: u32 = 16;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// One series: what one channel of a source, such as the temperature of
/// a device, says over time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Series {
    /// The device, below [`SOURCES`].
    pub source: u16,
    /// Which of its sensors, below [`CHANNELS`].
    pub channel: u8,
}

/// The step of a summary. Days are those of UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 60 seconds.
    Minute,
    /// 60 minutes.
    Hour,
    /// 24 hours.
    Day,
}

impl Step {
    /// Every step, the shortest first.
    pub const ALL: [Self; 3] = [Self::Minute, Self::Hour, Self::Day];

    /// Its length in milliseconds.
    #[must_use]
    pub fn millis(self) -> i64 {
        match self {
            Self::Minute => 60_000,
            Self::Hour => HOUR,
            Self::Day => DAY,
        }
    }
}

/// What became of the readings of a write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// Stored, or there already.
    pub kept: usize,
    /// Left out: of a time whose readings were deleted.
    pub old: usize,
    /// Left out: more than [`AHEAD`] ahead of `now`, or not from 1970 to
    /// 2109.
    pub wrong_time: usize,
    /// Left out: not a finite number.
    pub not_finite: usize,
}

/// Why a call did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The store failed. The database is to be opened again.
    Store(E),
    /// A row is not what this crate wrote.
    Corrupt,
    /// The number of a source or a channel is too large.
    Series,
    /// A write failed before, so what is in memory may not be what is
    /// stored. The database is to be opened again.
    Broken,
}

impl<E> From<Corrupt> for Error<E> {
    fn from(_: Corrupt) -> Self {
        Self::Corrupt
    }
}

impl<E: core::fmt::Display> core::fmt::Display for Error<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(error) => write!(f, "the store failed: {error}"),
            Self::Corrupt => f.write_str("a row is not what the database wrote"),
            Self::Series => f.write_str("the number of a source or a channel is too large"),
            Self::Broken => {
                f.write_str("a write failed before: open the database again, over a new store")
            }
        }
    }
}

impl<E: core::fmt::Debug + core::fmt::Display> core::error::Error for Error<E> {}

/// What is in memory of a series.
struct Channel {
    /// The time of the last reading of its last block, or -1. No open
    /// reading is as old.
    sealed: i64,
    /// The readings that are in no block, by time.
    open: Vec<Reading>,
}

/// What was done with the days, by their numbers since 1970.
#[derive(Clone, Copy, Default)]
struct Meta {
    /// Days before this have their summaries.
    closed: i64,
    /// Readings of days before this are deleted.
    readings: i64,
    /// The same of the summaries, by step.
    summaries: [i64; 3],
}

/// A database over a store. What it has in memory is what the store has
/// in [`Table::Open`] and [`Table::Meta`].
pub struct Database<S> {
    store: S,
    sources: BTreeMap<u16, BTreeMap<u8, Channel>>,
    meta: Meta,
    broken: bool,
}

type Outcome<T, S> = Result<T, Error<<S as Store>::Error>>;

fn number(series: Series) -> i64 {
    i64::from(series.source) << 6 | i64::from(series.channel)
}

fn block_key(series: Series, t: i64) -> i64 {
    number(series) << TIME_BITS | t
}

fn summary_key(series: Series, step: Step, day: i64) -> i64 {
    (number(series) << 2 | step as i64) << DAY_BITS | day
}

/// Reads the rows from `from` to `to`, and gives each to `each`, which
/// says whether to go on.
fn scan<S: Store>(
    store: &S,
    table: Table,
    from: i64,
    to: i64,
    mut each: impl FnMut(i64, &[u8]) -> Result<bool, Corrupt>,
) -> Outcome<(), S> {
    let mut result = Ok(true);
    store
        .scan(table, from, to, &mut |key, value| {
            result = each(key, value);
            result == Ok(true)
        })
        .map_err(Error::Store)?;
    result?;
    Ok(())
}

/// Puts `new` among `readings`, both by time; of two with one time the
/// new one stays. Says whether anything changed.
fn merge(readings: &mut Vec<Reading>, new: &[Reading]) -> bool {
    let Some(first) = new.first() else {
        return false;
    };
    let tail = readings.split_off(readings.partition_point(|r| r.t < first.t));
    let mut changed = false;
    let mut old = tail.into_iter().peekable();
    for r in new {
        while let Some(before) = old.next_if(|o| o.t < r.t) {
            readings.push(before);
        }
        let same = old.next_if(|o| o.t == r.t);
        changed |= same.is_none_or(|o| o.v.to_bits() != r.v.to_bits());
        readings.push(*r);
    }
    readings.extend(old);
    changed
}

impl<S: Store> Database<S> {
    /// Opens what the store holds: a database with nothing in it, if that
    /// is nothing.
    ///
    /// # Errors
    ///
    /// If the store fails, or a row is wrong.
    pub fn open(store: S) -> Outcome<Self, S> {
        let mut sources = BTreeMap::new();
        scan(&store, Table::Open, 0, i64::MAX, |key, row| {
            let source = u16::try_from(key).ok().filter(|&source| source < SOURCES);
            let source = source.ok_or(Corrupt)?;
            sources.insert(source, unpack_open(row)?);
            Ok(true)
        })?;
        let mut meta = Meta::default();
        scan(&store, Table::Meta, 0, 0, |_, row| {
            let mut row = Cursor(row);
            let [minute, hour, day] = &mut meta.summaries;
            for mark in [&mut meta.closed, &mut meta.readings, minute, hour, day] {
                *mark = i64::try_from(row.varint()?).map_err(|_| Corrupt)?;
                if *mark > TIMES / DAY {
                    return Err(Corrupt);
                }
            }
            Ok(true)
        })?;
        Ok(Self {
            store,
            sources,
            meta,
            broken: false,
        })
    }

    /// The store below.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// The store below, without the database.
    ///
    /// # Errors
    ///
    /// [`Error::Broken`] after a write that failed: the store has that write
    /// in its open transaction, and is dropped with it.
    pub fn into_store(self) -> Result<S, Error<S::Error>> {
        self.whole()?;
        Ok(self.store)
    }

    /// Every series that was ever written.
    pub fn series(&self) -> impl Iterator<Item = Series> {
        self.sources.iter().flat_map(|(&source, channels)| {
            let of = move |&channel| Series { source, channel };
            channels.keys().map(of)
        })
    }

    /// Stores what a source sent, readings in any order by channel, in
    /// one commit: they are durable when this returns. A reading of a
    /// time that is there already takes its place, so the same write
    /// again changes nothing and writes no row.
    ///
    /// # Errors
    ///
    /// If the source or a channel is out of range, before anything is
    /// written; or if the store fails, or a row is wrong.
    pub fn write(
        &mut self,
        now: i64,
        source: u16,
        channels: &[(u8, &[Reading])],
    ) -> Outcome<Written, S> {
        if source >= SOURCES || channels.iter().any(|&(channel, _)| channel >= CHANNELS) {
            return Err(Error::Series);
        }
        self.change(|db| {
            let mut written = Written::default();
            let mut changed = false;
            for &(channel, readings) in channels {
                let new = db.admit(now, readings, &mut written);
                changed |= db.take(Series { source, channel }, &new)?;
            }
            if changed {
                db.put_open(source)?;
            }
            Ok(written)
        })
    }

    /// Adds the readings from `from` to `to`, both taken in, to `out`, by
    /// time and `limit` at most. Says whether there are more: they begin
    /// after the last one given.
    ///
    /// # Errors
    ///
    /// If the store fails, or a row is wrong.
    pub fn read(
        &self,
        series: Series,
        from: i64,
        to: i64,
        limit: usize,
        out: &mut Vec<Reading>,
    ) -> Outcome<bool, S> {
        self.whole()?;
        self.range(series, from, to, limit, out)
    }

    /// [`Database::read`], also within a change.
    fn range(
        &self,
        series: Series,
        from: i64,
        to: i64,
        limit: usize,
        out: &mut Vec<Reading>,
    ) -> Outcome<bool, S> {
        let Some(channel) = self.channel(series) else {
            return Ok(false);
        };
        // A block may have older readings that a deletion left.
        let from = from.max(self.meta.readings * DAY);
        if from > to {
            return Ok(false);
        }
        let end = out.len().saturating_add(limit);
        if from <= channel.sealed {
            let (first, last) = (block_key(series, from), block_key(series, channel.sealed));
            scan(&self.store, Table::Block, first, last, |_, block| {
                Ok(!decode_range(block, from, to, out)? && out.len() <= end)
            })?;
        }
        if out.len() <= end {
            let open = &channel.open;
            let first = open.partition_point(|r| r.t < from);
            let last = open.partition_point(|r| r.t <= to);
            out.extend_from_slice(&open[first..last]);
        }
        let more = out.len() > end;
        out.truncate(end);
        Ok(more)
    }

    /// Adds the summaries of the steps that begin from `from` to `to`,
    /// both taken in, to `out`, by time. Those of a day that is not
    /// closed are counted from its readings.
    ///
    /// # Errors
    ///
    /// If the store fails, or a row is wrong.
    pub fn summaries(
        &self,
        series: Series,
        step: Step,
        from: i64,
        to: i64,
        out: &mut Vec<Summary>,
    ) -> Outcome<(), S> {
        self.whole()?;
        let from = from.max(0);
        let to = to.min(TIMES - 1);
        if from > to || self.channel(series).is_none() {
            return Ok(());
        }
        let first = summary_key(series, step, from / DAY);
        let last = summary_key(series, step, to / DAY);
        scan(&self.store, Table::Summary, first, last, |_, row| {
            decode_summaries(row, from, to, out)?;
            Ok(true)
        })?;
        let start = from.max(self.meta.closed * DAY);
        let length = step.millis();
        let mut readings = Vec::new();
        self.range(
            series,
            start,
            to - to % length + length - 1,
            usize::MAX,
            &mut readings,
        )?;
        let steps = summarize(&readings, length);
        out.extend(steps.into_iter().filter(|s| from <= s.t && s.t <= to));
        Ok(())
    }

    /// Closes the days that ended [`GRACE`] before `now` or earlier:
    /// stores their summaries, and says how many days those are. To be
    /// called once a day; a reading that comes later still counts.
    ///
    /// # Errors
    ///
    /// If the store fails, or a row is wrong.
    pub fn close(&mut self, now: i64) -> Outcome<i64, S> {
        self.whole()?;
        let end = (now.clamp(0, TIMES - 1) - GRACE) / DAY;
        let days = end - self.meta.closed;
        if days <= 0 {
            return Ok(0);
        }
        self.change(|db| {
            let from = db.meta.closed;
            for series in db.series().collect::<Vec<_>>() {
                db.put_summaries(series, from, end)?;
            }
            db.meta.closed = end;
            db.put_meta()?;
            Ok(days)
        })
    }

    /// Deletes the readings of the days that ended at `before` or
    /// earlier, and says how many rows that took. Only closed days are
    /// deleted, so their summaries stay.
    ///
    /// # Errors
    ///
    /// If the store fails.
    pub fn delete_readings(&mut self, before: i64) -> Outcome<usize, S> {
        self.whole()?;
        let day = (before / DAY).min(self.meta.closed);
        if day <= self.meta.readings {
            return Ok(0);
        }
        self.change(|db| {
            db.meta.readings = day;
            let mut deleted = 0;
            for series in db.series().collect::<Vec<_>>() {
                let (first, last) = (block_key(series, 0), block_key(series, day * DAY - 1));
                deleted += db
                    .store
                    .delete(Table::Block, first, last)
                    .map_err(Error::Store)?;
            }
            for source in db.sources.keys().copied().collect::<Vec<_>>() {
                let mut old = false;
                for (_, channel) in db.sources.get_mut(&source).into_iter().flatten() {
                    let open = &mut channel.open;
                    let first = open.partition_point(|r| r.t < day * DAY);
                    open.drain(..first);
                    old |= first > 0;
                }
                if old {
                    db.put_open(source)?;
                }
            }
            db.put_meta()?;
            Ok(deleted)
        })
    }

    /// Deletes the summaries of a step of the days that ended at `before`
    /// or earlier, and says how many rows that took.
    ///
    /// # Errors
    ///
    /// If the store fails.
    pub fn delete_summaries(&mut self, step: Step, before: i64) -> Outcome<usize, S> {
        self.whole()?;
        let day = (before / DAY).min(self.meta.closed);
        if day <= self.meta.summaries[step as usize] {
            return Ok(0);
        }
        self.change(|db| {
            db.meta.summaries[step as usize] = day;
            let mut deleted = 0;
            for series in db.series().collect::<Vec<_>>() {
                let first = summary_key(series, step, 0);
                let last = summary_key(series, step, day - 1);
                deleted += db
                    .store
                    .delete(Table::Summary, first, last)
                    .map_err(Error::Store)?;
            }
            db.put_meta()?;
            Ok(deleted)
        })
    }

    /// Refuses everything once a change has failed.
    fn whole(&self) -> Outcome<(), S> {
        if self.broken {
            Err(Error::Broken)
        } else {
            Ok(())
        }
    }

    /// Runs a change and commits it. One that fails leaves the database
    /// broken: its memory is ahead of the store.
    fn change<T>(&mut self, change: impl FnOnce(&mut Self) -> Outcome<T, S>) -> Outcome<T, S> {
        self.whole()?;
        self.broken = true;
        let done = change(self)?;
        self.store.commit().map_err(Error::Store)?;
        self.broken = false;
        Ok(done)
    }

    fn channel(&self, series: Series) -> Option<&Channel> {
        self.sources.get(&series.source)?.get(&series.channel)
    }

    /// The readings that may be stored, by time, and the last of those
    /// with one time.
    fn admit(&self, now: i64, readings: &[Reading], written: &mut Written) -> Vec<Reading> {
        let oldest = self.meta.readings * DAY;
        let newest = now.saturating_add(AHEAD).min(TIMES - 1);
        let mut new = Vec::with_capacity(readings.len());
        for &r in readings {
            if !r.v.is_finite() {
                written.not_finite += 1;
            } else if !(0..=newest).contains(&r.t) {
                written.wrong_time += 1;
            } else if r.t < oldest {
                written.old += 1;
            } else {
                written.kept += 1;
                new.push(r);
            }
        }
        new.sort_by_key(|r| r.t);
        new.dedup_by(|later, kept| {
            let same = later.t == kept.t;
            if same {
                *kept = *later;
            }
            same
        });
        new
    }

    /// Stores readings that were admitted, and says whether the open row
    /// of the source is to be written.
    fn take(&mut self, series: Series, new: &[Reading]) -> Outcome<bool, S> {
        if new.is_empty() {
            return Ok(false);
        }
        let channel = self
            .sources
            .entry(series.source)
            .or_default()
            .entry(series.channel)
            .or_insert(Channel {
                sealed: -1,
                open: Vec::new(),
            });
        let (late, fresh) = new.split_at(new.partition_point(|r| r.t <= channel.sealed));
        let changed = merge(&mut channel.open, fresh);
        while channel.open.len() >= BLOCK {
            let full: Vec<Reading> = channel.open.drain(..BLOCK).collect();
            channel.sealed = full[BLOCK - 1].t;
            self.store
                .put(
                    Table::Block,
                    block_key(series, channel.sealed),
                    &encode(&full),
                )
                .map_err(Error::Store)?;
        }
        let late_changed = self.take_late(series, late)?;

        // Days that are closed are summarized again.
        if changed || late_changed {
            let days = new.iter().map(|r| r.t / DAY);
            let closed: BTreeSet<i64> = days.filter(|&day| day < self.meta.closed).collect();
            for day in closed {
                self.put_summaries(series, day, day + 1)?;
            }
        }
        Ok(changed)
    }

    /// Puts readings that are not after the last block into the blocks
    /// they belong to, and says whether that changed any.
    fn take_late(&mut self, series: Series, mut late: &[Reading]) -> Outcome<bool, S> {
        let mut any = false;
        while let Some(first) = late.first() {
            // The first block that ends at or after the reading. There is
            // one: the last block is deleted only with all that is as old.
            let mut found = None;
            let (from, to) = (block_key(series, first.t), block_key(series, TIMES - 1));
            scan(&self.store, Table::Block, from, to, |key, block| {
                let mut readings = Vec::new();
                decode_range(block, 0, TIMES - 1, &mut readings)?;
                found = Some((key & (TIMES - 1), readings));
                Ok(false)
            })?;
            let (end, mut readings) = found.ok_or(Corrupt)?;
            let (here, later) = late.split_at(late.partition_point(|r| r.t <= end));
            late = later;
            if !merge(&mut readings, here) {
                continue;
            }
            any = true;
            // The last reading is that of before, so the last part takes
            // the place of the block.
            let size = if readings.len() < 2 * BLOCK {
                readings.len()
            } else {
                BLOCK
            };
            for part in readings.chunks(size) {
                self.store
                    .put(
                        Table::Block,
                        block_key(series, part[part.len() - 1].t),
                        &encode(part),
                    )
                    .map_err(Error::Store)?;
            }
        }
        Ok(any)
    }

    /// Stores the summaries of a series for the days from `from` to
    /// before `to`, from its readings.
    fn put_summaries(&mut self, series: Series, from: i64, to: i64) -> Outcome<(), S> {
        let mut readings = Vec::new();
        self.range(series, from * DAY, to * DAY - 1, usize::MAX, &mut readings)?;
        for readings in readings.chunk_by(|a, b| a.t / DAY == b.t / DAY) {
            let day = readings[0].t / DAY;
            for step in Step::ALL {
                if day >= self.meta.summaries[step as usize] {
                    let row = encode_summaries(&summarize(readings, step.millis()));
                    self.store
                        .put(Table::Summary, summary_key(series, step, day), &row)
                        .map_err(Error::Store)?;
                }
            }
        }
        Ok(())
    }

    fn put_open(&mut self, source: u16) -> Outcome<(), S> {
        let mut row = Vec::new();
        for (&channel, held) in self.sources.get(&source).into_iter().flatten() {
            row.push(channel);
            put_varint(&mut row, (held.sealed + 1) as u64);
            put_column(&mut row, &encode(&held.open));
        }
        self.store
            .put(Table::Open, i64::from(source), &row)
            .map_err(Error::Store)
    }

    fn put_meta(&mut self) -> Outcome<(), S> {
        let mut row = Vec::new();
        let [minute, hour, day] = self.meta.summaries;
        for mark in [self.meta.closed, self.meta.readings, minute, hour, day] {
            put_varint(&mut row, mark as u64);
        }
        self.store.put(Table::Meta, 0, &row).map_err(Error::Store)
    }
}

fn unpack_open(row: &[u8]) -> Result<BTreeMap<u8, Channel>, Corrupt> {
    let mut row = Cursor(row);
    let mut channels = BTreeMap::new();
    while !row.0.is_empty() {
        let channel = row.byte()?;
        let sealed = i64::try_from(row.varint()?).map_err(|_| Corrupt)? - 1;
        let mut open = Vec::new();
        decode_range(row.column()?.0, i64::MIN, i64::MAX, &mut open)?;
        let after = open.first().is_none_or(|first| sealed < first.t);
        let before = open.last().is_none_or(|last| last.t < TIMES);
        if !after || !before || sealed >= TIMES || channel >= CHANNELS {
            return Err(Corrupt);
        }
        channels.insert(channel, Channel { sealed, open });
    }
    Ok(channels)
}
