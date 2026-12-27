//! Releases (specification §11; contract 07 §3.1): a shard holds two
//! modules of one name, each in a release, and every actor's calls and
//! spawns are resolved through the release it is bound to, in every
//! life of the shard.

mod common;

use common::vm::*;
use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, MAX_RELEASES, Release, ReleaseError};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard, SpawnError};
use ravm_core::store::{MemoryStore, Store, rows};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};

/// The module `lib` whose `which/0` gives `number`.
fn lib(number: i64) -> Module {
    let source = format!(
        "module lib abi 1\nfunc which/0 export locals 0 stack 1\n    INT {number}\n    RETURN\nend\n"
    );
    assemble(&source, DEFAULT_MAX_MODULE_BYTES).expect("assembles")
}

/// The module `app`: an asker waits for a message, asks `lib` which it
/// is and ends with that; a patient one is an asker after a message
/// before that; a parent spawns a durable asker and is one.
fn app() -> Module {
    let source = "module app abi 1
const #{durable => true}

func asker/0 export locals 0 stack 2
    ATOM infinity
    RECEIVE @never
    POP
    CALL_EXT lib:which/0
    RAISE exit
never:
    ATOM never
    RAISE exit
end

func patient/0 export locals 0 stack 2
    ATOM infinity
    RECEIVE @on
    POP
on:
    TAIL_CALL asker/0
end

func parent/0 export locals 0 stack 4
    ATOM app
    ATOM asker
    NIL
    CONST 0
    SPAWN
    POP
    TAIL_CALL asker/0
end

; A walker adds what `lib` says to its sum at every `step`, goes to the
; release of {upgrade, N} (specification §11), and ends with its sum at
; anything else.
func walker/1 export locals 1 stack 3
    slots sum message
    ATOM infinity
    RECEIVE @never
    STORE_LOCAL message
    LOAD_LOCAL message
    ATOM step
    EQ
    JUMP_IF_FALSE @other
    LOAD_LOCAL sum
    CALL_EXT lib:which/0
    ADD
    TAIL_CALL walker/1
other:
    LOAD_LOCAL message
    TEST_ARITY 2 @done
    LOAD_LOCAL message
    GET_ELEMENT 1
    REBIND
    POP
    LOAD_LOCAL sum
    TAIL_CALL walker/1
done:
    LOAD_LOCAL sum
    RAISE exit
never:
    ATOM never
    RAISE exit
end

; Goes to the release 2 and back in one turn, and ends with what `lib`
; said there, what it says after, and the release it had come from.
func trial/0 export locals 1 stack 4
    slots was
    ATOM infinity
    RECEIVE @never
    POP
    INT 2
    REBIND
    STORE_LOCAL was
    CALL_EXT lib:which/0
    LOAD_LOCAL was
    REBIND
    POP
    CALL_EXT lib:which/0
    LOAD_LOCAL was
    MAKE_TUPLE 3
    RAISE exit
never:
    ATOM never
    RAISE exit
end

; Goes to the release of its message, spawns an asker, and is one.
func breeder/0 export locals 0 stack 4
    ATOM infinity
    RECEIVE @never
    GET_ELEMENT 1
    REBIND
    POP
    ATOM app
    ATOM asker
    NIL
    CONST 0
    SPAWN
    POP
    TAIL_CALL asker/0
never:
    ATOM never
    RAISE exit
end
";
    assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles")
}

/// What a host gives a shard before it opens it: `app` and a `lib`
/// that says 0 in the base release, two more `lib` held, and the
/// releases 1 and 2, each with the `lib` that says its number, as far
/// as `declared` says.
fn given(declared: u32) -> (AtomTable, Release) {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let (app, one, two) = (app(), lib(1), lib(2));
    for module in [&app, &lib(0)] {
        let loaded = LoadedModule::load(module, SHARD, &mut atoms).expect("loads");
        release.add(loaded).expect("a new name");
    }
    for module in [&one, &two] {
        let loaded = LoadedModule::load(module, SHARD, &mut atoms).expect("loads");
        release.hold(loaded);
    }
    if declared >= 1 {
        release
            .declare(1, &[*app.hash(), *one.hash()])
            .expect("declared");
    }
    if declared >= 2 {
        release
            .declare(2, &[*app.hash(), *two.hash()])
            .expect("declared");
    }
    (atoms, release)
}

fn open(store: &MemoryStore, declared: u32) -> Shard {
    open_with(store, declared, Config::default())
}

fn open_with(store: &MemoryStore, declared: u32, config: Config) -> Shard {
    let (atoms, release) = given(declared);
    Shard::open(SHARD, config, atoms, release, Box::new(store.clone())).expect("activates")
}

fn settle(shard: &mut Shard) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..100_000 {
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

/// Starts `app:function` for the host, durable.
fn start(shard: &mut Shard, function: &str) -> Id {
    let module = shard.atoms().lookup("app").expect("atom");
    let function = shard.atoms().lookup(function).expect("atom");
    shard
        .spawn_durable(module, function, &[], Priority::Normal, true)
        .expect("spawns")
}

/// What the asker `pid` ends with, once it is asked.
fn asked(shard: &mut Shard, pid: Id) -> Term {
    shard.send(pid, &atom("which")).expect("sent");
    let records = settle(shard);
    ended(shard, &records, pid)
}

/// The message that asks an actor to go to `release`.
fn upgrade(release: i64) -> Term {
    tuple(vec![atom("upgrade"), int(release)])
}

/// The release the row of the one actor of `store` names.
fn stored_release(store: &MemoryStore) -> Option<u32> {
    let rows: Vec<_> = store
        .rows()
        .into_iter()
        .filter(|(table, _, _)| table == rows::ACTOR)
        .collect();
    let [(_, _, row)] = &rows[..] else {
        panic!("one actor");
    };
    rows::read_release(row)
}

/// What `pid` ended with, among `records`.
fn ended(shard: &Shard, records: &[Record], pid: Id) -> Term {
    records
        .iter()
        .find_map(|record| match record {
            Record::Exited {
                pid: ended,
                exit: Exit::Raised { reason, .. },
                remains,
            } if *ended == pid => Some(
                remains
                    .arena()
                    .export(*reason, shard.atoms())
                    .expect("a term"),
            ),
            _ => None,
        })
        .expect("it ended")
}

/// The child of `parent` among `records`.
fn child_of(records: &[Record], parent: Id) -> Id {
    records
        .iter()
        .find_map(|record| match record {
            Record::Spawned {
                pid,
                parent: Some(from),
                ..
            } if *from == parent => Some(*pid),
            _ => None,
        })
        .expect("a child")
}

#[test]
fn a_release_is_modules_the_shard_holds_one_for_a_name() {
    let (atoms, mut release) = given(0);
    let (app, one, two) = (app(), lib(1), lib(2));
    assert_eq!(
        release.current(),
        0,
        "the base release, while none is declared"
    );
    assert_eq!(
        release.declare(0, &[]),
        Err(ReleaseError::Number),
        "0 is the base release"
    );
    assert_eq!(
        release.declare(1, &[*lib(3).hash()]),
        Err(ReleaseError::Missing),
        "a module the shard does not hold"
    );
    assert_eq!(
        release.declare(1, &[*one.hash(), *two.hash()]),
        Err(ReleaseError::Duplicate),
        "two modules of one name"
    );
    assert!(!release.has(1), "a release that is refused is not there");
    assert_eq!(release.declare(1, &[*app.hash(), *one.hash()]), Ok(()));
    assert_eq!(
        release.declare(1, &[*one.hash(), *app.hash()]),
        Ok(()),
        "the same modules again are the same release"
    );
    assert_eq!(
        release.declare(1, &[*app.hash(), *two.hash()]),
        Err(ReleaseError::Number),
        "a release is not changed"
    );
    assert_eq!(release.declare(7, &[*two.hash()]), Ok(()));
    assert_eq!(release.current(), 7, "the greatest number");
    // A name is resolved through a release, and a release has only what
    // it names.
    let (lib_atom, app_atom) = (
        atoms.lookup("lib").expect("atom"),
        atoms.lookup("app").expect("atom"),
    );
    let hash = |release: &Release, number, name| {
        release
            .resolve(number, name)
            .and_then(|index| release.module(index))
            .map(|module| *module.hash())
    };
    assert_eq!(hash(&release, 0, lib_atom), Some(*lib(0).hash()));
    assert_eq!(hash(&release, 1, lib_atom), Some(*one.hash()));
    assert_eq!(hash(&release, 7, lib_atom), Some(*two.hash()));
    assert_eq!(
        hash(&release, 7, app_atom),
        None,
        "the release 7 has no `app`"
    );
    assert_eq!(
        hash(&release, 3, lib_atom),
        None,
        "a release the shard has not"
    );
    // A shard has so many releases and no more; one of them again is
    // not one more.
    for number in 8..=u32::try_from(MAX_RELEASES).expect("small") + 5 {
        assert_eq!(release.declare(number, &[*app.hash()]), Ok(()));
    }
    let last = u32::try_from(MAX_RELEASES).expect("small") + 5;
    assert_eq!(
        release.declare(last + 1, &[*app.hash()]),
        Err(ReleaseError::Limit)
    );
    assert_eq!(release.declare(last, &[*app.hash()]), Ok(()));
    assert_eq!(release.current(), last);
    // A module that is held again is the one the shard has.
    let again = LoadedModule::load(&two, SHARD, &mut AtomTable::default()).expect("loads");
    let index = release.by_hash(two.hash()).expect("held");
    assert_eq!(release.hold(again), index);
}

#[test]
fn actors_of_two_releases_run_side_by_side() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 1);
    // An actor of the release 1, and its child.
    let old = start(&mut shard, "parent");
    let old_child = child_of(&settle(&mut shard), old);
    // The release 2 is declared while the shard runs: the actors there
    // are stay as they are, and the next root actor is of it.
    let (app, two) = (app(), lib(2));
    shard.hold_module(&two).expect("held");
    shard
        .declare(2, &[*app.hash(), *two.hash()])
        .expect("declared");
    let new = start(&mut shard, "parent");
    let new_child = child_of(&settle(&mut shard), new);
    assert_eq!(asked(&mut shard, old), int(1));
    assert_eq!(asked(&mut shard, new), int(2));
    // A child is of its parent's release.
    assert_eq!(asked(&mut shard, old_child), int(1));
    assert_eq!(asked(&mut shard, new_child), int(2));
}

#[test]
fn a_recovery_keeps_each_actor_on_its_release() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 1);
    let old = start(&mut shard, "parent");
    let old_child = child_of(&settle(&mut shard), old);
    let (app, two) = (app(), lib(2));
    shard.hold_module(&two).expect("held");
    shard
        .declare(2, &[*app.hash(), *two.hash()])
        .expect("declared");
    let new = start(&mut shard, "parent");
    let new_child = child_of(&settle(&mut shard), new);
    drop(shard);
    // The next life is given both releases again, and reads which each
    // actor is of from its row.
    store.lose();
    let mut shard = open(&store, 2);
    settle(&mut shard);
    assert_eq!(asked(&mut shard, old_child), int(1));
    assert_eq!(asked(&mut shard, new_child), int(2));
    assert_eq!(asked(&mut shard, old), int(1));
    assert_eq!(asked(&mut shard, new), int(2));
}

#[test]
fn an_actor_of_a_release_the_shard_was_not_given_finds_no_module() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 2);
    let new = start(&mut shard, "asker");
    settle(&mut shard);
    drop(shard);
    store.lose();
    // A life that is given the release 1 alone: the actor is there, and
    // its call finds nothing (contract 05 §10).
    let mut shard = open(&store, 1);
    settle(&mut shard);
    assert_eq!(asked(&mut shard, new), atom("undef"));
}

#[test]
fn the_row_of_an_actor_names_its_release_and_the_base_release_is_as_before() {
    let actors = |store: &MemoryStore| -> Vec<Vec<u8>> {
        store
            .rows()
            .into_iter()
            .filter(|(table, _, _)| table == rows::ACTOR)
            .map(|(_, _, value)| value)
            .collect()
    };
    let format = |store: &MemoryStore| {
        store
            .rows()
            .into_iter()
            .find(|(table, key, _)| table == rows::META && key == rows::FORMAT.as_bytes())
            .map(|(_, _, value)| value)
            .expect("a format")
    };
    // In the base release a row is what it was before releases, and so
    // is the format of the store.
    let store = MemoryStore::new();
    let mut shard = open(&store, 0);
    start(&mut shard, "asker");
    settle(&mut shard);
    assert_eq!(actors(&store), [rows::actor_value(2, false, None)]);
    assert_eq!(format(&store), [1]);
    // In a release that was declared it ends with the number, and the
    // store has the format 4.
    let store = MemoryStore::new();
    let mut shard = open(&store, 2);
    start(&mut shard, "asker");
    settle(&mut shard);
    let [row] = &actors(&store)[..] else {
        panic!("one actor");
    };
    assert_eq!(*row, rows::actor_value_bound(2, false, None, (0, 0, 0), 2));
    assert_eq!(rows::read_release(row), Some(2));
    assert_eq!(rows::read_actor(row), Some((2, false, None)));
    assert_eq!(format(&store), [4]);
    // A row that says it names a release and names none, or the base
    // release, is no row.
    let mut cut = row.clone();
    cut.pop();
    assert_eq!(rows::read_actor(&cut), None);
    let mut base = cut.clone();
    base.push(0);
    assert_eq!(rows::read_actor(&base), None);
}

#[test]
fn a_root_actor_is_started_in_the_release_declared_last() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 2);
    // The release 7 has a `lib` and no `app`.
    let two = lib(2);
    shard.declare(7, &[*two.hash()]).expect("declared");
    let module = shard.atoms().lookup("app").expect("atom");
    let function = shard.atoms().lookup("asker").expect("atom");
    assert_eq!(
        shard.spawn(module, function, &[], Priority::Normal),
        Err(SpawnError::Undefined)
    );
}

#[test]
fn an_actor_that_is_dropped_from_memory_is_loaded_on_its_release() {
    let store = MemoryStore::new();
    // An actor is dropped once it has waited a millisecond.
    let config = Config {
        passivate_after: 1,
        ..Config::default()
    };
    let mut shard = open_with(&store, 1, config);
    let old = start(&mut shard, "patient");
    let (app, two) = (app(), lib(2));
    shard.hold_module(&two).expect("held");
    shard
        .declare(2, &[*app.hash(), *two.hash()])
        .expect("declared");
    let new = start(&mut shard, "patient");
    // Each has had a turn, and waits.
    for actor in [old, new] {
        shard.send(actor, &atom("wait")).expect("sent");
    }
    settle(&mut shard);
    shard.advance(10);
    settle(&mut shard);
    assert_eq!((shard.actors(), shard.in_memory()), (2, 0));
    assert_eq!(asked(&mut shard, old), int(1));
    assert_eq!(asked(&mut shard, new), int(2));
}

#[test]
fn a_row_that_names_another_release_is_not_what_the_shard_holds() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 2);
    start(&mut shard, "asker");
    settle(&mut shard);
    assert_eq!(shard.check_stored(), Ok(()));
    let (_, key, row) = store
        .rows()
        .into_iter()
        .find(|(table, _, _)| table == rows::ACTOR)
        .expect("an actor");
    let mut handle = store.clone();
    // The same row with the release 1, and without one.
    for other in [
        rows::actor_value_bound(2, false, None, (0, 0, 0), 1),
        rows::actor_value(2, false, None),
    ] {
        handle.put(rows::ACTOR, &key, &other).expect("put");
        handle.commit().expect("commit");
        assert!(shard.check_stored().is_err());
    }
    handle.put(rows::ACTOR, &key, &row).expect("put");
    handle.commit().expect("commit");
    assert_eq!(shard.check_stored(), Ok(()));
}

/// Starts `app:walker/1` at 0 for the host, durable or not.
fn walker(shard: &mut Shard, durable: bool) -> Id {
    let module = shard.atoms().lookup("app").expect("atom");
    let function = shard.atoms().lookup("walker").expect("atom");
    shard
        .spawn_durable(module, function, &[int(0)], Priority::Normal, durable)
        .expect("spawns")
}

/// Declares the release 2 to a shard that runs.
fn declare_two(shard: &mut Shard) {
    let (app, two) = (app(), lib(2));
    shard.hold_module(&two).expect("held");
    shard
        .declare(2, &[*app.hash(), *two.hash()])
        .expect("declared");
}

/// Sends `pid` each of `messages` and lets the shard come to rest.
fn tell(shard: &mut Shard, pid: Id, messages: &[Term]) -> Vec<Record> {
    for message in messages {
        shard.send(pid, message).expect("sent");
    }
    settle(shard)
}

#[test]
fn an_actor_goes_to_a_release_between_two_turns() {
    for durable in [true, false] {
        let store = MemoryStore::new();
        let mut shard = open(&store, 1);
        let pid = walker(&mut shard, durable);
        declare_two(&mut shard);
        // What is in its mailbox before the upgrade is handled in the
        // release 1, what comes after it in the release 2, and nothing
        // twice or not at all: 1 + 1 + 2 + 2 + 2.
        let step = atom("step");
        let records = tell(
            &mut shard,
            pid,
            &[
                step.clone(),
                step.clone(),
                upgrade(2),
                step.clone(),
                step.clone(),
                step,
                atom("tell"),
            ],
        );
        assert_eq!(ended(&shard, &records, pid), int(8), "durable: {durable}");
    }
}

#[test]
fn the_row_of_an_actor_that_went_to_a_release_names_it_in_the_next_life() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 1);
    let pid = walker(&mut shard, true);
    declare_two(&mut shard);
    tell(&mut shard, pid, &[atom("step")]);
    assert_eq!(stored_release(&store), Some(1));
    tell(&mut shard, pid, &[upgrade(2), atom("step")]);
    assert_eq!(stored_release(&store), Some(2));
    drop(shard);
    store.lose();
    let mut shard = open(&store, 2);
    settle(&mut shard);
    let records = tell(&mut shard, pid, &[atom("step"), atom("tell")]);
    assert_eq!(ended(&shard, &records, pid), int(1 + 2 + 2));
}

#[test]
fn an_actor_goes_below_no_release_it_committed_and_back_within_a_turn() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 1);
    // An actor of the release 1 tries the release 2 and goes back: what
    // it calls meanwhile is of the release 2, and its row is as it was.
    let pid = start(&mut shard, "trial");
    declare_two(&mut shard);
    let records = tell(&mut shard, pid, &[atom("go")]);
    assert_eq!(
        ended(&shard, &records, pid),
        tuple(vec![int(2), int(1), int(1)])
    );
    // One that is of the release 2 goes back to no release below it,
    // and to none the shard was not declared.
    for (to, started) in [(1, "walker"), (3, "walker")] {
        let module = shard.atoms().lookup("app").expect("atom");
        let function = shard.atoms().lookup(started).expect("atom");
        let pid = shard
            .spawn_durable(module, function, &[int(0)], Priority::Normal, true)
            .expect("spawns");
        let records = tell(&mut shard, pid, &[upgrade(to)]);
        assert_eq!(ended(&shard, &records, pid), atom("badarg"), "to {to}");
    }
}

#[test]
fn a_child_is_of_the_release_its_spawner_went_to() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 1);
    let pid = start(&mut shard, "breeder");
    declare_two(&mut shard);
    let child = child_of(&tell(&mut shard, pid, &[upgrade(2)]), pid);
    assert_eq!(asked(&mut shard, child), int(2));
    assert_eq!(asked(&mut shard, pid), int(2));
}

#[test]
fn an_actor_that_was_dropped_from_memory_goes_to_a_release() {
    let store = MemoryStore::new();
    let config = Config {
        passivate_after: 1,
        ..Config::default()
    };
    let mut shard = open_with(&store, 1, config);
    let pid = walker(&mut shard, true);
    declare_two(&mut shard);
    tell(&mut shard, pid, &[atom("step")]);
    shard.advance(10);
    settle(&mut shard);
    assert_eq!((shard.actors(), shard.in_memory()), (1, 0));
    // It is loaded for the message, and its row names the release.
    tell(&mut shard, pid, &[upgrade(2)]);
    assert_eq!(stored_release(&store), Some(2));
    let records = tell(&mut shard, pid, &[atom("step"), atom("tell")]);
    assert_eq!(ended(&shard, &records, pid), int(1 + 2));
}
