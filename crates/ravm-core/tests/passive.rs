//! Durable actors that are dropped from a shard's memory and loaded
//! when they are needed (contract 06 §8): nothing of it can be seen.
//!
//! The simulation drops actors at many points of its seeded runs and
//! compares each run with one that drops none (`tests/simulation.rs`);
//! here each rule has its case.

mod common;

use common::vm::*;
use ravm_core::host::{Kind, Resource, Seeded, Seen, Standing};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, SendError, Shard};
use ravm_core::store::{MemoryStore, Store, rows};
use ravm_format::term::{Id, Term};

const SOURCE: &str = include_str!("recovery.rasm");

/// A shard that drops an actor from memory when it has waited `after`
/// milliseconds, and keeps `loaded` actors there at most.
fn open(store: &MemoryStore, after: u64, loaded: usize) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
    let config = Config {
        passivate_after: after,
        max_loaded: loaded,
        ..Config::default()
    };
    Shard::open(SHARD, config, atoms, release, Box::new(store.clone())).expect("activates")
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

/// Tells the shard the time and lets it come to rest.
fn pass(shard: &mut Shard, now: u64) -> Vec<Record> {
    shard.advance(now);
    settle(shard)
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
fn kept(shard: &mut Shard, pid: Id) -> Vec<Term> {
    shard.send(pid, &atom("stop")).expect("sent");
    let records = settle(shard);
    let ends = ends(shard, &records);
    let (_, reason) = ends
        .iter()
        .find(|(ended, _)| *ended == pid)
        .expect("it ended");
    match reason {
        Term::List(list) => list.elements().to_vec(),
        // The empty list is a term of its own.
        empty if *empty == list(vec![]) => Vec::new(),
        other => panic!("a list: {other:?}"),
    }
}

/// Whether `notice` is the `'DOWN'` of `pid`, which ended with `reason`.
fn is_down(notice: &Term, pid: Id, reason: &Term) -> bool {
    let Term::Tuple(notice) = notice else {
        return false;
    };
    matches!(
        notice.elements(),
        [tag, Term::Reference(_), Term::Pid(down), why]
            if *tag == atom("DOWN") && *down == pid && why == reason
    )
}

/// The slices of `records`: who had each, and what it cost.
fn slices(records: &[Record]) -> Vec<(Id, u64, u64)> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Slice {
                pid,
                reductions,
                beyond,
            } => Some((*pid, *reductions, *beyond)),
            _ => None,
        })
        .collect()
}

#[test]
fn an_actor_that_has_waited_long_enough_is_dropped_and_is_as_it_was() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 10, usize::MAX);
    let keeper = child(&mut shard, "keeper", vec![list(vec![int(1)])], true);
    shard.send(keeper, &atom("m")).expect("sent");
    settle(&mut shard);
    assert_eq!((shard.actors(), shard.in_memory()), (1, 1));
    // Not before its time.
    pass(&mut shard, 9);
    assert_eq!(shard.in_memory(), 1);
    pass(&mut shard, 10);
    assert_eq!((shard.actors(), shard.in_memory()), (1, 0));
    // It is an actor of the shard as before.
    assert_eq!(shard.mailbox(keeper), Some(0));
    assert!(!shard.is_runnable());
    // A message it takes loads it, and it goes on from where it was.
    shard.send(keeper, &atom("n")).expect("sent");
    assert_eq!(shard.in_memory(), 1);
    assert_eq!(kept(&mut shard, keeper), [atom("n"), atom("m"), int(1)]);
    assert_eq!(shard.actors(), 0);
}

#[test]
fn an_actor_that_is_to_collect_is_not_dropped_before_it_has() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 10, usize::MAX);
    let keeper = child(&mut shard, "keeper", vec![list(vec![int(1)])], true);
    let other = child(&mut shard, "keeper", vec![list(vec![int(2)])], true);
    settle(&mut shard);
    assert_eq!((shard.actors(), shard.in_memory()), (2, 2));
    // The collection it was asked for would be lost with it.
    assert!(shard.request_collection(keeper));
    pass(&mut shard, 10);
    assert_eq!((shard.actors(), shard.in_memory()), (2, 1));
    pass(&mut shard, 30);
    assert_eq!(shard.in_memory(), 1);
    // It collects when it runs, and is dropped as the other was.
    shard.send(keeper, &atom("m")).expect("sent");
    settle(&mut shard);
    pass(&mut shard, 50);
    assert_eq!((shard.actors(), shard.in_memory()), (2, 0));
    assert_eq!(kept(&mut shard, keeper), [atom("m"), int(1)]);
    assert_eq!(kept(&mut shard, other), [int(2)]);
}

#[test]
fn a_timeout_fires_for_an_actor_that_is_not_in_memory() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    let timed = child(&mut shard, "timed", vec![int(50)], true);
    pass(&mut shard, 10);
    assert_eq!((shard.actors(), shard.in_memory()), (1, 0));
    assert_eq!(shard.next_timer(), Some(50));
    pass(&mut shard, 49);
    assert_eq!(shard.actors(), 1);
    assert_eq!(shard.advance(50), 1);
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(timed, atom("timed_out"))]);
    assert_eq!(shard.next_timer(), None);
}

#[test]
fn a_signal_ends_an_actor_that_is_not_in_memory_without_running_it() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    let target = child(&mut shard, "named", vec![atom("target")], true);
    let watcher = child(&mut shard, "watcher", vec![Term::Pid(target)], true);
    let linked = child(&mut shard, "linked", vec![Term::Pid(target)], true);
    pass(&mut shard, 10);
    assert_eq!((shard.actors(), shard.in_memory()), (3, 0));
    // Its name is answered without it.
    assert_eq!(shard.whereis("target"), Some(target));
    assert_eq!(shard.in_memory(), 0);

    shard.trace_slices(true);
    assert!(shard.kill(target));
    let records = settle(&mut shard);
    let killed = atom("killed");
    assert_eq!(
        ends(&shard, &records),
        [(target, killed.clone()), (linked, killed.clone())]
    );
    // Neither ran: only the one that traps exits had anything to do.
    assert!(slices(&records).iter().all(|(pid, ..)| *pid == watcher));
    assert_eq!(shard.whereis("target"), None);
    // It has the signal and the `'DOWN'`.
    let told = kept(&mut shard, watcher);
    assert_eq!(told.len(), 2);
    assert!(told.contains(&tuple(vec![
        atom("EXIT"),
        Term::Pid(target),
        killed.clone()
    ])));
    assert!(told.iter().any(|notice| is_down(notice, target, &killed)));
    for name in ["actor", "state", "mailbox", "relation", "name", "due"] {
        assert_eq!(table(&store, name), [], "{name}");
    }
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
fn a_shard_runs_more_durable_actors_than_it_keeps_in_memory() {
    let store = MemoryStore::new();
    let mut shard = open(&store, u64::MAX, 4);
    let keepers: Vec<Id> = (0..40)
        .map(|index| child(&mut shard, "keeper", vec![list(vec![int(index)])], true))
        .collect();
    assert_eq!(shard.actors(), 40);
    assert!(shard.in_memory() <= 4, "{}", shard.in_memory());
    // Each is there for what is sent to it, three times over.
    for round in 0..3 {
        for &keeper in &keepers {
            shard.send(keeper, &int(100 + round)).expect("sent");
        }
        settle(&mut shard);
        assert!(shard.in_memory() <= 4, "{}", shard.in_memory());
    }
    for (index, &keeper) in (0..).zip(&keepers) {
        assert_eq!(
            kept(&mut shard, keeper),
            [int(102), int(101), int(100), int(index)]
        );
    }
    assert_eq!(shard.actors(), 0);
}

#[test]
fn as_many_actors_as_the_shard_keeps_in_memory_stay_there() {
    let store = MemoryStore::new();
    let mut shard = open(&store, u64::MAX, 4);
    let module = shard.atoms().lookup("r").expect("module atom");
    let keeper = shard.atoms().lookup("keeper").expect("function atom");
    // From outside, so that no other actor is there with them.
    for spawned in 1..=10 {
        shard
            .spawn_durable(module, keeper, &[list(vec![])], Priority::Normal, true)
            .expect("spawns");
        settle(&mut shard);
        assert_eq!(shard.in_memory(), spawned.min(4));
    }
    assert_eq!(shard.actors(), 10);
}

#[test]
fn a_volatile_actor_and_one_that_does_not_wait_stay_in_memory() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 0, 0);
    let volatile = child(&mut shard, "keeper", vec![list(vec![])], false);
    let durable = child(&mut shard, "keeper", vec![list(vec![])], true);
    pass(&mut shard, 1_000);
    assert_eq!((shard.actors(), shard.in_memory()), (2, 1));
    // One with a message to take is not dropped before it has run.
    shard.send(durable, &int(1)).expect("sent");
    shard.advance(2_000);
    assert_eq!(shard.in_memory(), 2);
    settle(&mut shard);
    assert_eq!(shard.in_memory(), 1);
    assert_eq!(kept(&mut shard, volatile), []);
    assert_eq!(kept(&mut shard, durable), [int(1)]);
}

#[test]
fn what_an_actor_spent_while_it_waited_is_charged_whether_it_was_dropped_or_not() {
    // The same run over two shards: one drops every actor that waits at
    // once, the other none.
    let run = |after: u64| {
        let store = MemoryStore::new();
        let mut shard = open(&store, after, usize::MAX);
        shard.trace_slices(true);
        let patient = child(&mut shard, "patient", vec![int(500)], true);
        let mut records = Vec::new();
        let mut passive = 0;
        let mut waits = Vec::new();
        // Messages it does not take: each is looked at and left.
        for index in 0..100 {
            records.extend(pass(&mut shard, index));
            passive += usize::from(shard.in_memory() == 0);
            shard
                .send(patient, &int(i64::try_from(index).expect("small")))
                .expect("sent");
            let row = store
                .get("actor", &rows::actor(patient.serial.get()))
                .expect("reads")
                .expect("its row");
            waits.push(rows::read_wait(&row).expect("a wait record"));
        }
        assert_eq!(shard.mailbox(patient), Some(100));
        records.extend(pass(&mut shard, 600));
        assert_eq!(ends(&shard, &records), [(patient, atom("timed_out"))]);
        (slices(&records), passive, waits, shard.incarnation())
    };
    let (dropped, passive, waits, incarnation) = run(0);
    let (kept, never, zeros, _) = run(u64::MAX);
    assert!(passive > 90 && never == 0, "{passive}, {never}");
    assert_eq!(dropped, kept);
    // The wait record says what is not paid yet, where the actor was
    // dropped; where it was not, nothing is written.
    assert_eq!(
        waits.last().map(|wait| (wait.0, wait.2)),
        Some((incarnation, 99))
    );
    assert!(zeros.iter().all(|wait| *wait == (0, 0, 0)));
}

#[test]
fn an_actor_whose_rows_cannot_be_read_when_it_is_needed_exits() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let watcher = child(&mut shard, "watcher", vec![Term::Pid(keeper)], true);
    let other = child(&mut shard, "keeper", vec![list(vec![])], true);
    pass(&mut shard, 10);
    assert_eq!(shard.in_memory(), 0);
    assert!(shard.persist());
    // Its continuation is damaged under the shard.
    let mut handle = store.clone();
    handle
        .put("state", &rows::state(keeper.serial.get(), 0), &[0xff; 7])
        .expect("put");
    handle.commit().expect("commit");

    // It is found when it is needed: there is no such actor then.
    assert_eq!(shard.send(keeper, &int(1)), Err(SendError::NoActor));
    assert_eq!(shard.stopped(), None);
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(keeper, atom("state_corrupt"))]);
    assert_eq!(shard.actors(), 2);
    assert_eq!(table(&store, "quarantine").len(), 1);
    // The one that watched it was told, and the third knows nothing.
    let told = kept(&mut shard, watcher);
    let corrupt = atom("state_corrupt");
    assert_eq!(told.len(), 2);
    assert!(told.contains(&tuple(vec![
        atom("EXIT"),
        Term::Pid(keeper),
        corrupt.clone()
    ])));
    assert!(told.iter().any(|notice| is_down(notice, keeper, &corrupt)));
    assert_eq!(kept(&mut shard, other), []);
}

#[test]
fn only_those_that_knew_an_actor_that_cannot_be_read_are_told() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    // The one that will not be read monitors a keeper, and a volatile
    // actor is linked with it.
    let target = child(&mut shard, "keeper", vec![list(vec![])], true);
    let broken = child(&mut shard, "monitoring", vec![Term::Pid(target)], true);
    let linked = child(&mut shard, "linked", vec![Term::Pid(broken)], false);
    // Two that have a link and a monitor with each other, and none with
    // it.
    let other = child(&mut shard, "keeper", vec![list(vec![])], true);
    let watcher = child(&mut shard, "watcher", vec![Term::Pid(other)], true);
    pass(&mut shard, 10);
    assert_eq!((shard.actors(), shard.in_memory()), (5, 1));
    assert!(shard.persist());
    let mut handle = store.clone();
    handle
        .put("state", &rows::state(broken.serial.get(), 0), &[0xff; 7])
        .expect("put");
    handle.commit().expect("commit");

    assert_eq!(shard.send(broken, &int(1)), Err(SendError::NoActor));
    let records = settle(&mut shard);
    let corrupt = atom("state_corrupt");
    assert_eq!(
        ends(&shard, &records),
        [(broken, corrupt.clone()), (linked, corrupt)]
    );
    // The monitor it had is gone from the rows of its target.
    let of_target = rows::actor(target.serial.get());
    assert!(
        table(&store, "relation")
            .iter()
            .all(|(key, _)| !key.starts_with(&of_target))
    );
    assert_eq!(kept(&mut shard, target), []);
    // The two others have what they had, and were told nothing of it:
    // the one is told of the other's end, as a link and as a monitor.
    assert_eq!(kept(&mut shard, other), []);
    assert_eq!(kept(&mut shard, watcher).len(), 2);
}

#[test]
fn a_shard_built_again_has_the_actors_that_were_not_in_memory() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 0, 0);
    let keeper = child(&mut shard, "keeper", vec![list(vec![int(7)])], true);
    let patient = child(&mut shard, "patient", vec![int(500)], true);
    shard.send(patient, &int(1)).expect("sent");
    pass(&mut shard, 3);
    assert_eq!(shard.in_memory(), 0);
    assert!(shard.persist());
    drop(shard);
    store.lose();

    // What one life had not paid for is not owed in the next (P10).
    let mut shard = open(&store, 0, 0);
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), []);
    assert_eq!((shard.actors(), shard.in_memory()), (2, 0));
    let records = pass(&mut shard, 600);
    assert_eq!(ends(&shard, &records), [(patient, atom("timed_out"))]);
    assert_eq!(kept(&mut shard, keeper), [int(7)]);
}

#[test]
fn a_name_taken_from_an_actor_that_is_not_in_memory_is_gone_from_its_rows() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    let holder = child(&mut shard, "named", vec![atom("held")], true);
    pass(&mut shard, 10);
    assert_eq!(shard.in_memory(), 0);
    assert_eq!(table(&store, "name").len(), 1);

    child(&mut shard, "unnamer", vec![atom("held")], false);
    assert_eq!(shard.whereis("held"), None);
    assert_eq!(table(&store, "name"), []);
    assert!(
        table(&store, "relation")
            .iter()
            .all(|(key, _)| *key != rows::relation(holder.serial.get(), rows::NAMED))
    );
    // It is loaded without the name, and another may have it.
    shard.send(holder, &int(1)).expect("sent");
    settle(&mut shard);
    assert_eq!(shard.whereis("held"), None);
    let other = child(&mut shard, "named", vec![atom("held")], true);
    assert_eq!(shard.whereis("held"), Some(other));
    assert_eq!(kept(&mut shard, holder), [int(1)]);
}

#[test]
fn an_actor_that_is_not_in_memory_has_the_name_its_rows_give_it() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    let holder = child(&mut shard, "named", vec![atom("held")], true);
    pass(&mut shard, 10);
    assert_eq!(shard.in_memory(), 0);
    // An actor has one name at most: the one that would give it a
    // second finds that it has one, where it tries.
    let module = shard.atoms().lookup("r").expect("module atom");
    let namer = shard.atoms().lookup("namer").expect("function atom");
    let arguments = [atom("second"), Term::Pid(holder)];
    let namer = shard
        .spawn(module, namer, &arguments, Priority::Normal)
        .expect("spawns");
    let records = settle(&mut shard);
    assert_eq!(ends(&shard, &records), [(namer, atom("badarg"))]);
    assert_eq!(shard.in_memory(), 0);
    assert_eq!(shard.whereis("second"), None);
    assert_eq!(shard.whereis("held"), Some(holder));
    assert_eq!(table(&store, "name").len(), 1);
}

#[test]
fn a_name_that_another_has_in_memory_is_not_given_by_the_rows() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    let waiting = child(&mut shard, "keeper", vec![list(vec![])], true);
    pass(&mut shard, 10);
    assert_eq!(shard.in_memory(), 0);
    let holder = child(&mut shard, "named", vec![atom("held")], true);
    assert_eq!(
        (shard.in_memory(), shard.whereis("held")),
        (1, Some(holder))
    );
    assert!(shard.persist());
    // The rows are made to give the name to the one that is not in
    // memory, under the shard.
    let own = waiting.serial.get();
    let mut handle = store.clone();
    handle
        .put("relation", &rows::relation(own, rows::NAMED), b"held")
        .expect("put");
    handle
        .put("name", b"held", &rows::number(own))
        .expect("put");
    handle.commit().expect("commit");

    // It cannot be read: the name is the other's.
    assert_eq!(shard.send(waiting, &int(1)), Err(SendError::NoActor));
    // Not held against the store, which was damaged.
    let mut records = shard.take_records();
    while shard.run() == Progress::More {}
    records.extend(shard.take_records());
    assert_eq!(ends(&shard, &records), [(waiting, atom("state_corrupt"))]);
    assert_eq!(shard.check(), Ok(()));
    assert_eq!(shard.whereis("held"), Some(holder));
}

#[test]
fn the_row_of_a_timeout_that_its_actor_waits_for_no_longer_is_no_timer() {
    let store = MemoryStore::new();
    let mut shard = open(&store, u64::MAX, usize::MAX);
    let timed = child(&mut shard, "timed", vec![int(50)], true);
    assert_eq!((shard.in_memory(), shard.next_timer()), (1, Some(50)));
    assert_eq!(table(&store, "due").len(), 1);
    // A message has arrived: it waits no longer, though the row of its
    // timeout is there until its turn commits.
    shard.send(timed, &int(1)).expect("sent");
    assert_eq!(table(&store, "due").len(), 1);
    assert_eq!(shard.next_timer(), None);
}

#[test]
fn a_timeout_of_an_actor_that_is_gone_from_the_store_is_nobodys() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    let timed = child(&mut shard, "timed", vec![int(50)], true);
    let other = child(&mut shard, "timed", vec![int(50)], false);
    pass(&mut shard, 10);
    assert_eq!((shard.actors(), shard.in_memory()), (2, 1));
    assert!(shard.persist());
    // The shard keeps nothing of an actor that is not in memory: one
    // whose `actor` row is gone is not there.
    let mut handle = store.clone();
    handle
        .delete("actor", &rows::actor(timed.serial.get()))
        .expect("delete");
    handle.commit().expect("commit");
    assert_eq!(shard.mailbox(timed), None);
    assert_eq!(shard.send(timed, &int(1)), Err(SendError::NoActor));

    // Only the other fires, and the `due` row that is left is nobody's
    // and goes.
    assert_eq!(shard.next_timer(), Some(50));
    assert_eq!(shard.advance(50), 1);
    // Not held against the store, in which rows of that actor are left.
    let mut records = shard.take_records();
    while shard.run() == Progress::More {}
    records.extend(shard.take_records());
    assert_eq!(ends(&shard, &records), [(other, atom("timed_out"))]);
    assert_eq!(table(&store, "due"), []);
    assert_eq!(shard.next_timer(), None);
}

#[test]
fn a_row_of_an_actor_that_is_not_in_memory_is_held_against_its_other_rows() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 5, usize::MAX);
    let timed = child(&mut shard, "timed", vec![int(1_000)], true);
    pass(&mut shard, 10);
    assert_eq!(shard.in_memory(), 0);
    assert_eq!(shard.check_stored(), Ok(()));
    let own = timed.serial.get();
    // Each row is put beside those that are there, found, and taken away.
    let found = |table: &str, key: &[u8], value: &[u8]| {
        let mut handle = store.clone();
        assert_eq!(handle.get(table, key), Ok(None));
        handle.put(table, key, value).expect("put");
        handle.commit().expect("commit");
        let found = shard.check_stored();
        handle.delete(table, key).expect("delete");
        handle.commit().expect("commit");
        assert!(found.is_err(), "{table} {key:?}");
        assert_eq!(shard.check_stored(), Ok(()));
    };
    // A timeout at another time than its own row says: one that has
    // been looked at, the start among them, and one that has not.
    found("due", &rows::due(0, own), &[]);
    found("due", &rows::due(7, own), &[]);
    found("due", &rows::due(500, own), &[]);
    // A name that its own rows do not give it.
    found("name", b"other", &rows::number(own));
    // A relation of a volatile actor under its serial.
    found("volatile", &rows::link(own, timed), &[]);
    // Its timeout where its own row says, but at a time that was looked
    // at when it was not loaded: both rows say 10, which is now.
    let mut handle = store.clone();
    let actor = rows::actor(own);
    let row = handle.get("actor", &actor).expect("reads").expect("a row");
    let (priority, trap, until) = rows::read_actor(&row).expect("an actor's row");
    assert_eq!(until, Some(1_000));
    let wait = rows::read_wait(&row).expect("an actor's row");
    let moved = rows::actor_value_with(priority, trap, Some(10), wait);
    handle.put("actor", &actor, &moved).expect("put");
    handle
        .delete("due", &rows::due(1_000, own))
        .expect("delete");
    handle.put("due", &rows::due(10, own), &[]).expect("put");
    handle.commit().expect("commit");
    assert!(shard.check_stored().is_err());
    // At a time that is still to come it is sound.
    let moved = rows::actor_value_with(priority, trap, Some(11), wait);
    handle.put("actor", &actor, &moved).expect("put");
    handle.delete("due", &rows::due(10, own)).expect("delete");
    handle.put("due", &rows::due(11, own), &[]).expect("put");
    handle.commit().expect("commit");
    assert_eq!(shard.check_stored(), Ok(()));
}

/// An actor that ends with what the shard says of the actor it is given
/// (contract 10 §4).
const LOOKS: &str = "module i abi 1
const <<105,110,115,112,101,99,116>>    ; inspect
func looks/2 export locals 0 stack 2
    LOAD_LOCAL 0
    CONST 0
    MAP_GET @none
    LOAD_LOCAL 1
    HOST_CALL inspect.actor 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end
";

/// A shard as [`open`] gives it, with the resource `inspect` and the
/// module of [`LOOKS`].
fn watched(store: &MemoryStore) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE, LOOKS]);
    let config = Config {
        passivate_after: 5,
        ..Config::default()
    };
    let mut shard =
        Shard::open(SHARD, config, atoms, release, Box::new(store.clone())).expect("activates");
    shard
        .resources(
            vec![Resource::plain("inspect", Kind::Inspect)],
            Box::new(Seeded::new(1).0),
        )
        .expect("resources");
    shard
}

/// What an actor of the shard is told of `pid`: it ends with it.
fn looked(shard: &mut Shard, pid: Id) -> Term {
    let module = shard.atoms().lookup("i").expect("module atom");
    let function = shard.atoms().lookup("looks").expect("function atom");
    let (looker, _) = shard
        .start(
            module,
            function,
            &[Term::Pid(pid)],
            Priority::Normal,
            false,
            &["inspect"],
        )
        .expect("starts");
    let records = settle(shard);
    let ends = ends(shard, &records);
    let (_, reason) = ends
        .iter()
        .find(|(ended, _)| *ended == looker)
        .expect("it ended");
    reason.clone()
}

#[test]
fn what_is_said_of_an_actor_is_the_same_whether_it_is_in_memory_or_not() {
    let store = MemoryStore::new();
    let mut shard = watched(&store);
    let keeper = child(&mut shard, "keeper", vec![list(vec![int(1)])], true);
    let watcher = child(&mut shard, "watcher", vec![Term::Pid(keeper)], true);
    shard.send(keeper, &atom("m")).expect("sent");
    settle(&mut shard);
    assert_eq!(shard.in_memory(), 2);
    let here = [keeper, watcher].map(|pid| shard.inspect(pid.serial).expect("alive"));
    let told = [keeper, watcher].map(|pid| looked(&mut shard, pid));
    assert_eq!(
        here[1],
        Seen {
            status: Standing::Waiting,
            priority: Priority::Normal,
            durable: true,
            release: 0,
            mailbox: 0,
            mailbox_bytes: 0,
            words: here[1].words,
            links: 1,
            monitors: 1,
            name: None,
            requests: 0,
            trap_exit: true,
        }
    );
    assert!(here[1].words > 0);

    // Both are dropped, and each is read for the question: the answer
    // is the same, to the host and to an actor.
    pass(&mut shard, 10);
    assert_eq!(shard.in_memory(), 0);
    assert_eq!(shard.inspect(keeper.serial), Some(here[0]));
    assert_eq!(shard.in_memory(), 1);
    assert_eq!(shard.inspect(watcher.serial), Some(here[1]));
    pass(&mut shard, 20);
    assert_eq!(shard.in_memory(), 0);
    assert_eq!([keeper, watcher].map(|pid| looked(&mut shard, pid)), told);
    assert_eq!(shard.actors(), 2);
}

#[test]
fn an_actor_that_cannot_be_read_for_a_question_is_none_and_exits() {
    for inside in [false, true] {
        let store = MemoryStore::new();
        let mut shard = watched(&store);
        let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
        pass(&mut shard, 10);
        assert_eq!(shard.in_memory(), 0);
        assert!(shard.persist());
        let mut handle = store.clone();
        handle
            .put("state", &rows::state(keeper.serial.get(), 0), &[0xff; 7])
            .expect("put");
        handle.commit().expect("commit");

        if inside {
            // The actor that asked goes on when the other has exited.
            let module = shard.atoms().lookup("i").expect("module atom");
            let function = shard.atoms().lookup("looks").expect("function atom");
            let (looker, _) = shard
                .start(
                    module,
                    function,
                    &[Term::Pid(keeper)],
                    Priority::Normal,
                    false,
                    &["inspect"],
                )
                .expect("starts");
            let records = settle(&mut shard);
            assert_eq!(
                ends(&shard, &records),
                [(keeper, atom("state_corrupt")), (looker, atom("undefined"))]
            );
        } else {
            assert_eq!(shard.inspect(keeper.serial), None);
            assert_eq!(shard.stopped(), None);
            let records = settle(&mut shard);
            assert_eq!(ends(&shard, &records), [(keeper, atom("state_corrupt"))]);
        }
        assert_eq!(shard.actors(), 0);
        assert_eq!(table(&store, "quarantine").len(), 1);
        assert_eq!(shard.inspect(keeper.serial), None);
    }
}
