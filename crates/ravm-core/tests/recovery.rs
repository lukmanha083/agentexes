//! A shard built again from its store (contract 06 §7, §9.3): what its
//! durable actors are after it, who is told of the actors that were
//! lost, and what happens to one whose rows cannot be read.
//!
//! The simulation ends a shard's life at many points of its seeded runs
//! and recovers it (`tests/simulation.rs`); here each rule has its case.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::vm::*;
use ravm_core::budget::{Budget, Step};
use ravm_core::interp::{Persist, Restore};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, SendError, Shard};
use ravm_core::store::{MemoryStore, Row, Store, StoreError, rows};
use ravm_format::term::{Id, Term};

const SOURCE: &str = include_str!("recovery.rasm");

fn open(store: &MemoryStore, config: Config) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
    Shard::open(SHARD, config, atoms, release, Box::new(store.clone())).expect("activates")
}

/// The next life of a shard over `store`: what was not committed is
/// lost with its memory.
fn again(store: &MemoryStore) -> Shard {
    store.lose();
    open(store, Config::default())
}

/// Runs shard slices until nothing is runnable.
fn settle(shard: &mut Shard) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..1_000_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
        if progress == Progress::Idle {
            return records;
        }
    }
    panic!("still runnable");
}

/// Spawns r:`function` from an actor of the shard, durable or not.
fn child(shard: &mut Shard, function: &str, arguments: Vec<Term>, durable: bool) -> Id {
    let options = Term::map(vec![(
        atom("durable"),
        atom(if durable { "true" } else { "false" }),
    )])
    .expect("a map");
    let module = shard.atoms().lookup("r").expect("module atom");
    let boss = shard.atoms().lookup("boss").expect("function atom");
    let boss = shard
        .spawn(
            module,
            boss,
            &[atom(function), list(arguments), options],
            Priority::Normal,
        )
        .expect("spawns");
    settle(shard)
        .iter()
        .find_map(|record| match record {
            Record::Spawned {
                pid,
                parent: Some(parent),
                ..
            } if *parent == boss => Some(*pid),
            _ => None,
        })
        .expect("a child")
}

/// How each actor of `records` ended: its reason, for an `exit` it
/// raised or a signal.
fn ends(shard: &Shard, records: &[Record]) -> Vec<(Id, Term)> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Exited { pid, exit, remains } => Some((
                *pid,
                match exit {
                    Exit::Raised { reason, .. } => remains
                        .arena()
                        .export(*reason, shard.atoms())
                        .expect("a term"),
                    Exit::Signal(reason) => reason.term().expect("a term"),
                    other => panic!("{pid:?} ended with {other:?}"),
                },
            )),
            _ => None,
        })
        .collect()
}

/// What the keeper `pid` holds: it is told to stop, and ends with it.
fn kept(shard: &mut Shard, pid: Id) -> Term {
    shard.send(pid, &atom("stop")).expect("sent");
    let records = settle(shard);
    let ends = ends(shard, &records);
    let (_, reason) = ends
        .iter()
        .find(|(ended, _)| *ended == pid)
        .expect("it ended");
    reason.clone()
}

/// The actors that had slices, in the order of the first of each.
fn first_slices(records: &[Record]) -> Vec<Id> {
    let mut order = Vec::new();
    for record in records {
        if let Record::Slice { pid, .. } = record
            && !order.contains(pid)
        {
            order.push(*pid);
        }
    }
    order
}

fn table(store: &MemoryStore, table: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    store
        .rows()
        .into_iter()
        .filter(|(name, _, _)| name == table)
        .map(|(_, key, value)| (key, value))
        .collect()
}

#[test]
fn a_durable_actor_is_as_its_last_commit_left_it() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let named = child(&mut shard, "named", vec![atom("archive")], true);
    let linked = child(&mut shard, "linked", vec![Term::Pid(keeper)], true);
    let fresh = child(&mut shard, "keeper", vec![list(vec![int(7)])], true);
    for message in ["a", "b"] {
        shard.send(keeper, &atom(message)).expect("sent");
    }
    settle(&mut shard);
    // A message that is committed and not taken; and a turn that takes
    // it and does not commit, because the store fails under it.
    shard.send(keeper, &atom("c")).expect("sent");
    assert!(shard.persist());
    let state = shard.continuation(keeper).expect("a continuation");
    let committed = store.rows();
    store.fail_after(0);
    assert_eq!(shard.run(), Progress::Stopped);
    drop(shard);

    let mut shard = again(&store);
    assert_eq!(store.rows().len(), committed.len());
    // The actors are there, and none is loaded: not by the activation,
    // and not by the recovery, before which nothing runs.
    assert!(shard.is_recovering() && shard.is_runnable());
    assert_eq!((shard.actors(), shard.in_memory()), (4, 0));
    while shard.is_recovering() {
        assert_eq!(shard.run(), Progress::More);
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
    }
    assert!(shard.take_records().is_empty());
    assert_eq!((shard.actors(), shard.in_memory()), (4, 0));
    // Each actor is there, with its mailbox, its name and its link; the
    // turn that did not commit never happened.
    assert_eq!(shard.continuation(keeper), Some(state));
    assert_eq!(shard.mailbox(keeper), Some(1));
    assert_eq!(shard.whereis("archive"), Some(named));
    let actors: Vec<_> = store
        .rows()
        .into_iter()
        .filter(|(table, _, _)| table != "meta")
        .collect();
    let before: Vec<_> = committed
        .into_iter()
        .filter(|(table, _, _)| table != "meta")
        .collect();
    assert_eq!(actors, before);
    // Only the one with a message has anything to do. The others are
    // loaded when something is for them.
    shard.trace_slices(true);
    assert_eq!(first_slices(&settle(&mut shard)), [keeper]);
    shard.trace_slices(false);
    assert_eq!(shard.in_memory(), 1);
    assert_eq!(shard.mailbox(keeper), Some(0));
    assert_eq!(kept(&mut shard, fresh), list(vec![int(7)]));
    // The link holds: the keeper ends with what it kept, and the actor
    // linked with it ends by that.
    let records = {
        shard.send(keeper, &atom("stop")).expect("sent");
        settle(&mut shard)
    };
    let reason = list(vec![atom("c"), atom("b"), atom("a")]);
    assert_eq!(
        ends(&shard, &records),
        [(keeper, reason.clone()), (linked, reason)]
    );
    assert_eq!(shard.actors(), 1);
}

#[test]
fn the_lost_volatile_actors_end_with_shard_restart() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let alone = child(&mut shard, "keeper", vec![list(vec![])], true);
    let lost = child(&mut shard, "named", vec![atom("lost")], false);
    let watcher = child(&mut shard, "watcher", vec![Term::Pid(lost)], true);
    let linked = child(&mut shard, "linked", vec![Term::Pid(lost)], true);
    // A volatile actor that monitors a durable one, and one that nothing
    // durable knows.
    let looker = child(&mut shard, "monitoring", vec![Term::Pid(alone)], false);
    let unknown = child(&mut shard, "keeper", vec![list(vec![])], false);
    assert_eq!(shard.actors(), 6);
    assert!(!table(&store, "volatile").is_empty());
    drop(shard);

    let mut shard = again(&store);
    let records = settle(&mut shard);
    let restart = atom("shard_restart");
    // In the order of their serials; and the actor linked with one of
    // them, which does not trap exits, by its signal.
    assert_eq!(
        ends(&shard, &records),
        [
            (lost, restart.clone()),
            (linked, restart.clone()),
            (looker, restart.clone())
        ]
    );
    assert_eq!(shard.actors(), 2);
    assert_eq!(shard.whereis("lost"), None);
    assert_eq!(shard.mailbox(unknown), None);
    assert_eq!(table(&store, "volatile"), []);
    // The monitor on the durable actor is gone with its holder, and
    // nobody else was told anything.
    assert_eq!(
        table(&store, "relation")
            .iter()
            .filter(|(key, _)| key.starts_with(&rows::actor(alone.serial.get())))
            .count(),
        0
    );
    assert_eq!(shard.mailbox(alone), Some(0));
    // The one that traps exits has the signal and the `'DOWN'`, as
    // messages, in the order of contract 05 §4.1.
    let messages = kept(&mut shard, watcher);
    let Term::List(list) = &messages else {
        panic!("a list");
    };
    let [down, exit] = list.elements() else {
        panic!("two messages: {messages:?}");
    };
    assert_eq!(
        *exit,
        tuple(vec![atom("EXIT"), Term::Pid(lost), restart.clone()])
    );
    let Term::Tuple(down) = down else {
        panic!("a tuple");
    };
    assert!(matches!(
        down.elements(),
        [tag, Term::Reference(_), Term::Pid(pid), reason]
            if *tag == atom("DOWN") && *pid == lost && *reason == restart
    ));
    // The next life finds nothing more to do.
    drop(shard);
    let mut shard = again(&store);
    assert!(settle(&mut shard).is_empty());
    assert_eq!(shard.actors(), 1);
}

#[test]
fn a_timeout_that_came_due_while_the_shard_was_gone_fires_when_the_time_is_told() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    shard.advance(100);
    let timed = child(&mut shard, "timed", vec![int(5_000)], true);
    let other = child(&mut shard, "timed", vec![int(9_000)], true);
    assert_eq!(shard.next_timer(), Some(5_100));
    drop(shard);

    // The time of the next life is the stored one until it is told.
    let mut shard = again(&store);
    assert_eq!(shard.now(), 100);
    assert!(settle(&mut shard).is_empty());
    assert_eq!(shard.next_timer(), Some(5_100));
    assert_eq!(shard.advance(4_000), 0);
    assert!(settle(&mut shard).is_empty());
    drop(shard);

    // Told before the recovery is finished, the timeout does not fire
    // there: the actor is among the first to run when it is.
    let mut shard = again(&store);
    assert_eq!(shard.advance(6_000), 0);
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(timed, atom("timed_out"))]);
    assert_eq!(shard.next_timer(), Some(9_100));
    drop(shard);

    // Told after it, it fires as any timeout does.
    let mut shard = again(&store);
    settle(&mut shard);
    assert_eq!(shard.advance(20_000), 1);
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(other, atom("timed_out"))]);
    assert_eq!(shard.actors(), 0);
    assert_eq!(table(&store, "due"), []);
}

#[test]
fn the_actors_with_something_to_do_run_in_a_fixed_order() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    // In the order of their serials: due late, mailed, due early, at
    // rest, mailed, and one in front of a receive for a reference.
    let late = child(&mut shard, "timed", vec![int(300)], true);
    let second = child(&mut shard, "keeper", vec![list(vec![])], true);
    let early = child(&mut shard, "timed", vec![int(200)], true);
    let rests = child(&mut shard, "keeper", vec![list(vec![])], true);
    let first = child(&mut shard, "keeper", vec![list(vec![])], true);
    let asker = child(&mut shard, "asker", vec![], true);
    // Messages that are stored and were never looked at.
    drop(shard);
    let mut shard = again(&store);
    for pid in [first, second, asker] {
        shard.send(pid, &atom("m")).expect("sent");
    }
    assert!(shard.persist());
    drop(shard);

    let mut shard = again(&store);
    shard.trace_slices(true);
    shard.advance(1_000);
    let order = first_slices(&settle(&mut shard));
    // Those that are due, by their times; then those with a message, by
    // their serials. The one at rest has no slice.
    assert_eq!(order, [early, late, second, first, asker]);
    assert_eq!(shard.actors(), 4);
    assert_eq!(shard.mailbox(rests), Some(0));
    // The message was looked at and left, for the reference it has not.
    assert_eq!(shard.mailbox(asker), Some(1));
}

#[test]
fn an_actor_whose_rows_cannot_be_read_is_set_aside() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let broken = child(&mut shard, "named", vec![atom("broken")], true);
    let linked = child(&mut shard, "linked", vec![Term::Pid(broken)], true);
    let watcher = child(&mut shard, "watcher", vec![Term::Pid(broken)], true);
    let other = child(&mut shard, "keeper", vec![list(vec![int(1)])], true);
    shard.send(broken, &atom("unread")).expect("sent");
    assert!(shard.persist());
    drop(shard);
    store.lose();
    let own = broken.serial.get();
    let row = store
        .get("actor", &rows::actor(own))
        .expect("reads")
        .expect("its row");
    let good = store
        .get("state", &rows::state(own, 0))
        .expect("reads")
        .expect("its state");
    let mut bad = good.clone();
    bad.truncate(good.len() - 1);
    let mut handle = store.clone();
    handle
        .put("state", &rows::state(own, 0), &bad)
        .expect("put");
    handle.commit().expect("commit");

    let message = table(&store, "mailbox")
        .into_iter()
        .find(|(key, _)| key.starts_with(&rows::actor(own)))
        .expect("its message");
    let mut shard = open(&store, Config::default());
    let records = settle(&mut shard);
    let corrupt = atom("state_corrupt");
    assert_eq!(
        ends(&shard, &records),
        [(broken, corrupt.clone()), (linked, corrupt.clone())]
    );
    // Its `actor` row is in `quarantine`, behind the incarnation and the
    // error, and its message behind that, under the key it had; its
    // state is where it was; the rest of it is gone.
    assert_eq!(
        table(&store, "quarantine"),
        [
            (
                rows::actor(own),
                rows::quarantine(shard.incarnation(), "state_corrupt", &row)
            ),
            message
        ]
    );
    assert_eq!(store.get("actor", &rows::actor(own)), Ok(None));
    assert_eq!(store.get("state", &rows::state(own, 0)), Ok(Some(bad)));
    let prefix = rows::actor(own);
    let of = |name: &str| {
        table(&store, name)
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .count()
    };
    assert_eq!((of("mailbox"), of("relation")), (0, 0));
    assert_eq!(store.get("name", b"broken"), Ok(None));
    assert_eq!(shard.whereis("broken"), None);
    assert_eq!(shard.actors(), 2);
    // The others are as they were, and those that knew it were told.
    assert_eq!(kept(&mut shard, other), list(vec![int(1)]));
    let told = kept(&mut shard, watcher);
    assert!(matches!(&told, Term::List(told) if told.elements().len() == 2));
    // A message of it that were still in `mailbox` would be held against
    // the shard, as a row of nobody.
    assert_eq!(shard.check_stored(), Ok(()));
    let (key, value) = &table(&store, "quarantine")[1];
    handle.put("mailbox", key, value).expect("put");
    handle.commit().expect("commit");
    assert!(shard.check_stored().is_err());
    handle.delete("mailbox", key).expect("delete");
    handle.commit().expect("commit");
    assert_eq!(shard.check_stored(), Ok(()));
    // The rows that are left are nobody's in the lives that follow.
    drop(shard);
    let mut shard = again(&store);
    assert!(settle(&mut shard).is_empty());
    assert_eq!(shard.actors(), 0);
    assert_eq!(table(&store, "quarantine").len(), 2);
}

#[test]
fn an_actor_that_no_longer_fits_its_memory_ends_with_system_limit() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let big: Vec<Term> = (0..200).map(int).collect();
    let keeper = child(&mut shard, "keeper", vec![list(big)], true);
    let small = child(&mut shard, "keeper", vec![list(vec![])], true);
    drop(shard);
    store.lose();
    let config = Config {
        actor_words: 64,
        ..Config::default()
    };
    let mut shard = open(&store, config);
    // It is found when it is loaded, which is when it is needed (§9.3).
    assert!(settle(&mut shard).is_empty());
    assert_eq!(table(&store, "quarantine"), []);
    assert_eq!(shard.send(keeper, &atom("m")), Err(SendError::NoActor));
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(keeper, atom("system_limit"))]);
    assert_eq!(shard.mailbox(small), Some(0));
    assert_eq!(table(&store, "quarantine").len(), 1);
}

#[test]
fn an_input_during_a_recovery_is_only_stored() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keepers: Vec<Id> = (0..6)
        .map(|_| child(&mut shard, "keeper", vec![list(vec![])], true))
        .collect();
    let named = child(&mut shard, "named", vec![atom("last")], true);
    let waits = child(&mut shard, "timed", vec![int(50)], true);
    // Lost actors, so that the recovery has pieces.
    for _ in 0..4 {
        let lost = child(&mut shard, "keeper", vec![list(vec![])], false);
        child(&mut shard, "watcher", vec![Term::Pid(lost)], true);
    }
    drop(shard);
    store.lose();
    // One lost actor is ended by each run, at most.
    let config = Config {
        shard_slice: 1,
        ..Config::default()
    };
    let mut shard = open(&store, config);
    shard.trace_slices(true);
    assert_eq!(shard.run(), Progress::More);
    assert!(shard.is_recovering());
    // A name is found though its actor is not loaded.
    assert_eq!(shard.whereis("last"), Some(named));
    let loaded = shard.in_memory();
    // A message for an actor that is not loaded, a kill, and a time at
    // which a timeout is due: the message is in its mailbox, the actor
    // is gone, and nothing has run or fired.
    shard.send(keepers[4], &atom("early")).expect("sent");
    assert_eq!(shard.in_memory(), loaded + 1);
    assert!(shard.kill(keepers[5]));
    assert_eq!(shard.advance(1_000), 0);
    assert!(shard.is_recovering());
    assert_eq!(shard.mailbox(keepers[4]), Some(1));
    shard.check_stored().expect("is what the store holds");
    let records = settle(&mut shard);
    // The one that was killed is gone, and the one that was due has
    // timed out.
    assert_eq!(shard.mailbox(keepers[5]), None);
    assert_eq!(shard.actors(), 10);
    assert_eq!(first_slices(&records)[..2], [waits, keepers[4]]);
    assert_eq!(kept(&mut shard, keepers[4]), list(vec![atom("early")]));
}

#[test]
fn a_recovery_does_not_hold_all_it_tells() {
    // Forty lost actors, each watched by a durable one of its own.
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let watchers: Vec<Id> = (0..40)
        .map(|_| {
            let lost = child(&mut shard, "keeper", vec![list(vec![])], false);
            child(&mut shard, "watcher", vec![Term::Pid(lost)], true)
        })
        .collect();
    drop(shard);
    store.lose();
    // What a recovery leaves that keeps them all in memory.
    let whole = store.copy();
    let mut shard = open(&whole, Config::default());
    let told = settle(&mut shard);
    assert_eq!(shard.actors(), 40);
    // One that keeps four, in runs that end several lost actors each.
    let config = Config {
        shard_slice: 100,
        max_loaded: 4,
        ..Config::default()
    };
    // Four that may not be dropped, since each is to collect, do not
    // keep the others in memory: they are the first by their serials.
    let hindered = store.copy();
    let mut shard = open(&hindered, config);
    for watcher in &watchers[..4] {
        assert!(shard.request_collection(*watcher));
    }
    let mut most = 0;
    while shard.is_recovering() {
        shard.run();
        shard.check().expect("agrees with itself");
        most = most.max(shard.in_memory());
    }
    assert!(most <= 6, "{most} in memory");
    drop(shard);
    let mut shard = open(&store, config);
    let mut most = 0;
    let mut records = Vec::new();
    while shard.is_recovering() {
        shard.run();
        records.extend(shard.take_records());
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
        most = most.max(shard.in_memory());
    }
    assert!(most <= 6, "{most} in memory");
    // Each is told all the same, and is what it is when none is dropped.
    records.extend(settle(&mut shard));
    assert_eq!(shard.actors(), 40);
    let exits = |records: &[Record]| {
        records
            .iter()
            .filter(|record| matches!(record, Record::Exited { .. }))
            .count()
    };
    assert_eq!(exits(&records), exits(&told));
    let mut other = open(&whole, Config::default());
    for watcher in watchers {
        assert_eq!(kept(&mut shard, watcher), kept(&mut other, watcher));
    }
}

#[test]
fn those_that_one_exit_tells_need_not_be_in_memory_together() {
    // One lost actor that forty durable ones link with and monitor.
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let lost = child(&mut shard, "keeper", vec![list(vec![])], false);
    let watchers: Vec<Id> = (0..40)
        .map(|_| child(&mut shard, "watcher", vec![Term::Pid(lost)], true))
        .collect();
    drop(shard);
    store.lose();
    // What a recovery leaves that keeps them all in memory.
    let whole = store.copy();
    let mut other = open(&whole, Config::default());
    settle(&mut other);
    // One that keeps four, a piece of the telling in each run.
    let config = Config {
        shard_slice: 1,
        max_loaded: 4,
        ..Config::default()
    };
    let mut shard = open(&store, config);
    let mut most = 0;
    while shard.is_recovering() {
        shard.run();
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
        most = most.max(shard.in_memory());
    }
    assert!(most <= 6, "{most} in memory");
    settle(&mut shard);
    assert_eq!(shard.actors(), 40);
    for watcher in &watchers {
        assert_eq!(kept(&mut shard, *watcher), kept(&mut other, *watcher));
    }
    // And in a shard that runs: an actor that many monitor is killed,
    // whose notice none of them takes. One that was told and waits is
    // dropped before the next is loaded.
    let store = MemoryStore::new();
    let mut shard = open(&store, config);
    let target = child(&mut shard, "keeper", vec![list(vec![])], true);
    for _ in 0..40 {
        child(&mut shard, "holder", vec![Term::Pid(target)], true);
    }
    settle(&mut shard);
    assert!(shard.in_memory() <= 4);
    assert!(shard.kill(target));
    let mut most = 0;
    while !shard.is_settled() {
        shard.run();
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
        most = most.max(shard.in_memory());
    }
    assert!(most <= 6, "{most} in memory");
    assert_eq!(shard.actors(), 40);
    // In one run that tells them all it is no other: each is dropped
    // when it has been told, and loaded again for its notice.
    let config = Config {
        max_loaded: 4,
        ..Config::default()
    };
    let store = MemoryStore::new();
    let mut shard = open(&store, config);
    let target = child(&mut shard, "keeper", vec![list(vec![])], true);
    for _ in 0..40 {
        child(&mut shard, "holder", vec![Term::Pid(target)], true);
    }
    settle(&mut shard);
    let before = shard.moved();
    assert!(shard.kill(target));
    shard.run();
    assert!(shard.is_settled());
    let after = shard.moved();
    assert!(after.1 - before.1 >= 70, "{before:?} {after:?}");
    assert!(shard.in_memory() <= 4);
}

#[test]
fn a_recovery_that_fails_begins_again() {
    // A world with lost actors, so that the recovery writes.
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let mut durable = Vec::new();
    for _ in 0..4 {
        let lost = child(&mut shard, "keeper", vec![list(vec![])], false);
        durable.push(child(&mut shard, "watcher", vec![Term::Pid(lost)], true));
        durable.push(child(&mut shard, "linked", vec![Term::Pid(lost)], true));
    }
    drop(shard);
    store.lose();
    // What an undisturbed recovery leaves.
    let whole = store.copy();
    let mut shard = open(&whole, Config::default());
    settle(&mut shard);
    let rest = |store: &MemoryStore| {
        let mut rows = store.rows();
        rows.retain(|(table, _, _)| table != "meta");
        rows
    };
    let expected = rest(&whole);
    assert_eq!(shard.actors(), 4);
    // One slice of work at a time, so that a recovery is cut between two
    // lost actors too; and the store fails at each of its writes.
    let config = Config {
        shard_slice: 1,
        ..Config::default()
    };
    let mut failed = 0;
    for fails in 0..200 {
        let store = store.copy();
        let mut lives = 0;
        loop {
            let mut shard = open(&store, config);
            if lives == 0 {
                // Past the writes of this activation.
                store.fail_after(fails);
            }
            lives += 1;
            while shard.run() == Progress::More {
                shard.check_stored().expect("is what the store holds");
            }
            if shard.stopped() == Some(StoreError::Failed) {
                failed += 1;
                drop(shard);
                store.lose();
                continue;
            }
            break;
        }
        assert_eq!(rest(&store), expected, "the write {fails} failed");
        if lives == 1 {
            break;
        }
    }
    assert!(failed > 10, "{failed}");
}

/// Puts rows in a store that no shard has open, or deletes them.
fn damage(store: &MemoryStore, puts: &[(&str, Vec<u8>, Vec<u8>)], deletes: &[(&str, Vec<u8>)]) {
    let mut handle = store.clone();
    for (table, key, value) in puts {
        handle.put(table, key, value).expect("put");
    }
    for (table, key) in deletes {
        handle.delete(table, key).expect("delete");
    }
    handle.commit().expect("commit");
}

/// Runs shard slices until nothing is runnable, over a store that does
/// not hold what the shard says: nothing is held against it.
fn rest(shard: &mut Shard) -> Vec<Record> {
    let mut records = shard.take_records();
    for _ in 0..1_000_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        if progress == Progress::Idle {
            return records;
        }
    }
    panic!("still runnable");
}

#[test]
fn rows_that_say_what_no_other_row_does_harm_nobody_else() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![int(1)])], true);
    let lost = child(&mut shard, "keeper", vec![list(vec![])], false);
    let watcher = child(&mut shard, "watcher", vec![Term::Pid(lost)], true);
    let late = child(&mut shard, "keeper", vec![list(vec![])], true);
    shard.send(late, &atom("m")).expect("sent");
    assert!(shard.persist());
    let next = shard.next_serials()[0];
    drop(shard);
    store.lose();
    let own = |pid: Id| pid.serial.get();
    let never = Id::new(SHARD, 2_000).expect("an id");
    let nobody = Id::new(SHARD, 3_000).expect("an id");
    let beyond = 1 << 40;
    let row = |pid: Id| {
        store
            .get("actor", &rows::actor(own(pid)))
            .expect("reads")
            .expect("its row")
    };
    let state = |pid: Id| {
        store
            .get("state", &rows::state(own(pid), 0))
            .expect("reads")
            .expect("its state")
    };
    let message = store
        .next("mailbox", &rows::actor(own(late)))
        .expect("reads")
        .expect("a message");
    damage(
        &store,
        &[
            // Rows of an actor that never was: it says it was linked
            // with the keeper, which has no such link; and with nobody.
            ("volatile", rows::link(own(never), keeper), vec![]),
            ("volatile", rows::link(own(never), nobody), vec![]),
            // No actor's row.
            ("volatile", vec![9], vec![]),
            // An actor with a serial that this life may still issue.
            ("actor", rows::actor(beyond), row(keeper)),
            ("state", rows::state(beyond, 0), state(keeper)),
            ("mailbox", rows::mailbox(beyond, 0), message.1.clone()),
            // A time at which nobody is due.
            ("due", rows::due(77, own(keeper)), vec![]),
            ("due", rows::due(78, own(nobody)), vec![]),
            // A message that the shard has not counted.
            (
                "mailbox",
                rows::mailbox(own(late), u64::MAX - 1),
                message.1.clone(),
            ),
        ],
        &[],
    );
    assert!(beyond >= next);

    let mut shard = open(&store, Config::default());
    // Under a serial that may still be issued nothing is kept, from the
    // activation on: that actor never was.
    let under = |table: &str| store.next(table, &rows::actor(beyond)).expect("reads");
    assert_eq!(
        (under("actor"), under("state"), under("mailbox")),
        (None, None, None)
    );
    let records = rest(&mut shard);
    let (restart, corrupt) = (atom("shard_restart"), atom("state_corrupt"));
    // The actors with rows in `volatile` exit, in the order of their
    // serials; then the one with a message is loaded for its slice, and
    // its rows cannot be read.
    assert_eq!(
        ends(&shard, &records),
        [(lost, restart.clone()), (never, restart), (late, corrupt)]
    );
    // The keeper was told nothing, and the watcher of what it knew.
    assert_eq!(shard.actors(), 2);
    assert_eq!(shard.mailbox(keeper), Some(0));
    assert_eq!(table(&store, "volatile"), []);
    // One actor, and its messages with it: the next recovery finds none
    // of them in `mailbox`.
    let aside = table(&store, "quarantine");
    assert_eq!(aside.iter().filter(|(key, _)| key.len() == 8).count(), 1);
    assert!(aside.len() > 1);
    let late = rows::actor(late.serial.get());
    assert!(
        table(&store, "mailbox")
            .iter()
            .all(|(key, _)| !key.starts_with(&late))
    );
    // A time at which nobody is due goes when it comes.
    assert_eq!(table(&store, "due").len(), 2);
    assert!(shard.next_timer().is_some());
    assert_eq!(shard.advance(100), 0);
    assert_eq!(table(&store, "due"), []);
    assert_eq!(shard.next_timer(), None);
    // Now the store holds what the shard says, and the others are as
    // they were.
    assert!(settle(&mut shard).is_empty());
    assert_eq!(kept(&mut shard, keeper), list(vec![int(1)]));
    let told = kept(&mut shard, watcher);
    assert!(matches!(&told, Term::List(told) if told.elements().len() == 2));
    // A new actor does not get the serial of the one that was beyond.
    let new = child(&mut shard, "keeper", vec![list(vec![])], true);
    assert!(own(new) < beyond);
}

#[test]
fn a_name_that_the_registry_gives_another_is_found_when_its_actor_is_loaded() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let named = child(&mut shard, "named", vec![atom("mine")], true);
    assert!(shard.persist());
    drop(shard);
    store.lose();
    damage(
        &store,
        &[("name", b"mine".to_vec(), rows::number(keeper.serial.get()))],
        &[],
    );
    let mut shard = open(&store, Config::default());
    // Nothing needs it, and nothing is found.
    assert!(rest(&mut shard).is_empty());
    assert_eq!(shard.send(named, &atom("m")), Err(SendError::NoActor));
    let records = rest(&mut shard);
    assert_eq!(ends(&shard, &records), [(named, atom("state_corrupt"))]);
    assert_eq!(shard.mailbox(keeper), Some(0));
}

#[test]
fn a_count_of_actors_where_none_is_stored_is_put_right() {
    let store = MemoryStore::new();
    drop(open(&store, Config::default()));
    damage(
        &store,
        &[("meta", b"clock".to_vec(), rows::clock((5, 9, 3)))],
        &[],
    );
    let config = Config {
        max_actors: 4,
        ..Config::default()
    };
    let mut shard = open(&store, config);
    assert!(!shard.is_recovering());
    assert_eq!(shard.actors(), 0);
    // Every place is free.
    for _ in 0..2 {
        child(&mut shard, "keeper", vec![list(vec![])], true);
    }
    assert_eq!(shard.actors(), 2);
    assert_eq!(
        store.get("meta", b"clock"),
        Ok(Some(rows::clock((5, 9, 2))))
    );
}

#[test]
fn a_row_too_large_to_set_aside_whole_is_cut() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    drop(shard);
    store.lose();
    let huge = vec![0xee; ravm_core::store::MAX_VALUE_BYTES];
    damage(
        &store,
        &[("actor", rows::actor(keeper.serial.get()), huge.clone())],
        &[],
    );
    let mut shard = open(&store, Config::default());
    assert_eq!(shard.send(keeper, &atom("m")), Err(SendError::NoActor));
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(keeper, atom("state_corrupt"))]);
    assert_eq!(shard.stopped(), None);
    let aside = table(&store, "quarantine");
    assert_eq!(
        aside[0].1,
        rows::quarantine(shard.incarnation(), "state_corrupt", &huge)
    );
    assert!(aside[0].1.len() < huge.len());
}

#[test]
fn rows_under_a_serial_of_this_life_are_not_those_of_its_actor() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![int(1)])], true);
    let waiting = child(&mut shard, "timed", vec![int(50)], true);
    shard.send(keeper, &atom("m")).expect("sent");
    assert!(shard.persist());
    drop(shard);
    store.lose();
    let get = |table: &str, key: Vec<u8>| store.get(table, &key).expect("reads").expect("a row");
    // The next life begins at the bound: its first serial is that of
    // the actor that starts the child, the second the child's.
    let [bound] = rows::numbers(&get("meta", b"pids".to_vec())).expect("a number");
    let bound = bound + 1;
    let own = keeper.serial.get();
    let message = store
        .next("mailbox", &rows::actor(own))
        .expect("reads")
        .expect("a message");
    let there = Id::new(SHARD, bound).expect("an id");
    let due = table(&store, "due");
    damage(
        &store,
        &[
            // An actor that never was, where this life begins; and what
            // an actor of before says of it.
            ("actor", rows::actor(bound), get("actor", rows::actor(own))),
            (
                "state",
                rows::state(bound, 0),
                get("state", rows::state(own, 0)),
            ),
            ("mailbox", rows::mailbox(bound, 0), message.1.clone()),
            ("relation", rows::link(bound, keeper), vec![]),
        ],
        &[],
    );

    let mut shard = open(&store, Config::default());
    // An actor that begins before the recovery has run gets that serial.
    let new = child(&mut shard, "keeper", vec![list(vec![])], true);
    assert_eq!(new, there);
    let records = settle(&mut shard);
    // Nobody ended, and the new actor has nothing of the rows.
    assert_eq!(ends(&shard, &records), []);
    assert_eq!(shard.mailbox(new), Some(0));
    assert_eq!(table(&store, "quarantine"), []);
    assert_eq!(table(&store, "relation"), []);
    assert_eq!(table(&store, "due"), due);
    assert_eq!(shard.mailbox(waiting), Some(0));
    assert_eq!(kept(&mut shard, new), list(vec![]));
    assert_eq!(kept(&mut shard, keeper), list(vec![atom("m"), int(1)]));
}

#[test]
fn a_message_stamped_before_its_key_is_corrupt() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    assert!(shard.persist());
    drop(shard);
    store.lose();
    // A message with a Reference of this shard as its key, stamped at
    // the Reference itself.
    let reference = Id::new(SHARD, 5).expect("an id");
    let term = tuple(vec![atom("answer"), Term::Reference(reference)]);
    let mut value = rows::mailbox_head(5, Some(reference));
    value.extend_from_slice(
        &ravm_format::rtf::encode_document(&term, ravm_format::rtf::Context::Storage, usize::MAX)
            .expect("a document"),
    );
    damage(
        &store,
        &[("mailbox", rows::mailbox(keeper.serial.get(), 0), value)],
        &[],
    );
    let mut shard = open(&store, Config::default());
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(keeper, atom("state_corrupt"))]);
}

#[test]
fn a_count_of_turns_that_cannot_go_up_is_corrupt() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    assert!(shard.persist());
    // Its continuation, as it is, but for the count of its turns.
    let key = rows::state(keeper.serial.get(), 0);
    let state = store.get("state", &key).expect("reads").expect("its state");
    let mut budget = Budget::new(u64::MAX);
    let Ok(Step::Done(restored)) = Restore::new(SHARD, Config::default().actor_words).run(
        &state,
        shard.release(),
        shard.atoms(),
        &mut budget,
    ) else {
        panic!("its state is read");
    };
    let Ok(Step::Done(last)) = Persist::new(u64::MAX, usize::MAX).run(
        &restored.process,
        shard.release(),
        shard.atoms(),
        &mut budget,
    ) else {
        panic!("it is written");
    };
    drop(shard);
    store.lose();
    damage(&store, &[("state", key, last)], &[]);
    let mut shard = open(&store, Config::default());
    assert_eq!(shard.send(keeper, &atom("m")), Err(SendError::NoActor));
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(keeper, atom("state_corrupt"))]);
}

#[test]
fn rows_under_a_serial_of_this_life_go_when_no_actor_is_stored() {
    let store = MemoryStore::new();
    drop(open(&store, Config::default()));
    let bound = store.get("meta", b"pids").expect("reads").expect("a bound");
    let [bound] = rows::numbers(&bound).expect("a number");
    let there = Id::new(SHARD, bound).expect("an id");
    damage(
        &store,
        &[
            ("mailbox", rows::mailbox(bound, 0), vec![1, 2, 3]),
            ("relation", rows::link(bound, there), vec![]),
        ],
        &[],
    );
    let shard = open(&store, Config::default());
    assert!(!shard.is_recovering());
    assert_eq!(table(&store, "mailbox"), []);
    assert_eq!(table(&store, "relation"), []);
}

/// A store that counts what is read from it: the reads, and the bytes
/// of the rows they gave; and the reads of the tables that hold what an
/// actor is, `actor` and `state`.
#[derive(Debug)]
struct Read {
    store: MemoryStore,
    read: Rc<Cell<(u64, usize)>>,
    actors: Rc<Cell<(u64, u64)>>,
}

impl Read {
    fn count(&self, table: &str, bytes: usize) {
        let (reads, read) = self.read.get();
        self.read.set((reads + 1, read + bytes));
        let (actor, state) = self.actors.get();
        self.actors.set((
            actor + u64::from(table == "actor"),
            state + u64::from(table == "state"),
        ));
    }

    fn found(
        &self,
        table: &str,
        row: Result<Option<Row>, StoreError>,
    ) -> Result<Option<Row>, StoreError> {
        self.count(
            table,
            row.as_ref()
                .ok()
                .and_then(Option::as_ref)
                .map_or(0, |(key, value)| key.len() + value.len()),
        );
        row
    }
}

impl Store for Read {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        let value = self.store.get(table, key);
        self.count(
            table,
            value
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .map_or(0, Vec::len),
        );
        value
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.store.put(table, key, value)
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.store.delete(table, key)
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.store.delete_range(table, from, to)
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.found(table, self.store.next(table, from))
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.found(table, self.store.prev(table, before))
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        self.store.commit()
    }
}

/// What the issue of a lazy recovery asks: a shard recovers whatever
/// the number of its actors that have nothing to do, because it reads
/// nothing of them.
#[test]
fn what_a_recovery_reads_does_not_grow_with_the_actors_that_wait() {
    // A world with `idle` actors that wait, some of them with a name or
    // a timeout that is not due; and always the same that have
    // something to do: two with a message, one that is due, and a lost
    // actor that a durable one watches.
    let world = |idle: usize| {
        let store = MemoryStore::new();
        let mut shard = open(&store, Config::default());
        let mailed: Vec<Id> = (0..2)
            .map(|_| child(&mut shard, "keeper", vec![list(vec![])], true))
            .collect();
        let due = child(&mut shard, "timed", vec![int(50)], true);
        let lost = child(&mut shard, "keeper", vec![list(vec![])], false);
        let watcher = child(&mut shard, "watcher", vec![Term::Pid(lost)], true);
        for at in 0..idle {
            match at % 3 {
                0 => child(&mut shard, "keeper", vec![list(vec![int(7)])], true),
                1 => child(&mut shard, "timed", vec![int(1_000_000)], true),
                _ => {
                    let name = format!("idle_{at}");
                    shard.atoms_mut().intern(&name).expect("an atom");
                    child(&mut shard, "named", vec![atom(&name)], true)
                }
            };
        }
        settle(&mut shard);
        for pid in &mailed {
            shard.send(*pid, &atom("m")).expect("sent");
        }
        assert!(shard.persist());
        drop(shard);
        store.lose();
        (store, mailed, due, watcher)
    };
    let recover = |idle: usize| {
        let (store, mailed, due, watcher) = world(idle);
        let read = Rc::new(Cell::new((0, 0)));
        let actors = Rc::new(Cell::new((0, 0)));
        let counted = Read {
            store: store.clone(),
            read: Rc::clone(&read),
            actors: Rc::clone(&actors),
        };
        let Vm { atoms, release } = vm(&[SOURCE]);
        let mut shard = Shard::open(SHARD, Config::default(), atoms, release, Box::new(counted))
            .expect("activates");
        assert_eq!((shard.actors(), shard.in_memory()), (idle + 4, 0));
        let activated = read.get();
        // Of the tables that hold what an actor is, an activation asks
        // only whether each has a row (06 §7.1), however many there are.
        assert_eq!(actors.get(), (3, 2), "{idle} that wait");
        // The recovery, to its end: the lost actor is ended, and those
        // with something to do are in their queues. The time is told
        // first, as a host does.
        shard.advance(100);
        while shard.is_recovering() {
            assert_eq!(shard.run(), Progress::More);
        }
        let recovered = read.get();
        // What the recovery read, without the activation.
        let recovery = (recovered.0 - activated.0, recovered.1 - activated.1);
        // Only the one that was told of the lost actor is in memory.
        assert_eq!(shard.in_memory(), 1);
        shard.trace_slices(true);
        // Not `settle`, which reads the whole store to hold it against
        // the shard.
        let records = rest(&mut shard);
        let ran = read.get();
        shard.check_stored().expect("is what the store holds");
        // Then they run, in the order of contract 06 §7.3, and nobody
        // else is loaded for it.
        assert_eq!(first_slices(&records), [due, mailed[0], mailed[1], watcher]);
        assert_eq!(shard.in_memory(), 3);
        assert_eq!(shard.actors(), idle + 3);
        // And what the run after it read.
        let ran = (ran.0 - recovered.0, ran.1 - recovered.1);
        (activated.0, recovery, ran)
    };
    let (few_activated, few, few_run) = recover(3);
    let (many_activated, many, many_run) = recover(300);
    // The activation reads the atoms, of which there are more: one row
    // for each name. The recovery, and the run after it, read the same
    // rows of the same sizes.
    assert_eq!(few_activated + 99, many_activated);
    assert_eq!(few, many);
    assert_eq!(few_run, many_run);
    assert!(few.0 > 0 && few_run.0 > 0, "{few:?} {few_run:?}");
}
