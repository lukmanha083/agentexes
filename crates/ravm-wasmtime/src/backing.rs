//! What the module imports (contract 07 §4), over any store, with
//! random bytes that follow from a seed.

use std::cell::RefCell;
use std::rc::Rc;

use ravm_cf::host::{DELETE, DELETE_FROM, DELETE_RANGE, FAILED, Host, NONE, PUT};
use ravm_core::host::{Host as _, Level, Lines, Seeded};
use ravm_core::store::{Row, Store, StoreError};
use ravm_format::wire::Reader;

/// What the imports were asked for: enough to tell two runs apart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Asked {
    /// How many reads were made.
    pub reads: u64,
    /// How many transactions were committed.
    pub commits: u64,
    /// A digest of every transaction that was given, committed or not,
    /// in order (FNV-1a, 64 bits, over the length and the bytes of
    /// each).
    pub given: u64,
    /// Whether an operation of the store has failed.
    pub failed: bool,
    /// How many random bytes were asked for (contract 09 §9.2).
    pub drawn: u64,
    /// How many lines of the log were given.
    pub logged: u64,
}

/// One write of a transaction (contract 07 §4.3).
enum Write<'a> {
    Put(&'a str, &'a [u8], &'a [u8]),
    Delete(&'a str, &'a [u8]),
    Range(&'a str, &'a [u8], Option<&'a [u8]>),
}

/// `bytes` of a layout: a length and that many bytes.
fn part<'a>(input: &mut Reader<'a>) -> Option<&'a [u8]> {
    let length = usize::try_from(input.uleb64().ok()?).ok()?;
    input.bytes(length).ok()
}

/// The transaction `writes`, if it is the layout of contract 07 §4.3.
fn decode(writes: &[u8]) -> Option<Vec<Write<'_>>> {
    let mut input = Reader::new(writes);
    let mut decoded = Vec::new();
    while input.remaining() > 0 {
        let tag = input.u8().ok()?;
        let table = core::str::from_utf8(part(&mut input)?).ok()?;
        let first = part(&mut input)?;
        decoded.push(match tag {
            PUT => Write::Put(table, first, part(&mut input)?),
            DELETE => Write::Delete(table, first),
            DELETE_RANGE => Write::Range(table, first, Some(part(&mut input)?)),
            DELETE_FROM => Write::Range(table, first, None),
            _ => return None,
        });
    }
    Some(decoded)
}

/// The imports of one instance, over its store.
///
/// A read that finds a row keeps it until [`Backing::take`]. Once an
/// operation of the store has failed, every import fails: the instance
/// is to be dropped, and the store with it, so that what a transaction
/// had written before it failed is gone (contract 07 §4.3, §6.4).
#[derive(Debug)]
pub struct Backing {
    store: Box<dyn Store>,
    found: Option<Vec<u8>>,
    asked: Asked,
    /// The random bytes: the same for every instance, so that two sides
    /// of the boundary are given the same.
    calls: Seeded,
    lines: Lines,
}

impl Backing {
    /// The imports over `store`, which has no transaction open.
    #[must_use]
    pub fn new(store: Box<dyn Store>) -> Self {
        let (calls, lines) = Seeded::new(0);
        Self {
            store,
            calls,
            lines,
            found: None,
            asked: Asked {
                given: 0xCBF2_9CE4_8422_2325,
                ..Asked::default()
            },
        }
    }

    /// What was asked so far.
    #[must_use]
    pub fn asked(&self) -> Asked {
        self.asked
    }

    /// The store.
    #[must_use]
    pub fn store(&self) -> &dyn Store {
        &*self.store
    }

    /// The lines of the log so far.
    #[must_use]
    pub fn lines(&self) -> Lines {
        Lines::clone(&self.lines)
    }

    /// `random`: fills `into`.
    pub fn random(&mut self, into: &mut [u8]) {
        self.asked.drawn += into.len() as u64;
        self.calls.random(into);
    }

    /// `log`: takes a line. One of a level that is none, or that is not
    /// UTF-8, is a defect of the module, and is kept as what it is.
    pub fn log(&mut self, level: i32, line: &[u8]) {
        self.asked.logged += 1;
        let level = match level {
            0 => Level::Debug,
            1 => Level::Info,
            2 => Level::Warn,
            _ => Level::Error,
        };
        self.calls.log(level, &String::from_utf8_lossy(line));
    }

    /// What a read came to, as the module is told it.
    fn read(&mut self, found: Result<Option<Row>, StoreError>, with_key: bool) -> i64 {
        self.asked.reads += 1;
        match found {
            Ok(Some((key, value))) => {
                let (lengths, found) = if with_key {
                    (
                        (key.len() as i64) << 32 | value.len() as i64,
                        [key, value].concat(),
                    )
                } else {
                    (value.len() as i64, value)
                };
                self.found = Some(found);
                lengths
            }
            Ok(None) => NONE,
            Err(_) => {
                self.asked.failed = true;
                FAILED
            }
        }
    }

    /// The table that `name` is, unless the imports have failed.
    fn table<'a>(&self, name: &'a [u8]) -> Option<&'a str> {
        if self.asked.failed {
            return None;
        }
        core::str::from_utf8(name).ok()
    }

    /// The import `get`.
    pub fn get(&mut self, table: &[u8], key: &[u8]) -> i64 {
        let Some(table) = self.table(table) else {
            return FAILED;
        };
        let found = self.store.get(table, key);
        self.read(
            found.map(|value| value.map(|value| (Vec::new(), value))),
            false,
        )
    }

    /// The import `next`.
    pub fn next(&mut self, table: &[u8], from: &[u8]) -> i64 {
        let Some(table) = self.table(table) else {
            return FAILED;
        };
        let found = self.store.next(table, from);
        self.read(found, true)
    }

    /// The import `prev`, bounded by `before` if there is one.
    pub fn prev(&mut self, table: &[u8], before: Option<&[u8]>) -> i64 {
        let Some(table) = self.table(table) else {
            return FAILED;
        };
        let found = self.store.prev(table, before);
        self.read(found, true)
    }

    /// The import `take`: 0 if `into` is as long as what the last read
    /// found, and has it now.
    pub fn take(&mut self, into: &mut [u8]) -> i32 {
        match self.found.take() {
            Some(found) if found.len() == into.len() => {
                into.copy_from_slice(&found);
                0
            }
            _ => -1,
        }
    }

    /// The import `commit`: 0 if every write of `writes` is in the store
    /// and committed.
    pub fn commit(&mut self, writes: &[u8]) -> i32 {
        if self.asked.failed {
            return -2;
        }
        let length = (writes.len() as u64).to_le_bytes();
        self.asked.given = length
            .iter()
            .chain(writes)
            .fold(self.asked.given, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01B3)
            });
        if self.write(writes).is_some() {
            self.asked.commits += 1;
            0
        } else {
            self.asked.failed = true;
            -2
        }
    }

    /// Does the writes of a transaction, in their order, and commits it.
    fn write(&mut self, writes: &[u8]) -> Option<()> {
        for write in decode(writes)? {
            match write {
                Write::Put(table, key, value) => self.store.put(table, key, value),
                Write::Delete(table, key) => self.store.delete(table, key),
                Write::Range(table, from, to) => self.store.delete_range(table, from, to),
            }
            .ok()?;
        }
        self.store.commit().ok()
    }
}

/// The imports as the runtime takes them without Wasm
/// (`ravm_cf::runtime::Runtime`).
#[derive(Debug, Clone)]
pub struct Shared(Rc<RefCell<Backing>>);

impl Shared {
    /// The imports over `store`.
    #[must_use]
    pub fn new(store: Box<dyn Store>) -> Self {
        Self(Rc::new(RefCell::new(Backing::new(store))))
    }

    /// What was asked so far.
    #[must_use]
    pub fn asked(&self) -> Asked {
        self.0.borrow().asked()
    }

    /// The lines of the log so far.
    #[must_use]
    pub fn lines(&self) -> Lines {
        self.0.borrow().lines()
    }
}

impl Host for Shared {
    fn get(&self, table: &str, key: &[u8]) -> i64 {
        self.0.borrow_mut().get(table.as_bytes(), key)
    }

    fn next(&self, table: &str, from: &[u8]) -> i64 {
        self.0.borrow_mut().next(table.as_bytes(), from)
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> i64 {
        self.0.borrow_mut().prev(table.as_bytes(), before)
    }

    fn take(&self, into: &mut [u8]) -> i32 {
        self.0.borrow_mut().take(into)
    }

    fn commit(&self, writes: &[u8]) -> i32 {
        self.0.borrow_mut().commit(writes)
    }

    fn random(&self, into: &mut [u8]) {
        self.0.borrow_mut().random(into);
    }

    fn log(&self, level: u8, line: &[u8]) {
        self.0.borrow_mut().log(i32::from(level), line);
    }
}
