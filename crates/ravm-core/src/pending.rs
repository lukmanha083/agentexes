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
//! A search does not pay again for rows that were deleted in front of
//! what it finds (§2.5): rows of the store below that it had to pass
//! because the transaction deleted them are remembered as one deleted
//! range, which the next search steps over at once.
//!
//! The open transaction is in the memory of the shard's host until its
//! commit, beside what the shard holds.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::ops::Bound;

use crate::store::{MAX_VALUE_BYTES, Row, Store, StoreError, is_key, is_table};

/// A range of keys: from its first key to before its last, or to the
/// end of the table.
type Range = (Vec<u8>, Option<Vec<u8>>);

/// What the open transaction did to one table.
#[derive(Debug, Default)]
struct Held {
    /// The rows it put.
    put: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The keys it deleted one by one, outside the ranges of `cleared`.
    gone: BTreeSet<Vec<u8>>,
    /// The ranges in which no row of the store below is there any more:
    /// in order, and no two of them meet. A row that was put into one
    /// afterwards is in `put`.
    cleared: Vec<Range>,
}

/// Whether `key` is before the end of a range.
fn before(key: &[u8], end: Option<&[u8]>) -> bool {
    end.is_none_or(|end| key < end)
}

/// Whether a range with this end ends before `key`, and not at it.
fn ends_before(end: Option<&[u8]>, key: &[u8]) -> bool {
    end.is_some_and(|end| end < key)
}

/// The least byte string after `key`: the key and a zero.
fn after(key: &[u8]) -> Vec<u8> {
    let mut next = key.to_vec();
    next.push(0);
    next
}

impl Held {
    /// The range that holds `key`, if no row of the store below is
    /// there any more.
    fn cleared(&self, key: &[u8]) -> Option<&Range> {
        let after = self.cleared.partition_point(|(from, _)| from[..] <= *key);
        let range = self.cleared.get(after.checked_sub(1)?)?;
        before(key, range.1.as_deref()).then_some(range)
    }

    /// The range that ends at `bound` or holds it and begins before it:
    /// the one in which the keys just before `bound` are. Without
    /// `bound`, the range that reaches the end of the table.
    fn cleared_before(&self, bound: Option<&[u8]>) -> Option<&Range> {
        let Some(bound) = bound else {
            return self.cleared.last().filter(|(_, end)| end.is_none());
        };
        let after = self.cleared.partition_point(|(from, _)| from[..] < *bound);
        let range = self.cleared.get(after.checked_sub(1)?)?;
        range
            .1
            .as_deref()
            .is_none_or(|end| bound <= end)
            .then_some(range)
    }

    /// Notes that no row of the store below from `from` to before `to`
    /// is there any more. The ranges that meet this one, or end where
    /// it begins, become one with it, and what was deleted in it by its
    /// key need not be remembered.
    fn clear(&mut self, from: &[u8], to: Option<&[u8]>) {
        let upper = to.map_or(Bound::Unbounded, Bound::Excluded);
        let gone: Vec<Vec<u8>> = self
            .gone
            .range::<[u8], _>((Bound::Included(from), upper))
            .cloned()
            .collect();
        for key in gone {
            self.gone.remove(&key);
        }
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

    /// Deletes the range from `from` to before `to`, which is not empty.
    fn delete_range(&mut self, from: &[u8], to: Option<&[u8]>) {
        let upper = to.map_or(Bound::Unbounded, Bound::Excluded);
        let put: Vec<Vec<u8>> = self
            .put
            .range::<[u8], _>((Bound::Included(from), upper))
            .map(|(key, _)| key.clone())
            .collect();
        for key in put {
            self.put.remove(&key);
        }
        self.clear(from, to);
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
    /// By table. A search writes here too: what it learns of the rows
    /// that were deleted in front of what it found.
    tables: RefCell<BTreeMap<String, Held>>,
    failed: Cell<bool>,
}

impl<S: Store> Pending<S> {
    /// A store over `below`, with no transaction open.
    pub fn new(below: S) -> Self {
        Self {
            below,
            tables: RefCell::default(),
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
        !self.tables.borrow().is_empty()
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

    /// Does `write` to what is held of `table`.
    fn held(&mut self, table: &str, write: impl FnOnce(&mut Held)) {
        write(
            self.tables
                .get_mut()
                .entry(String::from(table))
                .or_default(),
        );
    }

    /// Notes what a search learned of `table`: ranges in which every
    /// row of the store below was deleted by the open transaction.
    fn learn(&self, table: &str, learned: &[Range]) {
        if let Some(held) = self.tables.borrow_mut().get_mut(table) {
            for (from, to) in learned {
                held.clear(from, to.as_deref());
            }
        }
    }

    /// The row of the store below with the least key that is `≥ from`
    /// and before `until`, of those the open transaction left as they
    /// are; and the ranges it passed in which all were deleted.
    fn next_below(
        &self,
        table: &str,
        held: Option<&Held>,
        from: &[u8],
        until: Option<&[u8]>,
        learned: &mut Vec<Range>,
    ) -> Result<Option<Row>, StoreError> {
        let mut from = from.to_vec();
        // Where the rows that were passed because they were deleted
        // begin, if the last one passed was such a row.
        let mut passed: Option<Vec<u8>> = None;
        // A search that begins in a range that was deleted begins at
        // its end.
        match held.and_then(|held| held.cleared(&from)) {
            Some((_, None)) => return Ok(None),
            Some((_, Some(end))) => from.clone_from(end),
            None => {}
        }
        loop {
            let found = self.asked(self.below.next(table, &from))?;
            if let Some(first) = passed.take() {
                // Nothing is below between them and what was found.
                learned.push((first, found.as_ref().map(|(key, _)| key.clone())));
            }
            let Some((key, value)) = found.filter(|(key, _)| before(key, until)) else {
                return Ok(None);
            };
            match held.and_then(|held| held.cleared(&key)) {
                Some((_, None)) => return Ok(None),
                Some((_, Some(end))) => from.clone_from(end),
                None if held.is_some_and(|held| held.gone.contains(&key)) => {
                    // Nothing was below from where the search stood to
                    // this row either.
                    passed = Some(core::mem::replace(&mut from, after(&key)));
                }
                None => return Ok(Some((key, value))),
            }
        }
    }

    /// The row of the store below with the greatest key that is
    /// `< bound` and after `after_key`, of those the open transaction
    /// left as they are; and the ranges it passed in which all were
    /// deleted.
    fn prev_below(
        &self,
        table: &str,
        held: Option<&Held>,
        bound: Option<&[u8]>,
        after_key: Option<&[u8]>,
        learned: &mut Vec<Range>,
    ) -> Result<Option<Row>, StoreError> {
        let mut bound = bound.map(<[u8]>::to_vec);
        // Where the rows that were passed because they were deleted
        // end, if the last one passed was such a row: where the search
        // stood, which may be the end of the table.
        let mut passed: Option<Option<Vec<u8>>> = None;
        // A search that begins at the end of a range that was deleted,
        // or in it, begins where the range does.
        if let Some((first, _)) = held.and_then(|held| held.cleared_before(bound.as_deref())) {
            bound = Some(first.clone());
        }
        loop {
            let found = self.asked(self.below.prev(table, bound.as_deref()))?;
            if let Some(end) = passed.take() {
                let first = found.as_ref().map_or_else(Vec::new, |(key, _)| after(key));
                learned.push((first, end));
            }
            let Some((key, value)) =
                found.filter(|(key, _)| after_key.is_none_or(|after_key| key[..] > *after_key))
            else {
                return Ok(None);
            };
            match held.and_then(|held| held.cleared(&key)) {
                Some((first, _)) => bound = Some(first.clone()),
                None if held.is_some_and(|held| held.gone.contains(&key)) => {
                    passed = Some(bound.replace(key));
                }
                None => return Ok(Some((key, value))),
            }
        }
    }

    /// Gives the open transaction to the store below and commits it:
    /// of each table the ranges that were deleted, then the rows that
    /// were deleted, then those that were put, which are what was
    /// written after the ranges.
    fn give(&mut self) -> Result<(), StoreError> {
        for (table, held) in self.tables.get_mut().iter() {
            for (from, to) in &held.cleared {
                self.below.delete_range(table, from, to.as_deref())?;
            }
            for key in &held.gone {
                self.below.delete(table, key)?;
            }
            for (key, value) in &held.put {
                self.below.put(table, key, value)?;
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
        if let Some(held) = self.tables.borrow().get(table) {
            if let Some(value) = held.put.get(key) {
                return Ok(Some(value.clone()));
            }
            if held.gone.contains(key) || held.cleared(key).is_some() {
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
        self.held(table, |held| {
            held.gone.remove(key);
            held.put.insert(key.to_vec(), value.to_vec());
        });
        Ok(())
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.takes(table)?;
        if !is_key(key) {
            return Err(StoreError::Refused);
        }
        self.held(table, |held| {
            held.put.remove(key);
            // In a range that is deleted below already, there is nothing
            // more to delete.
            if held.cleared(key).is_none() {
                held.gone.insert(key.to_vec());
            }
        });
        Ok(())
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.takes(table)?;
        self.held(table, |held| {
            if to.is_none_or(|to| from < to) {
                held.delete_range(from, to);
            }
        });
        Ok(())
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.takes(table)?;
        let mut learned = Vec::new();
        let found = {
            let tables = self.tables.borrow();
            let held = tables.get(table);
            let mine = held.and_then(|held| {
                held.put
                    .range::<[u8], _>((Bound::Included(from), Bound::Unbounded))
                    .next()
            });
            let until = mine.map(|(key, _)| &key[..]);
            self.next_below(table, held, from, until, &mut learned)
                .map(|theirs| {
                    theirs.or_else(|| mine.map(|(key, value)| (key.clone(), value.clone())))
                })
        };
        self.learn(table, &learned);
        found
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.takes(table)?;
        let mut learned = Vec::new();
        let found = {
            let tables = self.tables.borrow();
            let held = tables.get(table);
            let upper = before.map_or(Bound::Unbounded, Bound::Excluded);
            let mine = held.and_then(|held| {
                held.put
                    .range::<[u8], _>((Bound::Unbounded, upper))
                    .next_back()
            });
            let after_key = mine.map(|(key, _)| &key[..]);
            self.prev_below(table, held, before, after_key, &mut learned)
                .map(|theirs| {
                    theirs.or_else(|| mine.map(|(key, value)| (key.clone(), value.clone())))
                })
        };
        self.learn(table, &learned);
        found
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        if self.failed.get() {
            return Err(StoreError::Failed);
        }
        let given = self.give();
        self.asked(given)?;
        self.tables.get_mut().clear();
        Ok(())
    }
}
