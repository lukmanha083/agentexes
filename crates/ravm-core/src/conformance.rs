//! What every store must do (contract 06 §2.1, §2.2): checks that are
//! written once and run against each adapter (§2.4).
//!
//! They are here, and not among the tests of one crate, so that every
//! adapter can run them where it runs: the store in memory and the
//! SQLite file natively, a Durable Object's store in Wasm.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::store::{MAX_KEY_BYTES, MAX_VALUE_BYTES, Row, Store, StoreError};

/// Gives the store, as it is when the memory of whoever used it is lost:
/// what was committed is there, and nothing of an open transaction.
pub type Open<'a> = &'a mut dyn FnMut() -> Result<Box<dyn Store>, StoreError>;

/// A store with the name of what is being done to it, for the message.
struct Checked(Box<dyn Store>);

impl Checked {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, String> {
        self.0
            .get(table, key)
            .map_err(|error| format!("get({table}): {error}"))
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), String> {
        self.0
            .put(table, key, value)
            .map_err(|error| format!("put({table}): {error}"))
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), String> {
        self.0
            .delete(table, key)
            .map_err(|error| format!("delete({table}): {error}"))
    }

    fn delete_range(&mut self, table: &str, from: &[u8], to: Option<&[u8]>) -> Result<(), String> {
        self.0
            .delete_range(table, from, to)
            .map_err(|error| format!("delete_range({table}): {error}"))
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, String> {
        self.0
            .next(table, from)
            .map_err(|error| format!("next({table}): {error}"))
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, String> {
        self.0
            .prev(table, before)
            .map_err(|error| format!("prev({table}): {error}"))
    }

    fn commit(&mut self) -> Result<(), String> {
        self.0.commit().map_err(|error| format!("commit: {error}"))
    }

    /// The rows of `table` in order, found by `next`.
    fn forward(&self, table: &str) -> Result<Vec<Row>, String> {
        let mut rows = Vec::new();
        let mut from = Vec::new();
        while let Some((key, value)) = self.next(table, &from)? {
            // The least byte string after a key is the key and a zero.
            from.clone_from(&key);
            from.push(0);
            rows.push((key, value));
        }
        Ok(rows)
    }

    /// The rows of `table` from the last to the first, found by `prev`.
    fn backward(&self, table: &str) -> Result<Vec<Row>, String> {
        let mut rows = Vec::new();
        let mut before = None;
        while let Some((key, value)) = self.prev(table, before.as_deref())? {
            before = Some(key.clone());
            rows.push((key, value));
        }
        Ok(rows)
    }
}

fn holds(holds: bool, what: &str) -> Result<(), String> {
    if holds {
        Ok(())
    } else {
        Err(String::from(what))
    }
}

fn opened(open: Open<'_>) -> Result<Checked, String> {
    open()
        .map(Checked)
        .map_err(|error| format!("the store does not open: {error}"))
}

/// Keys that say what the order of keys is: byte by byte, a proper
/// prefix before what it is a prefix of. In that order.
const ORDERED: [&[u8]; 11] = [
    &[0x00],
    &[0x00, 0x00],
    &[0x00, 0x01],
    &[0x01],
    &[0x61],
    &[0x61, 0x00],
    &[0x61, 0x62],
    &[0x7f],
    &[0x80],
    &[0xff],
    &[0xff, 0xff],
];

/// Runs the checks against the store that `open` gives, which must be
/// empty at the first call. Whoever is given a store by `open` has
/// dropped it before `open` is called again. `Err` says what does not
/// hold.
///
/// The store is left with rows in tables whose names begin with `c_`.
///
/// # Errors
///
/// The first thing the store does that the contract does not allow.
pub fn store(open: Open<'_>) -> Result<(), String> {
    let mut store = opened(open)?;
    empty(&store)?;
    rows(&mut store)?;
    limits(&mut store)?;
    names(&mut store)?;
    order(&mut store)?;
    ranges(&mut store)?;
    transactions(store, open)
}

/// A table that never had a row is an empty table.
fn empty(store: &Checked) -> Result<(), String> {
    holds(
        store.get("c_none", b"k")?.is_none()
            && store.next("c_none", b"")?.is_none()
            && store.prev("c_none", None)?.is_none()
            && store.prev("c_none", Some(b"k"))?.is_none(),
        "a table without rows has a row",
    )
}

/// A row is what was last put under its key, in its table.
fn rows(store: &mut Checked) -> Result<(), String> {
    // Deleting what is not there is no error.
    store.delete("c_rows", b"k")?;
    store.delete_range("c_rows", b"", None)?;
    store.put("c_rows", b"k", b"first")?;
    holds(
        store.get("c_rows", b"k")?.as_deref() == Some(b"first"),
        "a row that was put is not read",
    )?;
    store.put("c_rows", b"k", b"second")?;
    holds(
        store.get("c_rows", b"k")?.as_deref() == Some(b"second"),
        "a row that was put again has not its new value",
    )?;
    // An empty value is a value.
    store.put("c_rows", b"empty", b"")?;
    holds(
        store.get("c_rows", b"empty")? == Some(Vec::new()),
        "an empty value is not a value",
    )?;
    // Every byte may be in a key and in a value.
    let bytes: Vec<u8> = (0..=u8::MAX).collect();
    store.put("c_rows", &bytes, &bytes)?;
    holds(
        store.get("c_rows", &bytes)?.as_deref() == Some(&bytes[..]),
        "a value is not the bytes that were put",
    )?;
    // The same key in another table is another row.
    store.put("c_other", b"k", b"other")?;
    holds(
        store.get("c_rows", b"k")?.as_deref() == Some(b"second")
            && store.get("c_other", b"k")?.as_deref() == Some(b"other"),
        "two tables share a row",
    )?;
    store.delete("c_rows", b"k")?;
    holds(
        store.get("c_rows", b"k")?.is_none() && store.get("c_other", b"k")?.is_some(),
        "a row that was deleted is there, or one of another table is not",
    )
}

/// Keys of 1 to 512 bytes and values of at most 1 MiB and 1,024 bytes
/// are taken, and nothing else.
fn limits(store: &mut Checked) -> Result<(), String> {
    let longest = vec![0x6b; MAX_KEY_BYTES];
    let largest = vec![0xa5; MAX_VALUE_BYTES];
    store.put("c_limits", &longest, &largest)?;
    store.put("c_limits", b"k", b"v")?;
    holds(
        store.get("c_limits", &longest)?.as_ref() == Some(&largest),
        "the largest row is not read as it was put",
    )?;
    let refused = |result: Result<(), StoreError>| result == Err(StoreError::Refused);
    let mut longer = longest.clone();
    longer.push(0x6b);
    let mut larger = largest;
    larger.push(0xa5);
    for key in [&[][..], &longer] {
        holds(
            store.0.get("c_limits", key) == Err(StoreError::Refused)
                && refused(store.0.put("c_limits", key, b"v"))
                && refused(store.0.delete("c_limits", key)),
            "a key of no byte or of more than 512 is not refused",
        )?;
    }
    holds(
        refused(store.0.put("c_limits", b"k", &larger)),
        "a value over the limit is not refused",
    )?;
    holds(
        store.get("c_limits", b"k")?.as_deref() == Some(b"v"),
        "a write that was refused changed a row",
    )?;
    // What bounds a search or a range is not a key: any bytes will do.
    holds(
        store.next("c_limits", &longer)?.is_none()
            && store.prev("c_limits", Some(&longer))?.map(|(key, _)| key) == Some(longest),
        "a bound that is longer than a key is not taken",
    )?;
    store.delete_range("c_limits", &longer, None)
}

/// A table's name is 1 to 32 bytes of `a`–`z`, `0`–`9` and `_`, and any
/// such name is one: also what the engine under the store keeps for
/// itself.
fn names(store: &mut Checked) -> Result<(), String> {
    let long = "n".repeat(32);
    let taken = [
        "0",
        "_",
        &long,
        "c_names",
        "t_c_names",
        "select",
        "table",
        "index",
        "sqlite_master",
        "sqlite_sequence",
        "_cf_kv",
    ];
    for (name, value) in taken.iter().zip(0u8..) {
        store.put(name, b"k", &[value])?;
    }
    for (name, value) in taken.iter().zip(0u8..) {
        holds(
            store.get(name, b"k")? == Some(vec![value])
                && store.next(name, b"")?.is_some()
                && store.prev(name, None)?.is_some(),
            "a table is not there under its name",
        )?;
        store.delete_range(name, b"", None)?;
        holds(
            store.next(name, b"")?.is_none(),
            "a table that was emptied has a row",
        )?;
    }
    let longer = "n".repeat(33);
    for name in ["", &longer, "A", "a-b", "a b", "a.b", "é", "a\"b", "a\0"] {
        let refused = store.0.get(name, b"k") == Err(StoreError::Refused)
            && store.0.put(name, b"k", b"v") == Err(StoreError::Refused)
            && store.0.delete(name, b"k") == Err(StoreError::Refused)
            && store.0.delete_range(name, b"", None) == Err(StoreError::Refused)
            && store.0.next(name, b"") == Err(StoreError::Refused)
            && store.0.prev(name, None) == Err(StoreError::Refused);
        holds(refused, "what cannot name a table is not refused")?;
    }
    Ok(())
}

/// Keys are ordered as byte strings, and `next` and `prev` find the
/// nearest row on their side.
fn order(store: &mut Checked) -> Result<(), String> {
    // Not in their order, so that the order is not that of the writes.
    for index in [5, 0, 10, 3, 8, 1, 6, 9, 2, 7, 4] {
        store.put("c_order", ORDERED[index], &[index as u8])?;
    }
    let expected: Vec<Row> = ORDERED
        .iter()
        .zip(0u8..)
        .map(|(key, index)| (key.to_vec(), vec![index]))
        .collect();
    holds(
        store.forward("c_order")? == expected,
        "`next` does not give the rows in the order of their keys",
    )?;
    holds(
        store.backward("c_order")?.iter().rev().eq(&expected),
        "`prev` does not give the rows in the reverse order of their keys",
    )?;
    for (index, (key, _)) in expected.iter().enumerate() {
        // `next` from a key gives its row; `prev` gives the one before.
        holds(
            store.next("c_order", key)?.as_ref() == Some(&expected[index]),
            "`next` from a key does not give its row",
        )?;
        holds(
            store.prev("c_order", Some(key))?
                == index.checked_sub(1).map(|at| expected[at].clone()),
            "`prev` before a key does not give the row before it",
        )?;
    }
    // Between two keys, and past the ends.
    holds(
        store.next("c_order", &[0x61, 0x01])?.as_ref() == Some(&expected[6])
            && store.prev("c_order", Some(&[0x61, 0x01]))?.as_ref() == Some(&expected[5])
            && store.next("c_order", &[0xff, 0xff, 0x00])?.is_none()
            && store.prev("c_order", Some(&[]))?.is_none()
            && store.prev("c_order", Some(&[0x00]))?.is_none()
            && store.prev("c_order", None)?.as_ref() == Some(&expected[10]),
        "`next` or `prev` does not find the nearest row",
    )
}

/// `delete_range` removes the rows with `from ≤ key < to`, and no other.
fn ranges(store: &mut Checked) -> Result<(), String> {
    let fill = |store: &mut Checked| -> Result<(), String> {
        store.delete_range("c_range", b"", None)?;
        ORDERED
            .iter()
            .try_for_each(|key| store.put("c_range", key, b""))
    };
    let left = |store: &Checked| -> Result<Vec<Vec<u8>>, String> {
        Ok(store
            .forward("c_range")?
            .into_iter()
            .map(|(key, _)| key)
            .collect())
    };
    let keys = |indices: &[usize]| -> Vec<Vec<u8>> {
        indices.iter().map(|at| ORDERED[*at].to_vec()).collect()
    };
    fill(store)?;
    // `from` is in, `to` is out.
    store.delete_range("c_range", ORDERED[2], Some(ORDERED[6]))?;
    holds(
        left(store)? == keys(&[0, 1, 6, 7, 8, 9, 10]),
        "a range is not from its first key to before its last",
    )?;
    // Bounds that are no keys of the table.
    fill(store)?;
    store.delete_range("c_range", &[0x61, 0x01], Some(&[0x80, 0x00]))?;
    holds(
        left(store)? == keys(&[0, 1, 2, 3, 4, 5, 9, 10]),
        "a range between keys is not the rows between them",
    )?;
    // Without an end, to the end of the table.
    fill(store)?;
    store.delete_range("c_range", ORDERED[7], None)?;
    holds(
        left(store)? == keys(&[0, 1, 2, 3, 4, 5, 6]),
        "a range without an end does not reach the end",
    )?;
    // An end that is not after the beginning: no row.
    fill(store)?;
    store.delete_range("c_range", ORDERED[4], Some(ORDERED[4]))?;
    store.delete_range("c_range", ORDERED[6], Some(ORDERED[2]))?;
    // Nor is an end of no bytes the lack of an end.
    store.delete_range("c_range", b"", Some(b""))?;
    store.delete_range("c_range", ORDERED[10], Some(b""))?;
    holds(
        left(store)?.len() == ORDERED.len(),
        "an empty range removed a row",
    )?;
    // An end that is longer than a key is an end like another.
    store.delete_range("c_range", ORDERED[9], Some(&[0xff; MAX_KEY_BYTES + 1]))?;
    holds(
        left(store)? == keys(&[0, 1, 2, 3, 4, 5, 6, 7, 8]),
        "a range to an end that is longer than a key is not taken",
    )?;
    // Another table is not touched.
    store.put("c_range2", ORDERED[4], b"")?;
    store.delete_range("c_range", b"", None)?;
    holds(
        left(store)?.is_empty() && store.get("c_range2", ORDERED[4])?.is_some(),
        "a range of one table removed a row of another, or left one of its own",
    )
}

/// A read sees the open transaction; a commit keeps all of it; what was
/// not committed is gone with the memory of whoever wrote it.
fn transactions(mut store: Checked, open: Open<'_>) -> Result<(), String> {
    let large = vec![0x5a; MAX_VALUE_BYTES];
    store.put("c_kept", b"a", b"1")?;
    store.put("c_kept", b"b", b"2")?;
    store.put("c_kept", b"c", b"3")?;
    store.put("c_kept", b"large", &large)?;
    store.put("c_emptied", b"k", b"v")?;
    store.commit()?;
    // A commit of nothing is a commit.
    store.commit()?;
    // An open transaction that changes what was committed in every way.
    store.put("c_kept", b"a", b"changed")?;
    store.delete("c_kept", b"b")?;
    store.put("c_kept", b"d", b"4")?;
    store.delete_range("c_kept", b"l", None)?;
    store.put("c_lost", b"k", b"v")?;
    store.delete_range("c_emptied", b"", None)?;
    holds(
        store.get("c_kept", b"a")?.as_deref() == Some(b"changed")
            && store.get("c_kept", b"b")?.is_none()
            && store.get("c_kept", b"d")?.is_some()
            && store.get("c_kept", b"large")?.is_none()
            && store.get("c_lost", b"k")?.is_some()
            && store.next("c_emptied", b"")?.is_none(),
        "a read does not see the open transaction",
    )?;
    drop(store);
    let mut store = opened(open)?;
    let kept = [
        (b"a".to_vec(), b"1".to_vec()),
        (b"b".to_vec(), b"2".to_vec()),
        (b"c".to_vec(), b"3".to_vec()),
        (b"large".to_vec(), large),
    ];
    holds(
        store.forward("c_kept")? == kept,
        "what was committed is not what the store holds when it is opened again",
    )?;
    holds(
        store.get("c_lost", b"k")?.is_none() && store.get("c_emptied", b"k")?.is_some(),
        "something of a transaction that was not committed is there",
    )?;
    // The rows of the checks before are there as well.
    holds(
        store.get("c_other", b"k")?.as_deref() == Some(b"other")
            && store.forward("c_order")?.len() == ORDERED.len(),
        "a row that was committed is gone",
    )?;
    // And the next transaction is kept like the first.
    store.delete("c_kept", b"b")?;
    store.put("c_lost", b"k", b"found")?;
    store.commit()?;
    drop(store);
    let store = opened(open)?;
    holds(
        store.get("c_kept", b"b")?.is_none()
            && store.get("c_lost", b"k")?.as_deref() == Some(b"found")
            && store.forward("c_kept")?.len() == 3,
        "a transaction after the store was opened again is not kept",
    )
}
