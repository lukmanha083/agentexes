//! A SQLite file as the place of a shard's rows, for the workloads of
//! `crates/ravm-core/benches/workloads/durable.rs`.
#![allow(dead_code)] // Each user takes a part of this.

use std::path::PathBuf;

use ravm_core::store::Store;
use ravm_host::sqlite::{Durability, SqliteStore};

use crate::durable::Place;

/// The file at a path, opened with one durability. It is removed when
/// this is dropped.
pub struct InFile {
    path: PathBuf,
    durability: Durability,
}

impl InFile {
    pub fn new(path: PathBuf, durability: Durability) -> Self {
        let place = Self { path, durability };
        place.remove();
        place
    }

    /// The bytes of the file.
    pub fn bytes(&self) -> u64 {
        std::fs::metadata(&self.path).map_or(0, |file| file.len())
    }

    fn remove(&self) {
        for suffix in ["", "-journal"] {
            let mut side = self.path.clone().into_os_string();
            side.push(suffix);
            let _ = std::fs::remove_file(side);
        }
    }
}

impl Drop for InFile {
    fn drop(&mut self) {
        self.remove();
    }
}

impl Place for InFile {
    // The shard that had the file is dropped before either is called:
    // a file is the store of one shard at a time.
    fn fresh(&self) -> Box<dyn Store> {
        self.remove();
        self.again()
    }

    fn again(&self) -> Box<dyn Store> {
        Box::new(SqliteStore::open_with(&self.path, self.durability).expect("the file opens"))
    }
}
