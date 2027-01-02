//! The store a shard keeps its durable state in (contract 06 §2), and one
//! that holds everything in memory.
//!
//! A store is an ordered key-value store with named tables and one open
//! transaction. The core asks little of it, so that any ordered engine
//! fits under the trait (contract 06 §2.5): writes that give nothing
//! back, reads of one key, seeks, and one `commit`.
//!
//! What the shard writes, and when, is in [`crate::shard`]; the layouts of
//! its rows (contract 06 §5) are in [`rows`].

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ops::Bound;

/// The most bytes a key has (contract 06 §2.1). It has at least one.
pub const MAX_KEY_BYTES: usize = 512;
/// The most bytes a value has: 1 MiB and 1,024 bytes.
pub const MAX_VALUE_BYTES: usize = (1 << 20) + 1024;
/// The most bytes a table's name has. It has at least one.
pub const MAX_TABLE_BYTES: usize = 32;

/// Why an operation of a store did not happen. After either, the shard
/// stops (contract 06 §9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// The operation is not one the contract allows: the table's name, or
    /// the size of the key or of the value.
    #[error("the store was asked for what it does not hold")]
    Refused,
    /// The engine failed.
    #[error("the store failed")]
    Failed,
}

/// A row: its key and its value.
pub type Row = (Vec<u8>, Vec<u8>);

/// The store of one shard (contract 06 §2.1). Nothing but that shard
/// writes to it.
///
/// It need not be `Send`: a shard with a store stays on the thread that
/// made it, as a shard does in every host there is.
///
/// The writes since the last [`Store::commit`] are the open transaction; a
/// read sees them. There is no way to undo them but to drop the store's
/// memory and open it again (§2.2).
///
/// A table is there when it has a row. Its name is 1 to 32 bytes of
/// `a`–`z`, `0`–`9` and `_` ([`is_table`]); keys are ordered as byte
/// strings.
pub trait Store: core::fmt::Debug {
    /// The value under `key`.
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError>;
    /// The row is there afterwards, with this value.
    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError>;
    /// The row is not there afterwards. Deleting what is not there is no
    /// error.
    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError>;
    /// No row with `from ≤ key < to` is there afterwards; without `to`, no
    /// row with `from ≤ key`.
    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError>;
    /// The row with the least key that is `≥ from`.
    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError>;
    /// The row with the greatest key that is `< before`; without `before`,
    /// the last row of the table.
    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError>;
    /// Ends the open transaction: it is durable as a whole (§2.2, §2.3).
    fn commit(&mut self) -> Result<(), StoreError>;
}

/// A store in a box is that store: so a store of any kind can be put
/// under another ([`crate::pending::Pending`]).
impl<S: Store + ?Sized> Store for alloc::boxed::Box<S> {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        (**self).get(table, key)
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        (**self).put(table, key, value)
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        (**self).delete(table, key)
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        (**self).delete_range(table, from, to)
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        (**self).next(table, from)
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        (**self).prev(table, before)
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        (**self).commit()
    }
}

/// Whether `name` can be the name of a table.
#[must_use]
pub fn is_table(name: &str) -> bool {
    (1..=MAX_TABLE_BYTES).contains(&name.len())
        && name
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

/// Whether `key` can be a key.
#[must_use]
pub fn is_key(key: &[u8]) -> bool {
    (1..=MAX_KEY_BYTES).contains(&key.len())
}

type Table = BTreeMap<Vec<u8>, Vec<u8>>;

#[derive(Debug, Default)]
struct Memory {
    tables: BTreeMap<String, Table>,
    /// What the open transaction replaced or removed, oldest first: the
    /// table, the key, and the value that was there.
    undo: Vec<(String, Vec<u8>, Option<Vec<u8>>)>,
    /// How many transactions have been committed.
    commits: u64,
    /// Whether something was written since the last commit, also what
    /// changed nothing.
    open: bool,
    /// The tables as the last commit left them, if they are kept.
    kept: Option<BTreeMap<String, Table>>,
    /// How many writes and commits have succeeded.
    writes: u64,
    /// How many writes and commits still succeed, if that is bounded.
    fuse: Option<u64>,
}

impl Memory {
    /// Begins a write or a commit: it fails if the fuse has burnt down.
    fn burn(&mut self) -> Result<(), StoreError> {
        match &mut self.fuse {
            Some(0) => return Err(StoreError::Failed),
            Some(left) => *left -= 1,
            None => {}
        }
        self.writes += 1;
        Ok(())
    }

    /// Begins a write to `table`.
    fn write(&mut self, table: &str) -> Result<(), StoreError> {
        named(table)?;
        self.burn()?;
        self.open = true;
        Ok(())
    }

    /// Sets the row, or removes it, and notes what was there.
    fn set(&mut self, table: &str, key: &[u8], value: Option<&[u8]>) {
        let was = match value {
            Some(value) => self
                .tables
                .entry(String::from(table))
                .or_default()
                .insert(key.to_vec(), value.to_vec()),
            None => self.tables.get_mut(table).and_then(|rows| rows.remove(key)),
        };
        if was.is_some() || value.is_some() {
            self.undo.push((String::from(table), key.to_vec(), was));
        }
        if self.tables.get(table).is_some_and(Table::is_empty) {
            self.tables.remove(table);
        }
    }
}

/// A store that holds everything in memory (contract 06 §2.4): for tests,
/// the simulation and Wasm.
///
/// A clone is the same store: so one handle goes to the shard and another
/// stays with whoever looks at what the shard wrote, or builds the shard
/// again from it. [`MemoryStore::lose`] is what losing the shard's memory
/// does to a store.
#[derive(Debug, Clone, Default)]
pub struct MemoryStore(Rc<RefCell<Memory>>);

impl MemoryStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Another store that holds what this one holds now, the open
    /// transaction included as if it were committed: a copy, which
    /// shares nothing with this one. It counts and keeps nothing yet.
    #[must_use]
    pub fn copy(&self) -> Self {
        let tables = self.0.borrow().tables.clone();
        Self(Rc::new(RefCell::new(Memory {
            tables,
            ..Memory::default()
        })))
    }

    /// Drops the open transaction, as the loss of the shard's memory does
    /// (contract 06 §2.2), and lets operations succeed again.
    pub fn lose(&self) {
        let mut memory = self.0.borrow_mut();
        memory.fuse = None;
        memory.open = false;
        while let Some((table, key, was)) = memory.undo.pop() {
            match was {
                Some(value) => {
                    memory.tables.entry(table).or_default().insert(key, value);
                }
                None => {
                    if let Some(rows) = memory.tables.get_mut(&table) {
                        rows.remove(&key);
                        if rows.is_empty() {
                            memory.tables.remove(&table);
                        }
                    }
                }
            }
        }
    }

    /// Lets `writes` more writes and commits succeed. Every one after
    /// them fails, until [`MemoryStore::lose`]. Reads go on.
    pub fn fail_after(&self, writes: u64) {
        self.0.borrow_mut().fuse = Some(writes);
    }

    /// How many writes and commits have succeeded.
    #[must_use]
    pub fn writes(&self) -> u64 {
        self.0.borrow().writes
    }

    /// Whether a transaction is open: something was written since the
    /// last commit.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.0.borrow().open
    }

    /// How many transactions have been committed.
    #[must_use]
    pub fn commits(&self) -> u64 {
        self.0.borrow().commits
    }

    /// The tables that have a row, in order.
    #[must_use]
    pub fn tables(&self) -> Vec<String> {
        self.0.borrow().tables.keys().cloned().collect()
    }

    /// Every row the store holds, the open transaction included: by table
    /// and key, in order.
    #[must_use]
    pub fn rows(&self) -> Vec<TableRow> {
        flat(&self.0.borrow().tables)
    }

    /// From now on a copy of the store is kept at every commit, for
    /// [`MemoryStore::committed`]. It costs a copy of everything each
    /// time: for tests. To be called while no transaction is open.
    pub fn keep_committed(&self) {
        let mut memory = self.0.borrow_mut();
        memory.kept = Some(memory.tables.clone());
    }

    /// The rows as the last commit left them, from the copy made then:
    /// what must be there after the open transaction is lost. `None` if
    /// no copies are kept.
    #[must_use]
    pub fn committed(&self) -> Option<Vec<TableRow>> {
        self.0.borrow().kept.as_ref().map(flat)
    }
}

/// A row with its table: the table, the key and the value.
pub type TableRow = (String, Vec<u8>, Vec<u8>);

/// The rows of `tables`, by table and key.
fn flat(tables: &BTreeMap<String, Table>) -> Vec<TableRow> {
    tables
        .iter()
        .flat_map(|(table, rows)| {
            rows.iter()
                .map(move |(key, value)| (table.clone(), key.clone(), value.clone()))
        })
        .collect()
}

/// Refuses what cannot be the name of a table.
fn named(table: &str) -> Result<(), StoreError> {
    if is_table(table) {
        Ok(())
    } else {
        Err(StoreError::Refused)
    }
}

impl Store for MemoryStore {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        named(table)?;
        if !is_key(key) {
            return Err(StoreError::Refused);
        }
        let memory = self.0.borrow();
        Ok(memory
            .tables
            .get(table)
            .and_then(|rows| rows.get(key))
            .cloned())
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        if !is_key(key) || value.len() > MAX_VALUE_BYTES {
            return Err(StoreError::Refused);
        }
        let mut memory = self.0.borrow_mut();
        memory.write(table)?;
        memory.set(table, key, Some(value));
        Ok(())
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        if !is_key(key) {
            return Err(StoreError::Refused);
        }
        let mut memory = self.0.borrow_mut();
        memory.write(table)?;
        memory.set(table, key, None);
        Ok(())
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        let mut memory = self.0.borrow_mut();
        memory.write(table)?;
        if to.is_some_and(|to| to <= from) {
            return Ok(());
        }
        let upper = to.map_or(Bound::Unbounded, Bound::Excluded);
        let keys: Vec<Vec<u8>> = memory.tables.get(table).map_or_else(Vec::new, |rows| {
            rows.range::<[u8], _>((Bound::Included(from), upper))
                .map(|(key, _)| key.clone())
                .collect()
        });
        for key in keys {
            memory.set(table, &key, None);
        }
        Ok(())
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        named(table)?;
        let memory = self.0.borrow();
        Ok(memory.tables.get(table).and_then(|rows| {
            rows.range::<[u8], _>((Bound::Included(from), Bound::Unbounded))
                .next()
                .map(|(key, value)| (key.clone(), value.clone()))
        }))
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        named(table)?;
        let memory = self.0.borrow();
        let upper = before.map_or(Bound::Unbounded, Bound::Excluded);
        Ok(memory.tables.get(table).and_then(|rows| {
            rows.range::<[u8], _>((Bound::Unbounded, upper))
                .next_back()
                .map(|(key, value)| (key.clone(), value.clone()))
        }))
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        let mut memory = self.0.borrow_mut();
        memory.burn()?;
        memory.undo.clear();
        memory.open = false;
        memory.commits += 1;
        if memory.kept.is_some() {
            memory.kept = Some(memory.tables.clone());
        }
        Ok(())
    }
}

/// The rows a shard writes (contract 06 §5): the names of their tables,
/// their keys and their values.
///
/// Integers in keys are big-endian and of fixed width, so that keys are in
/// the order of the numbers; integers in values are `uleb`.
pub mod rows {
    use alloc::vec::Vec;
    use core::num::NonZeroU64;

    use ravm_format::term::Id;
    use ravm_format::wire::{Reader, write_uleb};

    /// A row for every durable actor that is alive (§5.3).
    pub const ACTOR: &str = "actor";
    /// The continuations, in pieces (§5.4).
    pub const STATE: &str = "state";
    /// The messages in the mailboxes of durable actors (§5.5).
    pub const MAILBOX: &str = "mailbox";
    /// The links, monitors and names of durable actors (§5.6).
    pub const RELATION: &str = "relation";
    /// The links and monitors of volatile actors with durable ones.
    pub const VOLATILE: &str = "volatile";
    /// The registry of names, of durable actors.
    pub const NAME: &str = "name";
    /// When a stored actor has something to do (§5.7).
    pub const DUE: &str = "due";

    /// What the shard stores of itself (§5.1).
    pub const META: &str = "meta";
    /// The atoms the shard knows (§5.2).
    pub const ATOM: &str = "atom";
    /// The actors whose rows could not be read (§9.3).
    pub const QUARANTINE: &str = "quarantine";

    /// The records the shard holds for other shards (contract 08 §7.1).
    pub const OUTBOX: &str = "outbox";
    /// Up to where the shard has applied the records of each other shard
    /// (contract 08 §7.2).
    pub const INBOX: &str = "inbox";

    /// The tables of the rows of actors.
    pub const TABLES: [&str; 7] = [ACTOR, STATE, MAILBOX, RELATION, VOLATILE, NAME, DUE];
    /// Every table of the core: a store in which none has a row is new
    /// (§7.1).
    pub const ALL: [&str; 14] = [
        META, ATOM, ACTOR, STATE, MAILBOX, RELATION, VOLATILE, NAME, DUE, QUARANTINE, OUTBOX,
        INBOX, HOST_CALL, CAPABILITY,
    ];

    /// The capabilities the shard has granted (contract 09 §7.1): the
    /// serial of each, and the name of its resource.
    pub const CAPABILITY: &str = "capability";

    /// The unanswered requests of durable actors (contract 09 §7.2): by
    /// the serial of the Reference of each.
    pub const HOST_CALL: &str = "host_call";

    /// The rows of `meta`: the format of the store.
    pub const FORMAT: &str = "format";
    /// The format this contract defines.
    pub const FORMAT_VERSION: u64 = 1;
    /// The format of a store that holds a row of contract 08 (its §7.5).
    pub const FORMAT_CHANNELS: u64 = 2;
    /// The format of a store that holds a row of contract 09 (its §7.4).
    pub const FORMAT_REQUESTS: u64 = 3;
    /// The format of a store that holds an actor of a release that was
    /// declared (§5.3).
    pub const FORMAT_RELEASES: u64 = 4;
    /// The format of the level of a rehearsal (contract 10 §6.5): the
    /// rows of the format before it, and nothing else.
    #[cfg(feature = "rehearsal")]
    pub const FORMAT_REHEARSAL: u64 = 5;

    /// The level a format is of (contract 10 §6.2), if this build reads
    /// it.
    #[must_use]
    pub fn level_of(format: u64) -> Option<u32> {
        match format {
            FORMAT_VERSION..=FORMAT_RELEASES => Some(1),
            #[cfg(feature = "rehearsal")]
            FORMAT_REHEARSAL => Some(2),
            _ => None,
        }
    }
    /// The index of the shard.
    pub const SHARD: &str = "shard";
    /// How often the shard has been activated.
    pub const INCARNATION: &str = "incarnation";
    /// The time the shard was last told, the messages it has ever stored
    /// and the durable actors that are alive.
    pub const CLOCK: &str = "clock";

    /// One number as a value.
    #[must_use]
    pub fn number(value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        write_uleb(&mut out, value);
        out
    }

    /// The value of the `clock` row.
    #[must_use]
    pub fn clock((now, arrivals, actors): (u64, u64, u64)) -> Vec<u8> {
        let mut out = number(now);
        write_uleb(&mut out, arrivals);
        write_uleb(&mut out, actors);
        out
    }

    /// The `N` numbers a value is, if it is exactly that: each minimal,
    /// and nothing after them.
    #[must_use]
    pub fn numbers<const N: usize>(value: &[u8]) -> Option<[u64; N]> {
        let mut reader = Reader::new(value);
        let mut numbers = [0; N];
        for number in &mut numbers {
            *number = reader.uleb64().ok()?;
        }
        (reader.remaining() == 0).then_some(numbers)
    }

    /// The most bytes one piece of a continuation has.
    pub const PIECE_BYTES: usize = 1 << 20;

    /// A link with the actor the key names.
    pub const LINK: u8 = 0x01;
    /// A monitor the actor holds, under the reference the key names.
    pub const MONITOR: u8 = 0x02;
    /// A monitor on the actor, under the reference the key names.
    pub const WATCHER: u8 = 0x03;
    /// The actor's name.
    pub const NAMED: u8 = 0x04;
    /// How many unlinks of the actor the actor of another shard that the
    /// key names has not answered (contract 08 §7.3).
    pub const UNLINKS: u8 = 0x05;

    /// The key of the `outbox` row of the record at the position
    /// `(incarnation, number)` for the shard `peer` (contract 08 §7.1).
    #[must_use]
    pub fn outbox(peer: u32, (incarnation, number): (u64, u64)) -> Vec<u8> {
        let mut key = peer.to_be_bytes().to_vec();
        key.extend_from_slice(&incarnation.to_be_bytes());
        key.extend_from_slice(&number.to_be_bytes());
        key
    }

    /// The shard and the position the key of an `outbox` row names.
    #[must_use]
    pub fn read_outbox(key: &[u8]) -> Option<(u32, (u64, u64))> {
        let (peer, rest) = key.split_first_chunk::<4>()?;
        let (incarnation, number) = rest.split_first_chunk::<8>()?;
        let number = <[u8; 8]>::try_from(number).ok()?;
        Some((
            u32::from_be_bytes(*peer),
            (u64::from_be_bytes(*incarnation), u64::from_be_bytes(number)),
        ))
    }

    /// The key of the `inbox` row of the shard `peer` (contract 08 §7.2),
    /// and the beginning of the key of every `outbox` row for it.
    #[must_use]
    pub fn peer(peer: u32) -> Vec<u8> {
        peer.to_be_bytes().to_vec()
    }

    /// The value of an `inbox` row: a position.
    #[must_use]
    pub fn mark((incarnation, number): (u64, u64)) -> Vec<u8> {
        let mut out = self::number(incarnation);
        write_uleb(&mut out, number);
        out
    }

    /// The key of the `actor` row of `serial`, and the beginning of the
    /// key of every other row that belongs to it.
    #[must_use]
    pub fn actor(serial: u64) -> Vec<u8> {
        serial.to_be_bytes().to_vec()
    }

    /// The key that follows every row of `serial`, if there is one.
    #[must_use]
    pub fn after(serial: u64) -> Option<Vec<u8>> {
        serial.checked_add(1).map(actor)
    }

    /// The key of piece `chunk` of the continuation of `serial`.
    #[must_use]
    pub fn state(serial: u64, chunk: u32) -> Vec<u8> {
        let mut key = actor(serial);
        key.extend_from_slice(&chunk.to_be_bytes());
        key
    }

    /// How many pieces a continuation of `bytes` bytes is stored in.
    #[must_use]
    pub fn pieces(bytes: usize) -> u32 {
        u32::try_from(bytes.div_ceil(PIECE_BYTES)).unwrap_or(u32::MAX)
    }

    /// The key of the message of `serial` that arrived as the shard's
    /// `arrival`th.
    #[must_use]
    pub fn mailbox(serial: u64, arrival: u64) -> Vec<u8> {
        let mut key = actor(serial);
        key.extend_from_slice(&arrival.to_be_bytes());
        key
    }

    /// The key of a row of `kind` of `serial`, without what follows the
    /// kind.
    #[must_use]
    pub fn relation(serial: u64, kind: u8) -> Vec<u8> {
        let mut key = actor(serial);
        key.push(kind);
        key
    }

    /// The key of the link of `serial` with `other`.
    #[must_use]
    pub fn link(serial: u64, other: Id) -> Vec<u8> {
        let mut key = relation(serial, LINK);
        key.extend_from_slice(&other.shard.to_be_bytes());
        key.extend_from_slice(&other.serial.get().to_be_bytes());
        key
    }

    /// The key of the count of unlinks of `serial` that `other` has not
    /// answered.
    #[must_use]
    pub fn unlinks(serial: u64, other: Id) -> Vec<u8> {
        let mut key = relation(serial, UNLINKS);
        key.extend_from_slice(&other.shard.to_be_bytes());
        key.extend_from_slice(&other.serial.get().to_be_bytes());
        key
    }

    /// The key of the monitor that `serial` holds under its reference
    /// with the serial `reference`.
    #[must_use]
    pub fn monitor(serial: u64, reference: u64) -> Vec<u8> {
        let mut key = relation(serial, MONITOR);
        key.extend_from_slice(&reference.to_be_bytes());
        key
    }

    /// The key of the monitor on `serial` under `reference`.
    #[must_use]
    pub fn watcher(serial: u64, reference: Id) -> Vec<u8> {
        let mut key = relation(serial, WATCHER);
        key.extend_from_slice(&reference.shard.to_be_bytes());
        key.extend_from_slice(&reference.serial.get().to_be_bytes());
        key
    }

    /// The key of the `due` row of `serial` at `time`.
    #[must_use]
    pub fn due(time: u64, serial: u64) -> Vec<u8> {
        let mut key = time.to_be_bytes().to_vec();
        key.extend_from_slice(&serial.to_be_bytes());
        key
    }

    /// A Pid or a Reference in a value.
    pub fn write_id(out: &mut Vec<u8>, id: Id) {
        write_uleb(out, u64::from(id.shard));
        write_uleb(out, id.serial.get());
    }

    /// A Pid or a Reference as a value.
    #[must_use]
    pub fn id(id: Id) -> Vec<u8> {
        let mut value = Vec::new();
        write_id(&mut value, id);
        value
    }

    /// The value of an `actor` row whose wait record is that of a new
    /// actor (§5.3). `priority` is 0 for max, 1 for high and 2 for normal.
    #[must_use]
    pub fn actor_value(priority: u8, trap_exit: bool, until: Option<u64>) -> Vec<u8> {
        actor_value_with(priority, trap_exit, until, (0, 0, 0))
    }

    /// The value of an `actor` row (§5.3) with the wait record `wait`: an
    /// incarnation, what was carried, and what is unpaid.
    #[must_use]
    pub fn actor_value_with(
        priority: u8,
        trap_exit: bool,
        until: Option<u64>,
        wait: (u64, u64, u64),
    ) -> Vec<u8> {
        let mut value = alloc::vec![priority, u8::from(trap_exit)];
        match until {
            None => value.push(0),
            Some(time) => {
                value.push(1);
                write_uleb(&mut value, time);
            }
        }
        for number in [wait.0, wait.1, wait.2] {
            write_uleb(&mut value, number);
        }
        value
    }

    /// [`actor_value_with`] of an actor of the release `release`: the
    /// same value for the base release, and with the flag of a release
    /// and its number at the end for another (§5.3).
    #[must_use]
    pub fn actor_value_bound(
        priority: u8,
        trap_exit: bool,
        until: Option<u64>,
        wait: (u64, u64, u64),
        release: u32,
    ) -> Vec<u8> {
        let mut value = actor_value_with(priority, trap_exit, until, wait);
        if release != 0 {
            if let Some(flags) = value.get_mut(1) {
                *flags |= BOUND;
            }
            write_uleb(&mut value, u64::from(release));
        }
        value
    }

    /// The bit of the flags of an `actor` row that says the row ends
    /// with the number of a release.
    const BOUND: u8 = 2;

    /// What follows the wait record of an `actor` row whose flags are
    /// `flags`: the release, 0 where the row names none. `None` for a
    /// row that does not end there, or names the base release.
    fn read_bound(reader: &mut Reader<'_>, flags: u8) -> Option<u32> {
        let release = if flags & BOUND == 0 {
            0
        } else {
            reader.uleb32().ok().filter(|release| *release != 0)?
        };
        (reader.remaining() == 0).then_some(release)
    }

    /// The release the value of an `actor` row binds its actor to (§5.3),
    /// if it is one.
    #[must_use]
    pub fn read_release(value: &[u8]) -> Option<u32> {
        let mut reader = Reader::new(value);
        reader.u8().ok()?;
        let flags = reader.u8().ok()?;
        if reader.u8().ok()? == 1 {
            reader.uleb64().ok()?;
        }
        for _ in 0..3 {
            reader.uleb64().ok()?;
        }
        read_bound(&mut reader, flags)
    }

    /// The wait record of the value of an `actor` row (§5.3), if it is
    /// one: an incarnation, what was carried, and what is unpaid.
    #[must_use]
    pub fn read_wait(value: &[u8]) -> Option<(u64, u64, u64)> {
        let mut reader = Reader::new(value);
        reader.u8().ok()?;
        let flags = reader.u8().ok()?;
        if reader.u8().ok()? == 1 {
            reader.uleb64().ok()?;
        }
        let wait = (
            reader.uleb64().ok()?,
            reader.uleb64().ok()?,
            reader.uleb64().ok()?,
        );
        read_bound(&mut reader, flags).map(|_| wait)
    }

    /// What the value of an `actor` row says (§5.3), if it is one: the
    /// priority, `trap_exit`, and until when the actor waits. The wait
    /// record must be there and is not given.
    #[must_use]
    pub fn read_actor(value: &[u8]) -> Option<(u8, bool, Option<u64>)> {
        let mut reader = Reader::new(value);
        let priority = reader.u8().ok().filter(|priority| *priority <= 2)?;
        let flags = reader.u8().ok().filter(|flags| *flags <= 3)?;
        let until = match reader.u8().ok()? {
            0 => None,
            1 => Some(reader.uleb64().ok()?),
            _ => return None,
        };
        for _ in 0..3 {
            reader.uleb64().ok()?;
        }
        read_bound(&mut reader, flags).map(|_| (priority, flags & 1 == 1, until))
    }

    /// A Pid or a Reference in a value.
    fn read_id(reader: &mut Reader<'_>) -> Option<Id> {
        let shard = reader.uleb32().ok()?;
        let serial = NonZeroU64::new(reader.uleb64().ok()?)?;
        Some(Id { shard, serial })
    }

    /// The Pid or the Reference a value is, if it is exactly one.
    #[must_use]
    pub fn read_one_id(value: &[u8]) -> Option<Id> {
        let mut reader = Reader::new(value);
        let id = read_id(&mut reader)?;
        (reader.remaining() == 0).then_some(id)
    }

    /// What the value of a `mailbox` row says (§5.5), if it is one: the
    /// stamp, the key, and the message's document, which is not looked
    /// at.
    #[must_use]
    pub fn read_mailbox(value: &[u8]) -> Option<(u64, Option<Id>, &[u8])> {
        let mut reader = Reader::new(value);
        let stamp = reader.uleb64().ok()?;
        let key = match reader.u8().ok()? {
            0 => None,
            1 => Some(read_id(&mut reader)?),
            _ => return None,
        };
        Some((stamp, key, value.get(reader.position()..)?))
    }

    /// The serial a key begins with, and the rest of the key.
    #[must_use]
    pub fn split(key: &[u8]) -> Option<(u64, &[u8])> {
        let (serial, rest) = key.split_first_chunk::<8>()?;
        Some((u64::from_be_bytes(*serial), rest))
    }

    /// The shard and the serial that the rest of the key of a link or of
    /// a monitor on an actor is.
    #[must_use]
    pub fn key_id(rest: &[u8]) -> Option<Id> {
        let (shard, rest) = rest.split_first_chunk::<4>()?;
        let serial: [u8; 8] = rest.try_into().ok()?;
        Some(Id {
            shard: u32::from_be_bytes(*shard),
            serial: NonZeroU64::new(u64::from_be_bytes(serial))?,
        })
    }

    /// The value of a `quarantine` row (§5): the incarnation in which
    /// the actor was set aside, the name of the error, and the bytes its
    /// `actor` row had, or the first 1,048,576 of them.
    #[must_use]
    pub fn quarantine(incarnation: u64, error: &str, actor: &[u8]) -> Vec<u8> {
        let mut value = number(incarnation);
        let name = &error.as_bytes()[..error.floor_char_boundary(255)];
        value.push(u8::try_from(name.len()).unwrap_or(u8::MAX));
        value.extend_from_slice(name);
        // As much of it as a value takes with what stands before it.
        value.extend_from_slice(&actor[..actor.len().min(PIECE_BYTES)]);
        value
    }

    /// The value of a `mailbox` row (§5.5), without the message's
    /// document, which follows it.
    #[must_use]
    pub fn mailbox_head(stamp: u64, key: Option<Id>) -> Vec<u8> {
        let mut value = Vec::new();
        write_uleb(&mut value, stamp);
        match key {
            None => value.push(0),
            Some(reference) => {
                value.push(1);
                write_id(&mut value, reference);
            }
        }
        value
    }
}
