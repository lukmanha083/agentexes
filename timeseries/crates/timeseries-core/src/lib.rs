//! Readings of a time series packed into blocks of columns, and their
//! summaries by step of time. No clock and no I/O: whoever stores the
//! bytes gives the readings (`timeseries/research.md` §2).
#![no_std]

extern crate alloc;

mod block;
mod bytes;
mod summary;

pub use block::{decode_range, encode};
pub use summary::{Summary, decode_summaries, encode_summaries, summarize};

/// A number and when it was read, in milliseconds since 1970.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// The time.
    pub t: i64,
    /// The number.
    pub v: f64,
}

/// Bytes that are not what this crate wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Corrupt;

impl core::fmt::Display for Corrupt {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("the bytes are not a block of readings")
    }
}

impl core::error::Error for Corrupt {}
