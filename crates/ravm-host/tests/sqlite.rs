//! The store in a SQLite file (contract 06 §2.4): it does what every
//! store must, and a file is the store of one shard.

use std::path::PathBuf;

use ravm_core::pending::Pending;
use ravm_core::store::{Store, StoreError};
use ravm_host::sqlite::{Durability, OpenError, SqliteStore};

/// A file of this name for one test, which is not there yet.
fn file(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("sqlite-{name}.db"));
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut side = path.clone().into_os_string();
        side.push(suffix);
        let _ = std::fs::remove_file(side);
    }
    path
}

#[test]
fn the_store_in_a_file_does_what_every_store_must() {
    for (name, durability) in [("full", Durability::Full), ("off", Durability::Off)] {
        let path = file(&format!("conformance-{name}"));
        ravm_core::conformance::store(&mut || {
            SqliteStore::open_with(&path, durability)
                .map(|store| Box::new(store) as Box<dyn Store>)
                .map_err(|_| StoreError::Failed)
        })
        .expect("conforms");
    }
}

#[test]
fn the_store_that_keeps_its_transaction_in_memory_does_over_a_file_what_every_store_must() {
    let path = file("conformance-pending");
    ravm_core::conformance::store(&mut || {
        SqliteStore::open_with(&path, Durability::Off)
            .map(|store| Box::new(Pending::new(store)) as Box<dyn Store>)
            .map_err(|_| StoreError::Failed)
    })
    .expect("conforms");
}

#[test]
fn a_file_is_the_store_of_one_shard_at_a_time() {
    let path = file("locked");
    let mut first = SqliteStore::open(&path).expect("opens");
    // While it is open nobody else opens it, whether it has written
    // or not.
    assert!(matches!(
        SqliteStore::open(&path),
        Err(OpenError::Engine(_))
    ));
    first.put("t", b"k", b"v").expect("put");
    first.commit().expect("commit");
    assert!(matches!(
        SqliteStore::open(&path),
        Err(OpenError::Engine(_))
    ));
    drop(first);
    let second = SqliteStore::open(&path).expect("opens");
    assert_eq!(second.get("t", b"k"), Ok(Some(b"v".to_vec())));
}

#[test]
fn a_database_of_something_else_is_not_opened() {
    let path = file("foreign");
    let connection = rusqlite::Connection::open(&path).expect("opens");
    connection
        .execute_batch("CREATE TABLE t_meta (k BLOB PRIMARY KEY, v BLOB NOT NULL)")
        .expect("creates");
    drop(connection);
    assert!(matches!(
        SqliteStore::open(&path),
        Err(OpenError::NotAStore)
    ));

    // Nor one that has no table, but something else.
    let path = file("view");
    let connection = rusqlite::Connection::open(&path).expect("opens");
    connection
        .execute_batch("CREATE VIEW seen AS SELECT 1")
        .expect("creates");
    drop(connection);
    assert!(matches!(
        SqliteStore::open(&path),
        Err(OpenError::NotAStore)
    ));

    // What is refused is left as it was: its journal is still the log
    // it was made with.
    let path = file("logged");
    let mode = |connection: &rusqlite::Connection| {
        connection
            .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
            .expect("reads")
    };
    let connection = rusqlite::Connection::open(&path).expect("opens");
    connection
        .execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE other (a)")
        .expect("creates");
    assert_eq!(mode(&connection), "wal");
    drop(connection);
    assert!(matches!(
        SqliteStore::open(&path),
        Err(OpenError::NotAStore)
    ));
    assert_eq!(
        mode(&rusqlite::Connection::open(&path).expect("opens")),
        "wal"
    );

    // Nor is what is not a database.
    let path = file("text");
    std::fs::write(&path, "this is not a database, whatever its name says").expect("writes");
    assert!(matches!(
        SqliteStore::open(&path),
        Err(OpenError::Engine(_))
    ));
}

#[test]
fn a_store_of_a_later_version_is_not_opened() {
    let path = file("later");
    let mut store = SqliteStore::open(&path).expect("opens");
    store.put("t", b"k", b"v").expect("put");
    store.commit().expect("commit");
    drop(store);
    let connection = rusqlite::Connection::open(&path).expect("opens");
    connection
        .pragma_update(None, "user_version", 2)
        .expect("sets");
    drop(connection);
    assert!(matches!(
        SqliteStore::open(&path),
        Err(OpenError::Version(2))
    ));
}

#[test]
fn a_file_that_was_only_read_is_still_no_store() {
    let path = file("read");
    let store = SqliteStore::open(&path).expect("opens");
    assert_eq!(store.get("t", b"k"), Ok(None));
    drop(store);
    // It is an empty database, as before: one that a store may become.
    let connection = rusqlite::Connection::open(&path).expect("opens");
    let application: i64 = connection
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .expect("reads");
    assert_eq!(application, 0);
}

#[test]
fn the_store_without_a_file_does_what_a_store_must_between_two_openings() {
    let mut store = SqliteStore::in_memory().expect("opens");
    store.put("t", b"k", b"v").expect("put");
    assert_eq!(store.get("t", b"k"), Ok(Some(b"v".to_vec())));
    store.commit().expect("commit");
    assert_eq!(
        store.next("t", b""),
        Ok(Some((b"k".to_vec(), b"v".to_vec())))
    );
    assert_eq!(store.failure().message(), None);
}

#[test]
fn what_the_engine_says_of_a_failure_is_kept() {
    let path = file("damaged");
    let mut store = SqliteStore::open(&path).expect("opens");
    store.put("t", b"k", b"v").expect("put");
    store.commit().expect("commit");
    drop(store);
    // A row whose value is not bytes: the file was written by another.
    let connection = rusqlite::Connection::open(&path).expect("opens");
    connection
        .execute("UPDATE t_t SET v = 'text'", [])
        .expect("updates");
    drop(connection);
    let store = SqliteStore::open(&path).expect("opens");
    let failure = store.failure();
    assert_eq!(store.get("t", b"k"), Err(StoreError::Failed));
    assert!(failure.message().is_some());
    // A store whose engine has failed does nothing more.
    let mut store = store;
    assert_eq!(store.put("other", b"k", b"v"), Err(StoreError::Failed));
    assert_eq!(store.get("other", b"k"), Err(StoreError::Failed));
    assert_eq!(store.commit(), Err(StoreError::Failed));
    drop(store);
    let store = SqliteStore::open(&path).expect("opens");
    assert_eq!(store.get("other", b"k"), Ok(None));
}
