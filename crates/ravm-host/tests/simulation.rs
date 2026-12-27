//! The simulation of `ravm-core` over the store in a SQLite file: the
//! commit sequences, and the rows, are those of the same run over the
//! store in memory (contract 06 §2.4), also when the shard is lost at a
//! write, and when the process is (06 §6.4): a transaction that was cut
//! off leaves nothing in the file.

#[path = "../../ravm-core/tests/common/sim.rs"]
mod sim;

use std::path::{Path, PathBuf};
use std::process::Command;

use ravm_core::pending::Pending;
use ravm_core::shard::{Config, Shard};
use ravm_core::store::TableRow;
use ravm_host::sqlite::{Durability, SqliteStore};

const SEEDS: u64 = 24;

/// A file of this name for one test, which is not there yet.
fn file(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("simulation-{name}.db"));
    for suffix in ["", "-journal"] {
        let mut side = path.clone().into_os_string();
        side.push(suffix);
        let _ = std::fs::remove_file(side);
    }
    path
}

fn open(path: &PathBuf) -> SqliteStore {
    SqliteStore::open_with(path, Durability::Off).expect("opens")
}

/// A shard that holds the world, activated over the file.
fn shard_over(config: Config, path: &PathBuf) -> Shard {
    let (atoms, release) = sim::world();
    Shard::open(sim::SHARD, config, atoms, release, Box::new(open(path))).expect("activates")
}

/// The rows of the file, which nothing has open.
fn rows_of(path: &PathBuf) -> Vec<TableRow> {
    sim::stored(&open(path))
}

/// A replay with lives over the file: each life opens it again, and
/// finds what SQLite kept of the last.
fn living(config: Config, path: &Path) -> sim::Replay {
    let path = path.to_path_buf();
    let mut replay = sim::Replay::living(
        move || Box::new(open(&path)),
        move |store| sim::shard_on(config, store),
    );
    // As the replay over memory that it is compared with.
    replay.follow = true;
    replay
}

#[test]
fn the_simulation_over_a_file_is_the_simulation_over_memory() {
    let mut compared = 0;
    for seed in 0..SEEDS {
        let log = sim::generate_durable(seed);
        let mut memory = sim::run(&log);
        let path = file(&format!("run-{seed}"));
        // The replay holds the store against the shard after every
        // event and every slice (`Shard::check_stored`), here too.
        let mut on_file = sim::run_in(shard_over(log.config, &path), &log);
        assert!(
            memory.sequence == on_file.sequence,
            "seed {seed}: the commit sequences differ"
        );
        // And the two stores hold the same bytes, where nothing is left
        // open.
        if memory.shard.persist() && on_file.shard.persist() {
            let expected = memory.store.as_ref().expect("a store").rows();
            drop(on_file);
            assert!(rows_of(&path) == expected, "seed {seed}: the rows differ");
            compared += 1;
        }
    }
    assert!(compared > SEEDS / 2, "{compared}");
}

#[test]
fn a_shard_that_keeps_its_transaction_in_memory_leaves_the_same_file() {
    let mut compared = 0;
    for seed in 0..SEEDS {
        let log = sim::generate_durable(seed);
        let mut memory = sim::run(&log);
        let path = file(&format!("pending-{seed}"));
        // What the Durable Object adapter does (contract 06 §2.4): the
        // file is given whole transactions only.
        let (atoms, release) = sim::world();
        let store = Box::new(Pending::new(open(&path)));
        let shard = Shard::open(sim::SHARD, log.config, atoms, release, store).expect("activates");
        let mut on_file = sim::run_in(shard, &log);
        assert!(
            memory.sequence == on_file.sequence,
            "seed {seed}: the commit sequences differ"
        );
        if memory.shard.persist() && on_file.shard.persist() {
            let expected = memory.store.as_ref().expect("a store").rows();
            drop(on_file);
            assert!(rows_of(&path) == expected, "seed {seed}: the rows differ");
            compared += 1;
        }
    }
    assert!(compared > SEEDS / 2, "{compared}");
}

#[test]
fn a_shard_built_again_from_a_file_goes_on_as_one_built_again_from_memory() {
    let mut recovered = 0;
    for seed in 0..SEEDS {
        let log = sim::generate_durable(seed);
        let cut = log.events.len() / 2;
        let path = file(&format!("lives-{seed}"));
        // The first life, to the middle of the log.
        let mut memory = sim::Replay::new(log.config);
        let mut on_file = sim::Replay::bare(shard_over(log.config, &path));
        for event in &log.events[..cut] {
            memory.apply(event);
            on_file.apply(event);
        }
        assert!(
            memory.sequence == on_file.sequence,
            "seed {seed}: the first lives differ"
        );
        // Its memory is lost, and the open transaction with it.
        let store = memory.store.clone().expect("a store");
        drop(memory);
        drop(on_file);
        store.lose();
        assert!(
            rows_of(&path) == store.rows(),
            "seed {seed}: the rows a life left differ"
        );
        recovered += sim::known(&store.rows()).len();
        // The second life, from what the first left.
        let mut memory = sim::Replay::recovering(sim::shard_over(log.config, &store), store);
        let actors = sim::known(&rows_of(&path));
        let mut on_file = sim::Replay::bare(shard_over(log.config, &path));
        on_file.spawned = actors;
        assert_eq!(on_file.shard.incarnation(), 2);
        for event in &log.events[cut..] {
            memory.apply(event);
            on_file.apply(event);
        }
        assert!(memory.settle() == on_file.settle());
        assert!(
            memory.sequence == on_file.sequence,
            "seed {seed}: the second lives differ"
        );
    }
    assert!(recovered > 20, "{recovered}");
}

#[test]
fn a_log_with_losses_over_a_file_is_that_log_over_memory() {
    let mut lost = 0;
    for seed in 0..SEEDS {
        let log = sim::generate_crashing(seed);
        let memory = sim::run_lives(&log);
        let path = file(&format!("losses-{seed}"));
        let on_file = sim::run_in_replay(living(log.config, &path), &log);
        assert!(
            memory.sequence == on_file.sequence,
            "seed {seed}: the commit sequences differ"
        );
        // What each loss left in the file is what it left in memory.
        let losses = |replay: &sim::Replay| replay.lives.as_ref().expect("lives").losses.clone();
        let (memory, on_file) = (losses(&memory), losses(&on_file));
        assert_eq!(memory.len(), on_file.len(), "seed {seed}");
        for (number, (memory, on_file)) in memory.iter().zip(&on_file).enumerate() {
            assert!(
                memory.rows == on_file.rows,
                "seed {seed}: loss {number} left other rows"
            );
        }
        lost += memory.len();
    }
    assert!(lost > 100, "{lost}");
}

#[test]
fn a_shard_lost_at_a_write_leaves_in_the_file_what_it_leaves_in_memory() {
    let log = sim::generate_durable(3);
    let events = sim::steps(&log);
    let config = log.config;
    let path = file("lost");
    let on_file = || {
        // A new file for each replay.
        let _ = file("lost");
        living(config, &path)
    };
    let in_memory = move || sim::Replay::with_lives(config);
    let mut losses = 0;
    for write in (0..).step_by(4) {
        let Some(memory) = sim::lose(&in_memory, &events, &[write]) else {
            break;
        };
        let file = sim::lose(&on_file, &events, &[write]).expect("as many writes");
        assert!(
            memory.loss.rows == file.loss.rows,
            "a loss at write {write} left other rows"
        );
        assert!(
            memory.tail == file.tail && memory.end == file.end,
            "a loss at write {write} led elsewhere"
        );
        losses += 1;
    }
    assert!(losses > 40, "{losses}");
    // And between the losses of the file: lost at any write, it is as
    // one lost after its last commit.
    let swept = sim::sweep(&on_file, &events, &[], (0..).step_by(3), false)
        .unwrap_or_else(|what| panic!("over the file: {what}"));
    assert!(swept.losses > 60 && swept.between > 20, "{swept:?}");
}

/// The same of a shard with channels (contract 08): the rows of the
/// outbox and the marks, lost at every write of the file.
#[test]
fn a_shard_with_channels_lost_at_a_write_leaves_in_the_file_what_it_leaves_in_memory() {
    lost_at_every_write(&sim::channels(), "channels");
}

/// And of one whose actors have links and monitors with actors of
/// another shard (contract 08 §4, §7.3).
#[test]
fn a_shard_with_relations_to_another_lost_at_a_write_leaves_in_the_file_what_it_leaves_in_memory() {
    lost_at_every_write(&sim::signals(), "signals");
}

/// And of one whose actors ask the host (contract 09 §3.4, §7.2): the
/// rows of `host_call` and `capability`, and a reply given once.
#[test]
fn a_shard_with_requests_lost_at_a_write_leaves_in_the_file_what_it_leaves_in_memory() {
    lost_at_every_write(&sim::requests(), "requests");
}

/// And of one whose actors go to another release (specification §11):
/// the row of an actor that names its release.
#[test]
fn a_shard_with_upgrades_lost_at_a_write_leaves_in_the_file_what_it_leaves_in_memory() {
    lost_at_every_write(&sim::upgrades(), "upgrades");
}

fn lost_at_every_write(log: &sim::Log, name: &str) {
    let events = sim::steps(log);
    let config = log.config;
    let path = file(name);
    let on_file = || {
        // A new file for each replay.
        let _ = file(name);
        living(config, &path)
    };
    let in_memory = move || sim::Replay::with_lives(config);
    let mut losses = 0;
    for write in 0.. {
        let Some(memory) = sim::lose(&in_memory, &events, &[write]) else {
            break;
        };
        let file = sim::lose(&on_file, &events, &[write]).expect("as many writes");
        assert!(
            memory.loss.rows == file.loss.rows,
            "a loss at write {write} left other rows"
        );
        assert!(
            memory.tail == file.tail && memory.end == file.end,
            "a loss at write {write} led elsewhere"
        );
        losses += 1;
    }
    assert!(losses > 80, "{losses}");
    let swept = sim::sweep(&on_file, &events, &[], 0.., false)
        .unwrap_or_else(|what| panic!("over the file: {what}"));
    assert!(swept.losses > 80 && swept.between > 14, "{swept:?}");
}

/// The name of the variable that makes this program the one that is
/// killed: the file, and the write at which.
const KILLED: &str = "RAVM_HOST_KILLED_AT";
/// The seed of the log both programs replay.
const KILLED_SEED: u64 = 3;

/// Replays the log over the file and ends the process, with no word to
/// SQLite, when the store has failed at the write. If a transaction is
/// open then, it leaves a file beside the store that says so. Does
/// nothing unless the variable says so.
#[test]
fn the_process_that_is_killed() {
    let Ok(what) = std::env::var(KILLED) else {
        return;
    };
    let (path, write) = what.rsplit_once(':').expect("a file and a write");
    let log = sim::generate_durable(KILLED_SEED);
    let fuse = sim::Fuse::default();
    let store = sim::Fused::new(Box::new(open(&PathBuf::from(path))), &fuse);
    let shard = sim::shard_on(log.config, Box::new(store)).expect("activates");
    let mut replay = sim::Replay::bare(shard);
    fuse.fail_after(write.parse().expect("a number"));
    for event in sim::steps(&log) {
        replay.apply(&event);
        if replay.shard.stopped().is_some() {
            if fuse.is_open() {
                std::fs::write(format!("{path}.open"), "").expect("writes");
            }
            std::fs::write(format!("{path}.killed"), "").expect("writes");
            std::process::abort();
        }
    }
}

#[test]
fn a_process_killed_in_a_transaction_leaves_nothing_of_it_in_the_file() {
    let log = sim::generate_durable(KILLED_SEED);
    let events = sim::steps(&log);
    let config = log.config;
    let in_memory = move || sim::Replay::with_lives(config);
    let program = std::env::current_exe().expect("this program");
    let (mut killed, mut open) = (0, 0);
    for write in (0..).step_by(5) {
        let Some(memory) = sim::lose(&in_memory, &events, &[write]) else {
            break;
        };
        let path = file("killed");
        let status = Command::new(&program)
            .args([
                "--exact",
                "the_process_that_is_killed",
                "--test-threads",
                "1",
            ])
            .env(KILLED, format!("{}:{write}", path.display()))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("runs");
        // The events of the log write no more than that: the rest of
        // the writes are those of the run to rest, which is not made.
        if status.success() {
            break;
        }
        // It was killed, and did not end with a failed check: it says
        // so where no signal does.
        assert!(
            std::fs::remove_file(format!("{}.killed", path.display())).is_ok(),
            "write {write}: {status}"
        );
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(6),
            "write {write}: {status}"
        );
        assert!(
            rows_of(&path) == memory.loss.rows,
            "the process killed at write {write} left other rows"
        );
        killed += 1;
        open += u32::from(std::fs::remove_file(format!("{}.open", path.display())).is_ok());
    }
    // Most of them with writes that were not committed.
    assert!(killed > 12 && open > killed / 2, "{killed} {open}");
}
