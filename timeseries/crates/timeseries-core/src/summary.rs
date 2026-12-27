//! What the readings of a step of time come to: a minute, an hour, a day.

use crate::block::{Times, Values, encode_times, encode_values};
use crate::bytes::{Cursor, put_column, put_varint};
use crate::{Corrupt, Reading};
use alloc::vec::Vec;

/// The readings from `t` on, until the next step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    /// Where the step begins.
    pub t: i64,
    /// How many readings there are. A step without any has no summary.
    pub count: u64,
    /// The least.
    pub min: f64,
    /// The most.
    pub max: f64,
    /// All of them added up, in the order of their times.
    pub sum: f64,
}

/// Summaries of readings whose times rise, for each step of `step`
/// milliseconds (at least 1) that has one.
#[must_use]
pub fn summarize(readings: &[Reading], step: i64) -> Vec<Summary> {
    let mut out: Vec<Summary> = Vec::new();
    for &Reading { t, v } in readings {
        let start = t - t.rem_euclid(step.max(1));
        match out.last_mut() {
            Some(last) if last.t == start => {
                last.count += 1;
                last.min = last.min.min(v);
                last.max = last.max.max(v);
                last.sum += v;
            }
            _ => out.push(Summary {
                t: start,
                count: 1,
                min: v,
                max: v,
                sum: v,
            }),
        }
    }
    out
}

/// Packs summaries whose times rise, as columns.
#[must_use]
pub fn encode_summaries(summaries: &[Summary]) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, summaries.len() as u64);
    put_column(&mut out, &encode_times(summaries.iter().map(|s| s.t)));
    for column in [
        |s: &Summary| s.min,
        |s: &Summary| s.max,
        |s: &Summary| s.sum,
    ] {
        put_column(&mut out, &encode_values(summaries.iter().map(column)));
    }
    summaries.iter().for_each(|s| put_varint(&mut out, s.count));
    out
}

/// Adds the summaries of the steps that begin from `from` to `to`, both
/// taken in, to `out`.
///
/// # Errors
///
/// If the bytes are not packed summaries.
pub fn decode_summaries(
    packed: &[u8],
    from: i64,
    to: i64,
    out: &mut Vec<Summary>,
) -> Result<(), Corrupt> {
    let mut cursor = Cursor(packed);
    let count = cursor.varint()?;
    let mut times = Times::new(cursor.column()?)?;
    let mut min = Values::new(cursor.column()?)?;
    let mut max = Values::new(cursor.column()?)?;
    let mut sum = Values::new(cursor.column()?)?;
    for _ in 0..count {
        let t = times.next()?;
        let (low, high, all) = (min.next()?, max.next()?, sum.next()?);
        let count = cursor.varint()?;
        if t > to {
            break;
        }
        if t >= from {
            out.push(Summary {
                t,
                count,
                min: min.value(low),
                max: max.value(high),
                sum: sum.value(all),
            });
        }
    }
    Ok(())
}
