//! A time-series database: readings packed into blocks of columns, read
//! by ranges of time, summarized by minute, hour and day, and deleted by
//! age. No clock and no I/O: the caller gives the time and the
//! [`Store`] of the rows (`timeseries/README.md`).
#![no_std]

extern crate alloc;

mod block;
mod bytes;
mod database;
mod store;
mod summary;

pub use block::{decode_range, encode};
pub use database::{
    AHEAD, BLOCK, CHANNELS, Database, Error, GRACE, SOURCES, Series, Step, TIMES, Written,
};
pub use store::{Store, Table};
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
