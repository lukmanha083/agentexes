//! What a shard counts of its actors' memory, and what it holds against
//! its budget (specification §7.6): the count itself, the room a spawn
//! and a message need, and the actors that are dropped from memory when
//! the budget is nearly spent (contract 06 §8.1).
//!
//! The simulation compares the count between runs that keep different
//! actors in memory (`tests/simulation.rs`); here it is held to figures.

mod common;

use common::vm::*;
use ravm_core::shard::{Config, Priority, Progress, SendError, Shard, SpawnError};
use ravm_core::store::MemoryStore;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::{Id, Term};

const SOURCE: &str = include_str!("recovery.rasm");

/// A shard with `bytes` for its actors. Nothing but that budget has an
/// actor dropped from memory.
fn config(bytes: usize) -> Config {
    Config {
        shard_bytes: bytes,
        max_loaded: usize::MAX,
        passivate_after: u64::MAX,
        ..Config::default()
    }
}

fn without_store(bytes: usize) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
    Shard::new(SHARD, config(bytes), atoms, release)
}

fn over(store: &MemoryStore, bytes: usize) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
    Shard::open(
        SHARD,
        config(bytes),
        atoms,
        release,
        Box::new(store.clone()),
    )
    .expect("activates")
}

/// Runs shard slices until nothing is runnable.
fn settle(shard: &mut Shard) {
    for _ in 0..1_000_000 {
        let progress = shard.run();
        shard.take_records();
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
        if progress == Progress::Idle {
            return;
        }
    }
    panic!("still runnable");
}

/// Starts a keeper of `kept` from outside, durable or not.
fn keeper(shard: &mut Shard, kept: &Term, durable: bool) -> Result<Id, SpawnError> {
    let module = shard.atoms().lookup("r").expect("module atom");
    let function = shard.atoms().lookup("keeper").expect("function atom");
    shard.spawn_durable(
        module,
        function,
        core::slice::from_ref(kept),
        Priority::Normal,
        durable,
    )
}

/// What `message` counts in a mailbox: its document without the version
/// byte (contract 02 §6.1).
fn size(message: &Term) -> u64 {
    let document = encode_document(message, Context::Storage, usize::MAX).expect("a document");
    document.len() as u64 - 1
}

#[test]
fn a_message_counts_what_it_encodes_to() {
    let mut shard = without_store(usize::MAX);
    assert_eq!(shard.memory(), (0, 0));
    let pid = keeper(&mut shard, &list(vec![]), false).expect("spawns");
    settle(&mut shard);
    // A volatile actor counts in both figures, with all it holds.
    let waiting = shard.memory();
    assert!(waiting.0 > 8, "{waiting:?}");
    assert_eq!(waiting.0, waiting.1);
    let message = binary(&[7; 100]);
    shard.send(pid, &message).expect("sent");
    let sent = shard.memory();
    assert_eq!(sent.0 - waiting.0, size(&message));
    assert_eq!(sent.0, sent.1);
    // What it keeps of the message is words of its own.
    settle(&mut shard);
    let kept = shard.memory();
    assert!(kept.0 > waiting.0, "{kept:?}");
    assert_eq!(kept.0 % 8, 0);
    assert_eq!(kept.0, kept.1);
    // Nothing is counted of an actor that is gone.
    shard.send(pid, &atom("stop")).expect("sent");
    settle(&mut shard);
    assert_eq!(shard.memory(), (0, 0));
}

#[test]
fn a_durable_actor_that_is_as_its_rows_have_it_is_not_held_against_the_budget() {
    // One reduction in a slice, so that a turn can be looked at.
    let store = MemoryStore::new();
    let Vm { atoms, release } = vm(&[SOURCE]);
    let slow = Config {
        actor_slice: 1,
        shard_slice: 1,
        ..config(usize::MAX)
    };
    let mut shard =
        Shard::open(SHARD, slow, atoms, release, Box::new(store.clone())).expect("activates");
    let pid = keeper(&mut shard, &list(vec![int(1)]), true).expect("spawns");
    settle(&mut shard);
    // It waits, and its continuation is stored: it could be dropped.
    let (pinned, held) = shard.memory();
    assert_eq!(pinned, 0);
    assert!(held > 8, "{held}");
    // So it could with a message that it has not taken, which is stored
    // too.
    let message = binary(&[7; 100]);
    shard.send(pid, &message).expect("sent");
    assert_eq!(shard.memory(), (0, held + size(&message)));
    // In its turn it is not as its rows have it, and all of it is held
    // against the budget.
    let mut most = 0;
    while shard.run() == Progress::More {
        let (pinned, held) = shard.memory();
        assert!(pinned == 0 || pinned == held, "{pinned} of {held}");
        most = most.max(pinned);
    }
    assert!(most > held, "{most}");
    assert_eq!(shard.memory().0, 0);
}

#[test]
fn a_message_from_outside_needs_room_in_the_budget() {
    let message = binary(&[7; 100]);
    // What the shard holds with one keeper that waits.
    let held = {
        let mut shard = without_store(usize::MAX);
        keeper(&mut shard, &list(vec![]), false).expect("spawns");
        settle(&mut shard);
        shard.memory().0
    };
    let room = usize::try_from(held + size(&message)).expect("a size");
    // With exactly the room it arrives, and with a byte less it does not.
    for (bytes, sent) in [(room, Ok(())), (room - 1, Err(SendError::SystemLimit))] {
        let mut shard = without_store(bytes);
        let pid = keeper(&mut shard, &list(vec![]), false).expect("spawns");
        settle(&mut shard);
        assert_eq!(shard.memory().0, held);
        assert_eq!(shard.send(pid, &message), sent, "{bytes} bytes");
        assert_eq!(shard.mailbox(pid), Some(usize::from(sent.is_ok())));
    }
}

#[test]
fn an_actor_from_outside_needs_room_in_the_budget() {
    let kept = list((0..50).map(int).collect());
    for durable in [false, true] {
        // What the shard holds of one that has not run yet: with a store,
        // of a durable one, its words and its continuation.
        let open = |bytes: usize| match durable {
            true => over(&MemoryStore::new(), bytes),
            false => without_store(bytes),
        };
        let held = {
            let mut shard = open(usize::MAX);
            keeper(&mut shard, &kept, durable).expect("spawns");
            shard.memory().1
        };
        let state = {
            // Without a store the continuation is held in memory, and
            // counted: what it is in bytes.
            let mut shard = without_store(usize::MAX);
            keeper(&mut shard, &kept, durable).expect("spawns");
            shard.memory().1 - held
        };
        assert_eq!(state == 0, !durable);
        let room = usize::try_from(held + state).expect("a size");
        for (bytes, spawned) in [(room, true), (room - 1, false)] {
            let mut shard = open(bytes);
            let pid = keeper(&mut shard, &kept, durable);
            assert_eq!(pid.is_ok(), spawned, "{bytes} bytes, durable: {durable}");
            if !spawned {
                assert_eq!(pid, Err(SpawnError::SystemLimit));
                assert_eq!((shard.actors(), shard.memory()), (0, (0, 0)));
            }
        }
    }
}

#[test]
fn the_actors_that_wait_are_dropped_when_the_budget_is_nearly_spent() {
    const ACTORS: usize = 8;
    let kept = list((0..50).map(int).collect());
    let run = |bytes: usize| {
        let store = MemoryStore::new();
        let mut shard = over(&store, bytes);
        for _ in 0..ACTORS {
            keeper(&mut shard, &kept, true).expect("spawns");
        }
        settle(&mut shard);
        assert_eq!(shard.actors(), ACTORS);
        (shard.in_memory(), shard.memory().1)
    };
    // What they hold together when all are in memory.
    let (loaded, held) = run(usize::MAX);
    assert_eq!(loaded, ACTORS);
    // The budget of which that is seven eighths, and not more.
    let held = usize::try_from(held).expect("a size");
    let bytes = 8 * (held / 7) + held % 7;
    assert_eq!(bytes - bytes / 8, held);
    assert_eq!(run(bytes), (ACTORS, held as u64));
    // With less, those that have waited longest are dropped until it is
    // not past that.
    let (loaded, left) = run(bytes - 8);
    assert!(0 < loaded && loaded < ACTORS, "{loaded}");
    assert!(left <= (bytes - 8 - (bytes - 8) / 8) as u64, "{left}");
}
