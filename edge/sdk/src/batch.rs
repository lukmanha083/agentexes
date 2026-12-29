//! A batch of readings, as the cloud takes it under a topic that begins
//! with `telemetry` (contract C6 §6.5.1): rows are added by the clock of
//! the device, which is there from the start, and get their time of day
//! when the batch is written.

use crate::cbor::Writer;

/// A quantity of the device (C6 §6.5.2).
#[derive(Debug, Clone, Copy)]
pub struct Channel {
    /// Its number, 0 to 63, which no other container of the device uses.
    pub number: u8,
    /// The decimals of its values, 0 to 6: with 2, the value 2137 is 21.37.
    pub decimals: u8,
}

/// Up to `ROWS` rows with a value for each of `CHANNELS` channels.
pub struct Batch<const CHANNELS: usize, const ROWS: usize> {
    channels: [Channel; CHANNELS],
    /// When each was read, in milliseconds since the start of the device.
    times: [u64; ROWS],
    values: [[i32; CHANNELS]; ROWS],
    rows: usize,
    /// The last time of day that was given to a row.
    last: i64,
}

impl<const CHANNELS: usize, const ROWS: usize> Batch<CHANNELS, ROWS> {
    /// An empty batch.
    pub const fn new(channels: [Channel; CHANNELS]) -> Self {
        Batch {
            channels,
            times: [0; ROWS],
            values: [[0; CHANNELS]; ROWS],
            rows: 0,
            last: i64::MIN,
        }
    }

    /// How many rows it has.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Adds what was read `at_ms` milliseconds after the start of the
    /// device. Gives false, and adds nothing, if the batch is full or `at_ms`
    /// is not after the row before.
    pub fn add(&mut self, at_ms: u64, values: [i32; CHANNELS]) -> bool {
        let rises = self.rows == 0 || at_ms > self.times[self.rows - 1];
        if self.rows == ROWS || !rises {
            return false;
        }
        self.times[self.rows] = at_ms;
        self.values[self.rows] = values;
        self.rows += 1;
        true
    }

    /// Writes the batch into `buf` and gives its length, or `None` if it has
    /// no row or does not fit. `start_ms` is the time of day at which the
    /// device started: `wall_ms` less the milliseconds since then.
    ///
    /// The clock may have been set back since the last batch. As a device
    /// never gives one time two values, the rows then follow the last one.
    /// The rows stay until [`Batch::clear`].
    pub fn write(&self, start_ms: i64, buf: &mut [u8]) -> Option<usize> {
        let times = &self.times[..self.rows];
        let first = self.first(start_ms)?;
        let step = |at: usize| times[at + 1] - times[at];
        let steps = times.len() - 1;
        let even = (1..steps).all(|at| step(at) == step(0));

        // The keys of a map are in the order of their encoded bytes.
        let mut out = Writer::new(buf);
        out.map(if steps == 0 { 4 } else { 5 });
        out.text("n").uint(times.len() as u64);
        out.text("s").array(CHANNELS);
        for (c, channel) in self.channels.iter().enumerate() {
            out.map(3).text("c").uint(u64::from(channel.number));
            out.text("d").array(times.len());
            let mut before = 0;
            for row in &self.values[..self.rows] {
                let value = i64::from(row[c]);
                out.int(value - before);
                before = value;
            }
            out.text("e").uint(u64::from(channel.decimals));
        }
        out.text("t").int(first);
        out.text("v").uint(1);
        if steps > 0 {
            out.text("dt");
            if even {
                out.uint(step(0));
            } else {
                out.array(steps);
                for at in 0..steps {
                    out.uint(step(at));
                }
            }
        }
        out.done()
    }

    /// The time of day of the first row.
    fn first(&self, start_ms: i64) -> Option<i64> {
        let first = *self.times[..self.rows].first()?;
        Some((start_ms + first as i64).max(self.last.saturating_add(1)))
    }

    /// Empties the batch, after what [`Batch::write`] gave for `start_ms` was
    /// taken.
    pub fn clear(&mut self, start_ms: i64) {
        if let Some(first) = self.first(start_ms) {
            self.last = first + (self.times[self.rows - 1] - self.times[0]) as i64;
        }
        self.rows = 0;
    }
}
