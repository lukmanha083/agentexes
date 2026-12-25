//! What the module imports (contract 07 §4), and the store made of the
//! imports that are a store's.

use ravm_core::store::{MAX_KEY_BYTES, MAX_VALUE_BYTES, Row, Store, StoreError};
use ravm_format::wire::write_uleb;

/// A read found no row.
pub const NONE: i64 = -1;
/// A read or a commit failed.
pub const FAILED: i64 = -2;

/// The tag of a `put` in a commit (contract 07 §4.3).
pub const PUT: u8 = 0x01;
/// The tag of a `delete`.
pub const DELETE: u8 = 0x02;
/// The tag of a `delete_range` with an end.
pub const DELETE_RANGE: u8 = 0x03;
/// The tag of a `delete_range` to the end of the table.
pub const DELETE_FROM: u8 = 0x04;

/// The imports of the module (contract 07 §4): what a host gives it.
///
/// A read that finds a row gives its lengths, and the host keeps the
/// row until [`Host::take`] copies it, which is the next call.
pub trait Host {
    /// The length of the value under `key`, [`NONE`] or [`FAILED`].
    fn get(&self, table: &str, key: &[u8]) -> i64;
    /// Of the row with the least key `≥ from`: the length of its key in
    /// the upper 32 bits and of its value in the lower; [`NONE`] or
    /// [`FAILED`].
    fn next(&self, table: &str, from: &[u8]) -> i64;
    /// The same of the row with the greatest key `< before`, or of the
    /// last row of the table without `before`.
    fn prev(&self, table: &str, before: Option<&[u8]>) -> i64;
    /// Copies what the last read found into `into`: the value for `get`,
    /// the key and then the value for the others. 0 if it did.
    fn take(&self, into: &mut [u8]) -> i32;
    /// Does the writes of a whole transaction and commits it. 0 if all
    /// of them are in the store, and anything else if none is.
    fn commit(&self, writes: &[u8]) -> i32;
    /// Fills `into` with random bytes, fit for secrets (contract 09
    /// §9.2). It does not fail.
    fn random(&self, into: &mut [u8]);
    /// Takes a line of the log: `level` is 0 `debug` to 3 `error`, and
    /// `line` is UTF-8, data of the line and never lines of its own.
    fn log(&self, level: u8, line: &[u8]);
}

/// The store behind the imports: reads go to the host at once, and
/// writes are gathered in the layout of contract 07 §4.3 until
/// [`Store::commit`] gives them to it in one call.
///
/// It is to be used under `ravm_core::pending::Pending`, which reads
/// through the writes that are held, checks tables, keys and values, and
/// does nothing more once an operation has failed. By itself this store
/// does not read what it was given to write.
#[derive(Debug)]
pub struct HostStore<H> {
    host: H,
    writes: Vec<u8>,
}

impl<H: Host> HostStore<H> {
    /// A store over the imports `host`, with nothing to commit.
    pub fn new(host: H) -> Self {
        Self {
            host,
            writes: Vec::new(),
        }
    }

    /// A length the host gave, if it is one a row can have.
    fn length(given: i64, most: usize) -> Result<usize, StoreError> {
        usize::try_from(given)
            .ok()
            .filter(|length| *length <= most)
            .ok_or(StoreError::Failed)
    }

    /// The row the host found, of which `found` gives the lengths.
    fn row(&self, found: i64) -> Result<Option<Row>, StoreError> {
        if found == NONE {
            return Ok(None);
        }
        if found < 0 {
            return Err(StoreError::Failed);
        }
        let key = Self::length(found >> 32, MAX_KEY_BYTES)?;
        // A key has at least one byte (contract 06 §2.1).
        if key == 0 {
            return Err(StoreError::Failed);
        }
        let value = Self::length(found & 0xffff_ffff, MAX_VALUE_BYTES)?;
        let mut row = vec![0; key + value];
        if self.host.take(&mut row) != 0 {
            return Err(StoreError::Failed);
        }
        let value = row.split_off(key);
        Ok(Some((row, value)))
    }

    /// Adds a write with this tag and table to what is gathered.
    fn write(&mut self, tag: u8, table: &str, parts: &[&[u8]]) {
        self.writes.push(tag);
        for part in [table.as_bytes()].iter().chain(parts) {
            write_uleb(&mut self.writes, part.len() as u64);
            self.writes.extend_from_slice(part);
        }
    }
}

impl<H: Host + core::fmt::Debug> Store for HostStore<H> {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        let found = self.host.get(table, key);
        if found == NONE {
            return Ok(None);
        }
        let mut value = vec![0; Self::length(found, MAX_VALUE_BYTES)?];
        if self.host.take(&mut value) != 0 {
            return Err(StoreError::Failed);
        }
        Ok(Some(value))
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.write(PUT, table, &[key, value]);
        Ok(())
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.write(DELETE, table, &[key]);
        Ok(())
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        match to {
            Some(to) => self.write(DELETE_RANGE, table, &[from, to]),
            None => self.write(DELETE_FROM, table, &[from]),
        }
        Ok(())
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.row(self.host.next(table, from))
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.row(self.host.prev(table, before))
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        let writes = core::mem::take(&mut self.writes);
        if self.host.commit(&writes) == 0 {
            Ok(())
        } else {
            Err(StoreError::Failed)
        }
    }
}
