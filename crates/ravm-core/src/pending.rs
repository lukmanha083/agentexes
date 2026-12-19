//! A store that keeps the open transaction in memory, over a store that
//! is only ever given whole transactions (contract 06 §2.4).
//!
//! A Durable Object has no transaction that stays open while other
//! events are let in: whatever an event wrote is committed as soon as
//! the event waits. So the writes of the open transaction are held
//! here, reads go through them, and [`Store::commit`] gives them to the
//! store below one after another and commits it, which the adapter does
//! in one event that does not wait. Losing the memory then loses the
//! open transaction and nothing else (§2.2).
//!
//! What reaches the store below is less than what was asked: a row that
//! was put several times is put once, and of a row that was put and
//! deleted again only the delete is left. The delete is not left out:
//! a row of that key may be below.
//!
//! The open transaction is in the memory of the shard's host until its
//! commit, beside what the shard holds.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use core::ops::Bound;

use crate::store::{MAX_VALUE_BYTES, Row, Store, StoreError, is_key, is_table};

/// What the open transaction did to one table.
#[derive(Debug, Default)]
struct Held {
    /// The rows it put, and with `None` those it deleted.
    rows: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    /// The ranges it deleted, each from its first key to before its
    /// last, or to the end of the table: in order, and no two of them
    /// meet. No row of the store below that is in one is there; a row
    /// that was put into one afterwards is in `rows`.
    cleared: Vec<(Vec<u8>, Option<Vec<u8>>)>,
}

/// Whether `key` is before the end of a range.
fn before(key: &[u8], end: Option<&[u8]>) -> bool {
    end.is_none_or(|end| key < end)
}

/// Whether a range with this end ends before `key`, and not at it.
fn ends_before(end: Option<&[u8]>, key: &[u8]) -> bool {
    end.is_some_and(|end| end < key)
}

impl Held {
    /// The range that was deleted and holds `key`.
    fn cleared(&self, key: &[u8]) -> Option<&(Vec<u8>, Option<Vec<u8>>)> {
        let after = self.cleared.partition_point(|(from, _)| from[..] <= *key);
        let range = self.cleared.get(after.checked_sub(1)?)?;
        before(key, range.1.as_deref()).then_some(range)
    }

    /// Deletes the range from `from` to before `to`, which is not empty.
    fn clear(&mut self, from: &[u8], to: Option<&[u8]>) {
        let upper = to.map_or(Bound::Unbounded, Bound::Excluded);
        let within: Vec<Vec<u8>> = self
            .rows
            .range::<[u8], _>((Bound::Included(from), upper))
            .map(|(key, _)| key.clone())
            .collect();
        for key in within {
            self.rows.remove(&key);
        }
        // The ranges that meet this one, or end where it begins, become
        // one with it.
        let (mut from, mut to) = (from.to_vec(), to.map(<[u8]>::to_vec));
        self.cleared.retain(|(first, end)| {
            let apart = ends_before(to.as_deref(), first) || ends_before(end.as_deref(), &from);
            if !apart {
                if *first < from {
                    from.clone_from(first);
                }
                if to.as_deref().is_some_and(|to| before(to, end.as_deref())) {
                    to.clone_from(end);
                }
            }
            apart
        });
        let at = self.cleared.partition_point(|(first, _)| *first < from);
        self.cleared.insert(at, (from, to));
    }

    /// Whether the open transaction says what is under `key`, whatever
    /// the store below holds there.
    fn decides(&self, key: &[u8]) -> bool {
        self.rows.contains_key(key)
    }
}

/// A store over `S` that keeps the open transaction in memory and gives
/// it to `S` at the commit.
///
/// Between two commits `S` is only read. During a commit it is written
/// to and committed without anything else being done: a host whose
/// engine commits by itself whenever it waits must not wait in between.
///
/// Once an operation of `S` has failed, this store does nothing more:
/// every later operation fails (contract 06 §9.1).
#[derive(Debug)]
pub struct Pending<S> {
    below: S,
    tables: BTreeMap<String, Held>,
    failed: Cell<bool>,
}

impl<S: Store> Pending<S> {
    /// A store over `below`, with no transaction open.
    pub fn new(below: S) -> Self {
        Self {
            below,
            tables: BTreeMap::new(),
            failed: Cell::new(false),
        }
    }

    /// The store below, which holds what was committed.
    pub fn below(&self) -> &S {
        &self.below
    }

    /// Whether a transaction is open: something was written since the
    /// last commit.
    pub fn is_open(&self) -> bool {
        !self.tables.is_empty()
    }

    /// Refuses what cannot be the name of a table, and everything once
    /// the store below has failed.
    fn takes(&self, table: &str) -> Result<(), StoreError> {
        if !is_table(table) {
            Err(StoreError::Refused)
        } else if self.failed.get() {
            Err(StoreError::Failed)
        } else {
            Ok(())
        }
    }

    /// What the store below answered. A failure of it is the last thing
    /// this store does.
    fn asked<T>(&self, answer: Result<T, StoreError>) -> Result<T, StoreError> {
        if matches!(answer, Err(StoreError::Failed)) {
            self.failed.set(true);
        }
        answer
    }

    fn held(&mut self, table: &str) -> &mut Held {
        self.tables.entry(String::from(table)).or_default()
    }

    /// The row of the store below with the least key that is `≥ from`
    /// and before `until`, of those the open transaction left as they
    /// are.
    fn next_below(
        &self,
        table: &str,
        held: Option<&Held>,
        from: &[u8],
        until: Option<&[u8]>,
    ) -> Result<Option<Row>, StoreError> {
        let mut from = from.to_vec();
        loop {
            let Some((key, value)) = self.asked(self.below.next(table, &from))? else {
                return Ok(None);
            };
            if !before(&key, until) {
                return Ok(None);
            }
            match held.and_then(|held| held.cleared(&key)) {
                Some((_, None)) => return Ok(None),
                Some((_, Some(end))) => from.clone_from(end),
                None if held.is_some_and(|held| held.decides(&key)) => {
                    // The least byte string after a key is the key and
                    // a zero.
                    from = key;
                    from.push(0);
                }
                None => return Ok(Some((key, value))),
            }
        }
    }

    /// The row of the store below with the greatest key that is
    /// `< bound` and after `after`, of those the open transaction left
    /// as they are.
    fn prev_below(
        &self,
        table: &str,
        held: Option<&Held>,
        bound: Option<&[u8]>,
        after: Option<&[u8]>,
    ) -> Result<Option<Row>, StoreError> {
        let mut bound = bound.map(<[u8]>::to_vec);
        loop {
            let Some((key, value)) = self.asked(self.below.prev(table, bound.as_deref()))? else {
                return Ok(None);
            };
            if after.is_some_and(|after| key[..] <= *after) {
                return Ok(None);
            }
            match held.and_then(|held| held.cleared(&key)) {
                Some((first, _)) => bound = Some(first.clone()),
                None if held.is_some_and(|held| held.decides(&key)) => bound = Some(key),
                None => return Ok(Some((key, value))),
            }
        }
    }

    /// Gives the open transaction to the store below and commits it:
    /// of each table the ranges that were deleted, and then its rows,
    /// which are what was written after them.
    fn give(&mut self) -> Result<(), StoreError> {
        for (table, held) in &self.tables {
            for (from, to) in &held.cleared {
                self.below.delete_range(table, from, to.as_deref())?;
            }
            for (key, row) in &held.rows {
                match row {
                    Some(value) => self.below.put(table, key, value)?,
                    None => self.below.delete(table, key)?,
                }
            }
        }
        self.below.commit()
    }
}

impl<S: Store> Store for Pending<S> {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.takes(table)?;
        if !is_key(key) {
            return Err(StoreError::Refused);
        }
        if let Some(held) = self.tables.get(table) {
            if let Some(row) = held.rows.get(key) {
                return Ok(row.clone());
            }
            if held.cleared(key).is_some() {
                return Ok(None);
            }
        }
        self.asked(self.below.get(table, key))
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.takes(table)?;
        if !is_key(key) || value.len() > MAX_VALUE_BYTES {
            return Err(StoreError::Refused);
        }
        self.held(table)
            .rows
            .insert(key.to_vec(), Some(value.to_vec()));
        Ok(())
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.takes(table)?;
        if !is_key(key) {
            return Err(StoreError::Refused);
        }
        let held = self.held(table);
        if held.cleared(key).is_some() {
            // The range it is in is deleted below already.
            held.rows.remove(key);
        } else {
            held.rows.insert(key.to_vec(), None);
        }
        Ok(())
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.takes(table)?;
        let held = self.held(table);
        if to.is_none_or(|to| from < to) {
            held.clear(from, to);
        }
        Ok(())
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.takes(table)?;
        let held = self.tables.get(table);
        let mine = held.and_then(|held| {
            held.rows
                .range::<[u8], _>((Bound::Included(from), Bound::Unbounded))
                .find_map(|(key, value)| Some((key, value.as_ref()?)))
        });
        let theirs = self.next_below(table, held, from, mine.map(|(key, _)| &key[..]))?;
        Ok(theirs.or_else(|| mine.map(|(key, value)| (key.clone(), value.clone()))))
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.takes(table)?;
        let held = self.tables.get(table);
        let upper = before.map_or(Bound::Unbounded, Bound::Excluded);
        let mine = held.and_then(|held| {
            held.rows
                .range::<[u8], _>((Bound::Unbounded, upper))
                .rev()
                .find_map(|(key, value)| Some((key, value.as_ref()?)))
        });
        let theirs = self.prev_below(table, held, before, mine.map(|(key, _)| &key[..]))?;
        Ok(theirs.or_else(|| mine.map(|(key, value)| (key.clone(), value.clone()))))
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        if self.failed.get() {
            return Err(StoreError::Failed);
        }
        let given = self.give();
        self.asked(given)?;
        self.tables.clear();
        Ok(())
    }
}
