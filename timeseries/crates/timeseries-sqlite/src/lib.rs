//! The store of [`timeseries_core::Database`] in a SQLite file, native
//! only. A table is `t_<name> (key INTEGER PRIMARY KEY, value BLOB)`.

use rusqlite::{Connection, params};
use std::path::Path;
use timeseries_core::{Store, Table};

const TABLES: [Table; 4] = [Table::Block, Table::Open, Table::Summary, Table::Meta];

fn name(table: Table) -> &'static str {
    match table {
        Table::Block => "t_block",
        Table::Open => "t_open",
        Table::Summary => "t_summary",
        Table::Meta => "t_meta",
    }
}

/// A store in one SQLite database. What is not committed when it is
/// dropped is gone.
pub struct SqliteStore {
    db: Connection,
    open: bool,
    written: usize,
}

impl SqliteStore {
    /// Opens the store in the file at `path`, which is made if it is not
    /// there. A commit is durable when it returns.
    ///
    /// # Errors
    ///
    /// If SQLite cannot open the file or make the tables.
    pub fn open(path: impl AsRef<Path>) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "synchronous", "EXTRA")?;
        for table in TABLES {
            db.execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS {} (key INTEGER PRIMARY KEY, value BLOB NOT NULL)",
                name(table)
            ))?;
        }
        Ok(Self {
            db,
            open: false,
            written: 0,
        })
    }

    /// The rows written since the store was opened, as Cloudflare bills
    /// them: a put is one, and so is each row deleted.
    #[must_use]
    pub fn written(&self) -> usize {
        self.written
    }

    fn write(&mut self, sql: &str, values: impl rusqlite::Params) -> rusqlite::Result<usize> {
        if !self.open {
            self.db.execute_batch("BEGIN IMMEDIATE")?;
            self.open = true;
        }
        let rows = self.db.prepare_cached(sql)?.execute(values)?;
        self.written += rows;
        Ok(rows)
    }
}

impl Store for SqliteStore {
    type Error = rusqlite::Error;

    fn put(&mut self, table: Table, key: i64, value: &[u8]) -> rusqlite::Result<()> {
        let sql = format!(
            "INSERT INTO {} VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            name(table)
        );
        self.write(&sql, params![key, value]).map(|_| ())
    }

    fn delete(&mut self, table: Table, from: i64, to: i64) -> rusqlite::Result<usize> {
        let sql = format!("DELETE FROM {} WHERE key BETWEEN ?1 AND ?2", name(table));
        self.write(&sql, [from, to])
    }

    fn scan(
        &self,
        table: Table,
        from: i64,
        to: i64,
        each: &mut dyn FnMut(i64, &[u8]) -> bool,
    ) -> rusqlite::Result<()> {
        let mut select = self.db.prepare_cached(&format!(
            "SELECT key, value FROM {} WHERE key BETWEEN ?1 AND ?2 ORDER BY key",
            name(table)
        ))?;
        let mut rows = select.query([from, to])?;
        while let Some(row) = rows.next()? {
            if !each(row.get(0)?, row.get_ref(1)?.as_blob()?) {
                break;
            }
        }
        Ok(())
    }

    fn commit(&mut self) -> rusqlite::Result<()> {
        if self.open {
            self.db.execute_batch("COMMIT")?;
            self.open = false;
        }
        Ok(())
    }
}
