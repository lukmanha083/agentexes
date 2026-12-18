//! Measures what persistence costs over the store in a SQLite file: the
//! numbers of `docs/ravm/calibration.md` §11 that are not of the store
//! in memory, which `ravm-core`'s example `calibrate` measures.
//!
//! ```sh
//! cargo run --release -p ravm-host --example persist [DIRECTORY]
//! ```
//!
//! Once with commits that the operating system writes in its own time,
//! which shows the shard and the engine, and once with commits that are
//! durable when they return (contract 06 §2.3), which shows the disk.

#[path = "../../ravm-core/benches/workloads/durable.rs"]
mod durable;
#[path = "common/place.rs"]
mod place;

use std::path::PathBuf;
use std::time::Duration;

use durable::{ACTORS, Programs};
use place::InFile;
use ravm_host::sqlite::Durability;

/// Each number is the fastest of the runs of this long, and of one at
/// least.
const MEASURE: Duration = Duration::from_millis(1000);

fn main() {
    // The file is in the directory given, or in the workspace's `target`:
    // not in the system's temporary directory, which is often in memory,
    // where a sync costs nothing.
    let directory = std::env::args().nth(1).map_or_else(
        || PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")),
        PathBuf::from,
    );
    std::fs::create_dir_all(&directory).expect("the directory is there or can be made");
    let path = directory.join(format!("ravm-persist-{}.db", std::process::id()));
    for (name, durability) in [
        ("not synced", Durability::Off),
        ("synced at every commit", Durability::Full),
    ] {
        println!("SQLite, {name}:");
        println!();
        let place = InFile::new(path.clone(), durability);
        durable::report(&place, MEASURE);
        println!();
    }
    // What the file grows by for each of many actors that wait.
    let programs = Programs::new();
    let place = InFile::new(path, Durability::Off);
    let empty = durable::file_of(&programs, &place, 0, &|| place.bytes());
    let full = durable::file_of(&programs, &place, ACTORS, &|| place.bytes());
    println!(
        "The file of a shard with no actor is {empty} bytes, and with {ACTORS} durable actors that wait {full}: {} bytes for each.",
        (full - empty) / ACTORS as u64
    );
}
