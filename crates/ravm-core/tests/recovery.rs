//! A shard built again from its store (contract 06 §7, §9.3): what its
//! durable actors are after it, who is told of the actors that were
//! lost, and what happens to one whose rows cannot be read.
//!
//! The simulation ends a shard's life at many points of its seeded runs
//! and recovers it (`tests/simulation.rs`); here each rule has its case.

mod common;

use common::vm::*;
use ravm_core::budget::{Budget, Step};
use ravm_core::interp::{Persist, Restore};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_core::store::{MemoryStore, Store, StoreError, rows};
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
    // Nothing is loaded by the activation, and nothing runs before the
    // recovery is finished.
    assert!(shard.is_recovering() && shard.is_runnable());
    assert_eq!(shard.actors(), 0);
    while shard.is_recovering() {
        assert_eq!(shard.run(), Progress::More);
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
    }
    assert!(shard.take_records().is_empty());
    // Each actor is there, with its mailbox, its name and its link; the
    // turn that did not commit never happened.
    assert_eq!(shard.actors(), 4);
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
    settle(&mut shard);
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

    let mut shard = open(&store, Config::default());
    let records = settle(&mut shard);
    let corrupt = atom("state_corrupt");
    assert_eq!(
        ends(&shard, &records),
        [(broken, corrupt.clone()), (linked, corrupt.clone())]
    );
    // Its `actor` row is in `quarantine`, behind the incarnation and the
    // error; its state and its message are where they were; the rest of
    // it is gone.
    assert_eq!(
        table(&store, "quarantine"),
        [(
            rows::actor(own),
            rows::quarantine(shard.incarnation(), "state_corrupt", &row)
        )]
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
    assert_eq!((of("mailbox"), of("relation")), (1, 0));
    assert_eq!(store.get("name", b"broken"), Ok(None));
    assert_eq!(shard.whereis("broken"), None);
    assert_eq!(shard.actors(), 2);
    // The others are as they were, and those that knew it were told.
    assert_eq!(kept(&mut shard, other), list(vec![int(1)]));
    let told = kept(&mut shard, watcher);
    assert!(matches!(&told, Term::List(told) if told.elements().len() == 2));
    // The rows that are left are nobody's in the lives that follow.
    drop(shard);
    let mut shard = again(&store);
    assert!(settle(&mut shard).is_empty());
    assert_eq!(shard.actors(), 0);
    assert_eq!(table(&store, "quarantine").len(), 1);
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
    drop(shard);
    store.lose();
    // One actor is loaded by each run.
    let config = Config {
        load_bytes: 1,
        ..Config::default()
    };
    let mut shard = open(&store, config);
    shard.trace_slices(true);
    assert_eq!(shard.run(), Progress::More);
    assert_eq!(shard.actors(), 1);
    // A name is found before its actor is loaded.
    assert_eq!(shard.whereis("last"), Some(named));
    // A message for an actor that is not loaded yet, a kill, and a time
    // at which a timeout is due: the message is in its mailbox, the
    // actor is gone, and nothing has run or fired.
    shard.send(keepers[4], &atom("early")).expect("sent");
    assert_eq!(shard.actors(), 8);
    assert!(shard.kill(keepers[5]));
    assert_eq!(shard.advance(1_000), 0);
    assert!(shard.is_recovering());
    assert_eq!(shard.mailbox(keepers[4]), Some(1));
    assert_eq!(shard.actors(), 7);
    shard.check_stored().expect("is what the store holds");
    let records = settle(&mut shard);
    assert_eq!(first_slices(&records), [waits, keepers[4]]);
    assert_eq!(kept(&mut shard, keepers[4]), list(vec![atom("early")]));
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

#[test]
fn rows_that_say_what_no_other_row_does_harm_nobody_else() {
    let store = MemoryStore::new();
    let mut shard = open(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![int(1)])], true);
    let named = child(&mut shard, "named", vec![atom("mine")], true);
    let lost = child(&mut shard, "keeper", vec![list(vec![])], false);
    let watcher = child(&mut shard, "watcher", vec![Term::Pid(lost)], true);
    let peer = child(&mut shard, "keeper", vec![list(vec![])], true);
    let late = child(&mut shard, "keeper", vec![list(vec![])], true);
    shard.send(late, &atom("m")).expect("sent");
    assert!(shard.persist());
    let next = shard.next_serials()[0];
    drop(shard);
    store.lose();
    let own = |pid: Id| pid.serial.get();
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
            // A lost actor that says it was linked with the keeper,
            // which has no such link; and with nobody.
            ("volatile", rows::link(2_000, keeper), vec![]),
            ("volatile", rows::link(2_000, nobody), vec![]),
            // A link of the keeper's peer with the keeper, which the
            // keeper does not have; and one with an actor of which
            // there is no row at all.
            ("relation", rows::link(own(peer), keeper), vec![]),
            ("relation", rows::link(own(peer), nobody), vec![]),
            // No actor's rows.
            ("actor", vec![1, 2, 3], vec![]),
            ("volatile", vec![9], vec![]),
            // An actor with a serial that this life may still issue.
            ("actor", rows::actor(beyond), row(keeper)),
            ("state", rows::state(beyond, 0), state(keeper)),
            ("mailbox", rows::mailbox(beyond, 0), message.1.clone()),
            // A time at which nobody is due.
            ("due", rows::due(77, own(keeper)), vec![]),
            ("due", rows::due(78, 3_000), vec![]),
            // A message that the shard has not counted.
            (
                "mailbox",
                rows::mailbox(own(late), u64::MAX - 1),
                message.1.clone(),
            ),
            // A name that the registry gives to another.
            ("name", b"mine".to_vec(), rows::number(own(keeper))),
        ],
        // The rows of the lost actor itself are gone: only the watcher's
        // side is left of its link and its monitor.
        &[("volatile", rows::link(own(lost), watcher))],
    );
    assert!(beyond >= next);

    let mut shard = open(&store, Config::default());
    let records = settle(&mut shard);
    let (restart, corrupt) = (atom("shard_restart"), atom("state_corrupt"));
    // Of the actor under a serial that may still be issued there is
    // nothing: it never was.
    // In the order of the serials: those that could not be read, then
    // those that are lost, and with each the actors it takes along. The peer is linked with nobody that is
    // there, and does not trap exits.
    assert_eq!(
        ends(&shard, &records),
        [
            (named, corrupt.clone()),
            (late, corrupt),
            (lost, restart.clone()),
            (nobody, restart.clone()),
            (peer, restart),
        ]
    );
    // The keeper was told nothing, and the watcher of what it knew.
    assert_eq!(shard.actors(), 2);
    assert_eq!(shard.mailbox(keeper), Some(0));
    // Nothing of it is left but what is set aside.
    assert_eq!(table(&store, "volatile"), []);
    assert_eq!(table(&store, "relation"), []);
    assert_eq!(table(&store, "actor").len(), 2);
    // Under a serial that may still be issued nothing is kept.
    assert_eq!(table(&store, "quarantine").len(), 2);
    let under = |table: &str| store.next(table, &rows::actor(beyond)).expect("reads");
    assert_eq!((under("state"), under("mailbox")), (None, None));
    assert_eq!(table(&store, "due"), []);
    let told = kept(&mut shard, watcher);
    let Term::List(told) = &told else {
        panic!("a list");
    };
    assert_eq!(told.elements().len(), 2);
    assert_eq!(kept(&mut shard, keeper), list(vec![int(1)]));
    assert_eq!(shard.actors(), 0);
    assert_eq!(table(&store, "actor"), []);
    // A new actor does not get the serial of the one that was beyond.
    let new = child(&mut shard, "keeper", vec![list(vec![])], true);
    assert!(own(new) < beyond);
}

#[test]
fn a_count_of_actors_without_their_rows_is_put_right() {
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
    assert!(shard.is_recovering());
    settle(&mut shard);
    // Every place is free again.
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
    let [(wait, _)] = &due[..] else {
        panic!("one actor waits: {due:?}");
    };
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
            ("relation", rows::link(own, there), vec![]),
        ],
        // The one that waits has lost its `due` row.
        &[("due", wait.clone())],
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
