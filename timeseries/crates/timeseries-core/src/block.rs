//! A block: the readings of one series, in the order of their times, as
//! two columns.
//!
//! ```text
//! block  = count:varint times:column values:column
//! times  = first:signed step:varint (delta - step:varint)*   none of the last if all are 0
//! values = 0..=6  first:signed difference:signed*            whole numbers of 10^-n
//!        | 255    (head:byte byte*)*                         XOR with the one before
//! ```

use crate::bytes::{Cursor, put_column, put_varint, zigzag};
use crate::{Corrupt, Reading};
use alloc::vec::Vec;

const POWERS: [f64; 7] = [1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6];
const XOR: u8 = 255;

/// Packs readings whose times rise.
#[must_use]
pub fn encode(readings: &[Reading]) -> Vec<u8> {
    debug_assert!(readings.is_sorted_by(|a, b| a.t < b.t));
    let mut out = Vec::with_capacity(16 + readings.len() * 3);
    put_varint(&mut out, readings.len() as u64);
    put_column(&mut out, &encode_times(readings.iter().map(|r| r.t)));
    put_column(&mut out, &encode_values(readings.iter().map(|r| r.v)));
    out
}

/// Adds the readings from `from` to `to`, both taken in, to `out`. Says
/// whether the block goes on to `to` or past it, so that no later block
/// can have a reading of the range.
///
/// # Errors
///
/// If the bytes are not a block. What was read until then is in `out`.
pub fn decode_range(
    block: &[u8],
    from: i64,
    to: i64,
    out: &mut Vec<Reading>,
) -> Result<bool, Corrupt> {
    let mut cursor = Cursor(block);
    let count = cursor.varint()?;
    let times = cursor.column()?;
    let values = cursor.column()?;
    if count == 0 {
        return Ok(false);
    }
    let mut times = Times::new(times)?;
    let mut values = Values::new(values)?;
    for _ in 0..count {
        let t = times.next()?;
        if t > to {
            return Ok(true);
        }
        let v = values.next()?;
        if t >= from {
            out.push(Reading {
                t,
                v: values.value(v),
            });
        }
        if t == to {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn encode_times(times: impl Iterator<Item = i64> + Clone) -> Vec<u8> {
    let deltas = times
        .clone()
        .zip(times.clone().skip(1))
        .map(|(a, b)| b.wrapping_sub(a) as u64);
    let step = deltas.clone().min().unwrap_or(0);
    let mut out = Vec::new();
    put_varint(&mut out, zigzag(times.clone().next().unwrap_or(0)));
    put_varint(&mut out, step);
    if deltas.clone().any(|delta| delta != step) {
        deltas.for_each(|delta| put_varint(&mut out, delta - step));
    }
    out
}

/// The times of a column, one after the other.
pub(crate) struct Times<'a> {
    rest: Cursor<'a>,
    step: u64,
    even: bool,
    next: Option<i64>,
    last: i64,
}

impl<'a> Times<'a> {
    pub fn new(mut rest: Cursor<'a>) -> Result<Self, Corrupt> {
        let first = rest.signed()?;
        let step = rest.varint()?;
        Ok(Self {
            even: rest.0.is_empty(),
            rest,
            step,
            next: Some(first),
            last: first,
        })
    }

    #[inline]
    pub fn next(&mut self) -> Result<i64, Corrupt> {
        if let Some(first) = self.next.take() {
            return Ok(first);
        }
        let more = if self.even { 0 } else { self.rest.varint()? };
        let delta = self.step.checked_add(more).filter(|&delta| delta > 0);
        self.last = delta
            .and_then(|delta| self.last.checked_add_unsigned(delta))
            .ok_or(Corrupt)?;
        Ok(self.last)
    }
}

/// `v` as a whole number of `1 / power`, if that gives `v` back to the bit.
fn whole(v: f64, power: f64) -> Option<i64> {
    let scaled = v * power;
    // Beyond this not every whole number is a float.
    if scaled.is_nan() || scaled.abs() >= 9e15 {
        return None;
    }
    let n = (scaled + if scaled < 0.0 { -0.5 } else { 0.5 }) as i64;
    ((n as f64 / power).to_bits() == v.to_bits()).then_some(n)
}

pub(crate) fn encode_values(values: impl Iterator<Item = f64> + Clone) -> Vec<u8> {
    let mut out = Vec::new();
    let decimals = POWERS
        .iter()
        .position(|&power| values.clone().all(|v| whole(v, power).is_some()));
    if let Some(decimals) = decimals {
        out.push(decimals as u8);
        let mut last = 0;
        for n in values.filter_map(|v| whole(v, POWERS[decimals])) {
            put_varint(&mut out, zigzag(n - last));
            last = n;
        }
        return out;
    }
    out.push(XOR);
    let mut last = 0;
    for v in values {
        // The head has how many bytes are 0 above and below the others.
        let bits = v.to_bits();
        let xor = bits ^ last;
        last = bits;
        let above = xor.leading_zeros() / 8;
        let below = if xor == 0 {
            0
        } else {
            xor.trailing_zeros() / 8
        };
        out.push((above << 4 | below) as u8);
        out.extend_from_slice(&(xor >> (below * 8)).to_le_bytes()[..(8 - above - below) as usize]);
    }
    out
}

/// The values of a column, one after the other, each as it is stored:
/// [`Values::value`] is the float, for those that are wanted.
pub(crate) struct Values<'a> {
    rest: Cursor<'a>,
    power: Option<f64>,
    last: u64,
}

impl<'a> Values<'a> {
    pub fn new(mut rest: Cursor<'a>) -> Result<Self, Corrupt> {
        let power = match rest.byte()? {
            XOR => None,
            n => Some(*POWERS.get(usize::from(n)).ok_or(Corrupt)?),
        };
        Ok(Self {
            rest,
            power,
            last: 0,
        })
    }

    #[inline]
    pub fn next(&mut self) -> Result<u64, Corrupt> {
        if self.power.is_some() {
            self.last = self.last.wrapping_add(self.rest.signed()? as u64);
            return Ok(self.last);
        }
        let head = usize::from(self.rest.byte()?);
        let (above, below) = (head >> 4, head & 15);
        let len = 8usize.checked_sub(above + below).ok_or(Corrupt)?;
        let mut xor = [0; 8];
        xor[below..below + len].copy_from_slice(self.rest.take(len)?);
        self.last ^= u64::from_le_bytes(xor);
        Ok(self.last)
    }

    #[inline]
    pub fn value(&self, stored: u64) -> f64 {
        match self.power {
            Some(power) => stored as i64 as f64 / power,
            None => f64::from_bits(stored),
        }
    }
}
