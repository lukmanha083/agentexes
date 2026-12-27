//! The time-series database as a Wasm module for a Durable Object. The
//! exports and imports are in `abi.rs`; what they do is here.
//!
//! Everything but the rows and the batch of a device crosses as 64-bit
//! floats, which hold a time in milliseconds exactly. A call gives how
//! many floats it left in the output, or the number of a [`Refusal`]. The
//! layout of each call is at its method.

#[cfg(target_arch = "wasm32")]
mod abi;
mod batch;

use timeseries_core::{Database, Error, Reading, Series, Step, Store, Summary, Written};

/// Why a call gave nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Refusal {
    /// The store failed, or a write failed before: the instance is to be
    /// dropped, and the transaction undone.
    Store = -1,
    /// A row is not what the database wrote.
    Corrupt = -2,
    /// The input is not that of the call: a number that is not whole, or
    /// out of range.
    Input = -3,
    /// A call while another is under way, or before `open`.
    State = -4,
    /// A batch is not one value of the Edge Data Model (contract C3 §2).
    Cbor = -5,
    /// A batch is of another version than 1.
    Version = -6,
    /// A batch is not of the layout of contract C6 §6.5.1.
    Layout = -7,
}

impl<E> From<Error<E>> for Refusal {
    fn from(error: Error<E>) -> Self {
        match error {
            Error::Store(_) | Error::Broken => Self::Store,
            Error::Corrupt => Self::Corrupt,
            Error::Series => Self::Input,
        }
    }
}

type Answer = Result<Vec<f64>, Refusal>;

/// A float as the whole number it is.
fn whole(n: f64) -> Result<i64, Refusal> {
    // Up to here every whole number is a float.
    const MOST: f64 = 9_007_199_254_740_992.0;
    if n.abs() <= MOST && n % 1.0 == 0.0 {
        Ok(n as i64)
    } else {
        Err(Refusal::Input)
    }
}

fn small<T: TryFrom<i64>>(n: f64) -> Result<T, Refusal> {
    T::try_from(whole(n)?).map_err(|_| Refusal::Input)
}

fn series(source: f64, channel: f64) -> Result<Series, Refusal> {
    Ok(Series {
        source: small(source)?,
        channel: small(channel)?,
    })
}

fn step(n: f64) -> Result<Step, Refusal> {
    let n: usize = small(n)?;
    Step::ALL.get(n).copied().ok_or(Refusal::Input)
}

fn told(done: Written) -> Vec<f64> {
    let told = [done.kept, done.old, done.wrong_time, done.not_finite];
    told.map(|n| n as f64).to_vec()
}

/// The calls of the module, over the database that is open.
pub struct Calls<S> {
    db: Option<Database<S>>,
}

impl<S: Store> Calls<S> {
    /// With nothing open.
    #[must_use]
    pub const fn new() -> Self {
        Self { db: None }
    }

    /// Opens what the store holds.
    ///
    /// # Errors
    ///
    /// If the store fails or a row is wrong.
    pub fn open(&mut self, store: S) -> Answer {
        self.db = Some(Database::open(store)?);
        Ok(Vec::new())
    }

    fn db(&mut self) -> Result<&mut Database<S>, Refusal> {
        self.db.as_mut().ok_or(Refusal::State)
    }

    /// `[now, source, (channel, count, (t, v)*)*]` to `[kept, old,
    /// wrong time, not finite]`.
    ///
    /// # Errors
    ///
    /// If the input is wrong, before anything is written, or the store
    /// fails.
    pub fn write(&mut self, input: &[f64]) -> Answer {
        let (&[now, source], mut rest) = input.split_first_chunk().ok_or(Refusal::Input)?;
        let mut channels: Vec<(u8, Vec<Reading>)> = Vec::new();
        while let Some((&[channel, count], more)) = rest.split_first_chunk() {
            let count = small::<usize>(count)?.checked_mul(2);
            let sent = count.and_then(|count| more.split_at_checked(count));
            let (sent, more) = sent.ok_or(Refusal::Input)?;
            let one = |&[t, v]: &[f64; 2]| whole(t).map(|t| Reading { t, v });
            let readings = sent
                .as_chunks()
                .0
                .iter()
                .map(one)
                .collect::<Result<_, _>>()?;
            channels.push((small(channel)?, readings));
            rest = more;
        }
        if !rest.is_empty() {
            return Err(Refusal::Input);
        }
        let channels: Vec<_> = channels.iter().map(|(c, r)| (*c, r.as_slice())).collect();
        let done = self.db()?.write(whole(now)?, small(source)?, &channels)?;
        Ok(told(done))
    }

    /// `[now, source]` and the bytes of a batch (contract C6 §6.5.1) to
    /// what [`Calls::write`] gives.
    ///
    /// # Errors
    ///
    /// If the input or the batch is wrong, before anything is written, or
    /// the store fails.
    pub fn batch(&mut self, input: &[f64], bytes: &[u8]) -> Answer {
        let &[now, source] = input else {
            return Err(Refusal::Input);
        };
        let (now, source) = (whole(now)?, small(source)?);
        let channels = batch::readings(bytes)?;
        let channels: Vec<_> = channels.iter().map(|(c, r)| (*c, r.as_slice())).collect();
        Ok(told(self.db()?.write(now, source, &channels)?))
    }

    /// `[source, channel, from, to, limit]` to `[more, (t, v)*]`, where
    /// `more` is 1 if the limit left any out.
    ///
    /// # Errors
    ///
    /// If the input is wrong, the store fails or a row is wrong.
    pub fn read(&mut self, input: &[f64]) -> Answer {
        let &[source, channel, from, to, limit] = input else {
            return Err(Refusal::Input);
        };
        let mut readings = Vec::new();
        let (from, to, limit) = (whole(from)?, whole(to)?, small(limit)?);
        let more = self
            .db()?
            .read(series(source, channel)?, from, to, limit, &mut readings)?;
        let mut out = Vec::with_capacity(1 + 2 * readings.len());
        out.push(f64::from(u8::from(more)));
        out.extend(readings.iter().flat_map(|r| [r.t as f64, r.v]));
        Ok(out)
    }

    /// `[source, channel, step, from, to]` to `(t, count, min, max,
    /// sum)*`.
    ///
    /// # Errors
    ///
    /// As [`Calls::read`].
    pub fn summaries(&mut self, input: &[f64]) -> Answer {
        let &[source, channel, by, from, to] = input else {
            return Err(Refusal::Input);
        };
        let mut found = Vec::new();
        let (series, by) = (series(source, channel)?, step(by)?);
        self.db()?
            .summaries(series, by, whole(from)?, whole(to)?, &mut found)?;
        let one = |s: &Summary| [s.t as f64, s.count as f64, s.min, s.max, s.sum];
        Ok(found.iter().flat_map(one).collect())
    }

    /// `[]` to `(source, channel)*`.
    ///
    /// # Errors
    ///
    /// If nothing is open.
    pub fn series(&mut self, _: &[f64]) -> Answer {
        let all = self.db()?.series();
        Ok(all
            .flat_map(|s| [s.source.into(), s.channel.into()])
            .collect())
    }

    /// `[now]` to `[days]`, those that were closed.
    ///
    /// # Errors
    ///
    /// As [`Calls::read`].
    pub fn close(&mut self, input: &[f64]) -> Answer {
        let &[now] = input else {
            return Err(Refusal::Input);
        };
        Ok(vec![self.db()?.close(whole(now)?)? as f64])
    }

    /// `[what, before]` to `[rows]`, those that were deleted: of the
    /// summaries of a step, or of the readings if `what` is -1.
    ///
    /// # Errors
    ///
    /// As [`Calls::read`].
    pub fn delete(&mut self, input: &[f64]) -> Answer {
        let &[what, before] = input else {
            return Err(Refusal::Input);
        };
        let before = whole(before)?;
        let rows = if what == -1.0 {
            self.db()?.delete_readings(before)?
        } else {
            let step = step(what)?;
            self.db()?.delete_summaries(step, before)?
        };
        Ok(vec![rows as f64])
    }
}

impl<S: Store> Default for Calls<S> {
    fn default() -> Self {
        Self::new()
    }
}
