//! The store of a shard in a SQLite file (contract 06 §2.4).
//!
//! A table of the store is a table of the database, made in the
//! transaction that first writes to it:
//!
//! ```sql
//! CREATE TABLE "t_<name>" (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID
//! ```
//!
//! The prefix keeps the store's names apart from those the engine has
//! for itself (`sqlite_…`). SQLite compares blobs byte by byte, a proper
//! prefix first: the order of the contract.
//!
//! One transaction of the store is one of SQLite, begun by the first
//! write after a commit. It is never rolled back by the store: it is
//! gone when the connection is, which is when the store is dropped.
//!
//! The file is the store of one shard, and of nothing else while it is
//! open: the connection holds it locked from the moment it is opened.
//!
//! A store whose engine has failed once does nothing more: every later
//! operation fails. The engine may have dropped the open transaction,
//! and what followed would be written outside any (contract 06 §9.1).

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;

use ravm_core::store::{MAX_VALUE_BYTES, Row, Store, StoreError, is_key, is_table};
use rusqlite::{Connection, OptionalExtension, params};

/// What marks a database as a store of this kind: `RAVM` in ASCII, the
/// `application_id` of the file.
const APPLICATION: i64 = 0x5241_564D;

/// The version of how the tables of a store are kept in the file, its
/// `user_version`. What the rows hold has a version of its own, the
/// `format` row of `meta` (contract 06 §5.1).
const VERSION: i64 = 1;

/// Why a file was not opened as a store.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// SQLite could not open or read the file.
    #[error("the file cannot be opened as a database: {0}")]
    Engine(#[from] rusqlite::Error),
    /// The file is a database of something else.
    #[error("the file is a database, and not the store of a shard")]
    NotAStore,
    /// The file is a store of another version of this layout.
    #[error("the file is a store of version {0}, which this build does not read")]
    Version(i64),
}

/// When a commit is durable (contract 06 §2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Durability {
    /// When `commit` returns: the file and its journal are synced at
    /// every commit, and the directory when the journal goes. The first
    /// case of §2.3.
    #[default]
    Full,
    /// Never by the store: the operating system writes the file in its
    /// own time. If the machine stops, a commit that returned may be
    /// lost, and the file may be left corrupt and have to be made
    /// again. Neither case of §2.3 holds: for tests, and for what can be
    /// built again. A process that ends leaves the file whole.
    Off,
}

/// What the engine said when an operation last failed. A clone is the
/// same record: whoever gives the store to a shard keeps one.
#[derive(Debug, Clone, Default)]
pub struct Failure(Rc<RefCell<Option<String>>>);

impl Failure {
    /// The message of the last failure, if there was one.
    #[must_use]
    pub fn message(&self) -> Option<String> {
        self.0.borrow().clone()
    }
}

/// The store of one shard in a SQLite file.
#[derive(Debug)]
pub struct SqliteStore {
    connection: Connection,
    /// The tables the database has, by the store's names.
    tables: BTreeSet<String>,
    /// Whether a transaction is open.
    open: bool,
    /// Whether the engine has failed: nothing is done after that.
    broken: Cell<bool>,
    /// Whether the file is marked as a store yet.
    marked: bool,
    failure: Failure,
}

impl SqliteStore {
    /// Opens the store in the file at `path`, which is made if it is
    /// not there. A commit is durable when it returns.
    ///
    /// # Errors
    ///
    /// If the file cannot be opened, is locked by another, or is not a
    /// store this build reads.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OpenError> {
        Self::open_with(path, Durability::Full)
    }

    /// The same, with the durability of a commit chosen.
    ///
    /// # Errors
    ///
    /// As [`SqliteStore::open`].
    pub fn open_with(path: impl AsRef<Path>, durability: Durability) -> Result<Self, OpenError> {
        let connection = Connection::open(path)?;
        // What another holds locked is not waited for.
        connection.busy_timeout(std::time::Duration::ZERO)?;
        // Nothing else reads or writes the file while it is open here:
        // the lock that a transaction takes is kept when it ends, and
        // one that writes nothing takes it.
        connection.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        connection.execute_batch("BEGIN EXCLUSIVE; COMMIT")?;
        let store = Self::over(connection, durability)?;
        // The journal beside the file, which a commit syncs: not a log
        // that another tool may have left the file with. The file
        // keeps what is set here, so it is set only in what is, or may
        // become, a store.
        store
            .connection
            .pragma_update(None, "journal_mode", "DELETE")?;
        Ok(store)
    }

    /// A store in a database that is in memory and gone with the store:
    /// the engine without a file.
    ///
    /// # Errors
    ///
    /// If SQLite cannot make the database.
    pub fn in_memory() -> Result<Self, OpenError> {
        Self::over(Connection::open_in_memory()?, Durability::Off)
    }

    fn over(connection: Connection, durability: Durability) -> Result<Self, OpenError> {
        // Every operation is a statement of its own for each table.
        connection.set_prepared_statement_cache_capacity(128);
        connection.pragma_update(
            None,
            "synchronous",
            match durability {
                Durability::Full => "EXTRA",
                Durability::Off => "OFF",
            },
        )?;
        let application: i64 =
            connection.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        // Everything the database has, a view or an index as much as a
        // table.
        let schema = connection
            .prepare("SELECT type, name FROM sqlite_schema")?
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        // A database with nothing in it becomes a store at its first
        // write. Any other must be one already.
        let marked = application == APPLICATION;
        if !marked && (application != 0 || version != 0 || !schema.is_empty()) {
            return Err(OpenError::NotAStore);
        }
        if marked && version != VERSION {
            return Err(OpenError::Version(version));
        }
        let tables = schema
            .iter()
            .filter(|(kind, _)| kind == "table")
            .filter_map(|(_, name)| name.strip_prefix("t_"))
            .filter(|name| is_table(name))
            .map(String::from)
            .collect();
        Ok(Self {
            connection,
            tables,
            open: false,
            broken: Cell::new(false),
            marked,
            failure: Failure::default(),
        })
    }

    /// The record of what the engine says when an operation fails.
    #[must_use]
    pub fn failure(&self) -> Failure {
        self.failure.clone()
    }

    /// Notes what the engine said, and gives the error of the contract.
    /// The store does nothing from here on.
    fn failed(&self, error: &rusqlite::Error) -> StoreError {
        *self.failure.0.borrow_mut() = Some(error.to_string());
        self.broken.set(true);
        StoreError::Failed
    }

    /// Refuses what cannot be the name of a table, and everything once
    /// the engine has failed.
    fn takes(&self, table: &str) -> Result<(), StoreError> {
        if !is_table(table) {
            Err(StoreError::Refused)
        } else if self.broken.get() {
            Err(StoreError::Failed)
        } else {
            Ok(())
        }
    }

    /// Whether the database has the table: one that it has not has no
    /// row.
    fn has(&self, table: &str) -> bool {
        self.tables.contains(table)
    }

    /// One row of a query over `table` that gives a key and a value.
    fn row(&self, sql: &str, bounds: impl rusqlite::Params) -> Result<Option<Row>, StoreError> {
        self.connection
            .prepare_cached(sql)
            .and_then(|mut statement| {
                statement
                    .query_row(bounds, |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
            })
            .map_err(|error| self.failed(&error))
    }

    /// Begins the transaction, if none is open.
    fn begin(&mut self) -> Result<(), StoreError> {
        if self.open {
            return Ok(());
        }
        self.connection
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|error| self.failed(&error))?;
        self.open = true;
        if !self.marked {
            self.connection
                .pragma_update(None, "application_id", APPLICATION)
                .and_then(|()| self.connection.pragma_update(None, "user_version", VERSION))
                .map_err(|error| self.failed(&error))?;
            self.marked = true;
        }
        Ok(())
    }

    /// Runs a write in the open transaction.
    fn write(&mut self, sql: &str, values: impl rusqlite::Params) -> Result<(), StoreError> {
        self.connection
            .prepare_cached(sql)
            .and_then(|mut statement| statement.execute(values))
            .map(|_| ())
            .map_err(|error| self.failed(&error))
    }
}

impl Store for SqliteStore {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.takes(table)?;
        if !is_key(key) {
            return Err(StoreError::Refused);
        }
        if !self.has(table) {
            return Ok(None);
        }
        let sql = format!("SELECT k, v FROM \"t_{table}\" WHERE k = ?1");
        Ok(self.row(&sql, params![key])?.map(|(_, value)| value))
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.takes(table)?;
        if !is_key(key) || value.len() > MAX_VALUE_BYTES {
            return Err(StoreError::Refused);
        }
        self.begin()?;
        if !self.has(table) {
            let sql = format!(
                "CREATE TABLE IF NOT EXISTS \"t_{table}\" \
                 (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID"
            );
            self.connection
                .execute_batch(&sql)
                .map_err(|error| self.failed(&error))?;
            self.tables.insert(String::from(table));
        }
        let sql = format!(
            "INSERT INTO \"t_{table}\" (k, v) VALUES (?1, ?2) \
             ON CONFLICT (k) DO UPDATE SET v = excluded.v"
        );
        self.write(&sql, params![key, value])
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.takes(table)?;
        if !is_key(key) {
            return Err(StoreError::Refused);
        }
        self.begin()?;
        if !self.has(table) {
            return Ok(());
        }
        let sql = format!("DELETE FROM \"t_{table}\" WHERE k = ?1");
        self.write(&sql, params![key])
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.takes(table)?;
        self.begin()?;
        if !self.has(table) {
            return Ok(());
        }
        match to {
            Some(to) => {
                let sql = format!("DELETE FROM \"t_{table}\" WHERE k >= ?1 AND k < ?2");
                self.write(&sql, params![from, to])
            }
            None => {
                let sql = format!("DELETE FROM \"t_{table}\" WHERE k >= ?1");
                self.write(&sql, params![from])
            }
        }
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.takes(table)?;
        if !self.has(table) {
            return Ok(None);
        }
        let sql = format!("SELECT k, v FROM \"t_{table}\" WHERE k >= ?1 ORDER BY k LIMIT 1");
        self.row(&sql, params![from])
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.takes(table)?;
        if !self.has(table) {
            return Ok(None);
        }
        match before {
            Some(before) => {
                let sql =
                    format!("SELECT k, v FROM \"t_{table}\" WHERE k < ?1 ORDER BY k DESC LIMIT 1");
                self.row(&sql, params![before])
            }
            None => {
                let sql = format!("SELECT k, v FROM \"t_{table}\" ORDER BY k DESC LIMIT 1");
                self.row(&sql, [])
            }
        }
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        if self.broken.get() {
            return Err(StoreError::Failed);
        }
        if !self.open {
            return Ok(());
        }
        self.connection
            .execute_batch("COMMIT")
            .map_err(|error| self.failed(&error))?;
        self.open = false;
        Ok(())
    }
}
