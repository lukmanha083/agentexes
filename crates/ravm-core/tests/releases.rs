//! Releases (specification §11; contract 07 §3.1): a shard holds two
//! modules of one name, each in a release, and every actor's calls and
//! spawns are resolved through the release it is bound to, in every
//! life of the shard.

mod common;

use common::vm::*;
use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, MAX_RELEASES, Release, ReleaseError};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Retired, Shard, SpawnError};
use ravm_core::store::{MemoryStore, Store, rows};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;
use ravm_format::term::{Closure, Id, Term};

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

; Calls the closure it is sent, and ends with what that gives.
func caller/0 export locals 0 stack 2
    ATOM infinity
    RECEIVE @never
    CALL_CLOSURE 0
    RAISE exit
never:
    ATOM never
    RAISE exit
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

/// A closure of `which/0` of the module `far`, which no shard of these
/// tests is given at first.
fn far() -> (Module, Term) {
    let far = lib(7);
    let closure = Closure::new(*far.hash(), 0, Vec::new()).expect("a closure");
    (far, Term::Closure(Box::new(closure)))
}

/// A caller that was sent the closure `closure`, and what the shard
/// said until it had nothing to do.
fn called(shard: &mut Shard, durable: bool, closure: &Term) -> (Id, Vec<Record>) {
    let module = shard.atoms().lookup("app").expect("atom");
    let function = shard.atoms().lookup("caller").expect("atom");
    let pid = shard
        .spawn_durable(module, function, &[], Priority::Normal, durable)
        .expect("spawns");
    settle(shard);
    shard.send(pid, closure).expect("sent");
    (pid, settle(shard))
}

fn wanted(records: &[Record]) -> Vec<[u8; 32]> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Wanted { hash } => Some(*hash),
            _ => None,
        })
        .collect()
}

#[test]
fn a_closure_of_a_module_no_host_gives_is_undef() {
    let (_, closure) = far();
    let mut shard = open(&MemoryStore::new(), 0);
    let (pid, records) = called(&mut shard, false, &closure);
    assert!(wanted(&records).is_empty());
    assert_eq!(ended(&shard, &records, pid), atom("undef"));
}

#[test]
fn an_actor_waits_in_its_turn_for_the_module_of_a_closure() {
    let (far, closure) = far();
    for durable in [false, true] {
        let mut shard = open(&MemoryStore::new(), 0);
        shard.fetching(true);
        let (pid, records) = called(&mut shard, durable, &closure);
        // The host is told, the actor is there, and nothing runs.
        assert_eq!(wanted(&records), [*far.hash()]);
        assert_eq!(shard.wanted(), [*far.hash()]);
        assert!(shard.actors() == 1 && shard.run() == Progress::Idle);
        // A second that calls it waits with the first: the host was told.
        let (other, records) = called(&mut shard, durable, &closure);
        assert!(wanted(&records).is_empty());
        shard.hold_module(&far).expect("held");
        let records = settle(&mut shard);
        assert_eq!(ended(&shard, &records, pid), int(7));
        assert_eq!(ended(&shard, &records, other), int(7));
        assert!(shard.wanted().is_empty());
        // And one that calls it now does not wait.
        let (third, records) = called(&mut shard, durable, &closure);
        assert_eq!(ended(&shard, &records, third), int(7));
    }
}

#[test]
fn a_module_the_host_has_not_is_undef_and_not_asked_for_again() {
    let (far, closure) = far();
    let mut shard = open(&MemoryStore::new(), 0);
    shard.fetching(true);
    let (pid, records) = called(&mut shard, false, &closure);
    assert_eq!(wanted(&records), [*far.hash()]);
    shard.absent(*far.hash());
    let records = settle(&mut shard);
    assert_eq!(ended(&shard, &records, pid), atom("undef"));
    let (again, records) = called(&mut shard, false, &closure);
    assert!(wanted(&records).is_empty());
    assert_eq!(ended(&shard, &records, again), atom("undef"));
    // Until it is held after all.
    shard.hold_module(&far).expect("held");
    let (then, records) = called(&mut shard, false, &closure);
    assert_eq!(ended(&shard, &records, then), int(7));
}

#[test]
fn a_shard_that_is_lost_while_an_actor_waits_asks_again_and_loses_no_message() {
    let (far, closure) = far();
    let store = MemoryStore::new();
    let mut shard = open(&store, 0);
    shard.fetching(true);
    let (pid, records) = called(&mut shard, true, &closure);
    assert_eq!(wanted(&records), [*far.hash()]);
    drop(shard);
    store.lose();
    // The turn was not committed: the next life has the message, runs
    // the turn again and asks again.
    let mut shard = open(&store, 0);
    shard.fetching(true);
    let records = settle(&mut shard);
    assert_eq!(wanted(&records), [*far.hash()]);
    shard.hold_module(&far).expect("held");
    let records = settle(&mut shard);
    assert_eq!(ended(&shard, &records, pid), int(7));
}

#[test]
fn an_actor_that_waits_for_a_module_is_ended_like_any_other() {
    let (far, closure) = far();
    let mut shard = open(&MemoryStore::new(), 0);
    shard.fetching(true);
    let (pid, _) = called(&mut shard, true, &closure);
    assert!(shard.kill(pid));
    let records = settle(&mut shard);
    assert!(records.iter().any(
        |record| matches!(record, Record::Exited { pid: ended, exit: Exit::Signal(_), .. } if *ended == pid)
    ));
    assert_eq!(shard.actors(), 0);
    assert!(shard.wanted().is_empty());
    // The module that comes then wakes nobody.
    shard.hold_module(&far).expect("held");
    assert!(settle(&mut shard).is_empty());
}

/// A module `once` whose `make/0` gives a closure of its function 1, that gives 9,
/// and whose `stay/0` waits for a message in it and then gives 9, as
/// its function 3 does, for a closure.
fn once() -> Module {
    let source = "module once abi 1
func make/0 export locals 0 stack 1
    MAKE_CLOSURE nine/0 0
    RETURN
end
func nine/0 locals 0 stack 1
    INT 9
    RETURN
end
func stay/0 export locals 0 stack 2
    ATOM infinity
    RECEIVE @never
    POP
    INT 9
    RAISE exit
never:
    ATOM never
    RAISE exit
end
func wait/0 locals 0 stack 2
    ATOM infinity
    RECEIVE @never
    POP
    INT 9
    RETURN
never:
    ATOM never
    RAISE exit
end
func waiter/0 export locals 0 stack 1
    MAKE_CLOSURE wait/0 0
    RETURN
end
";
    assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles")
}

#[test]
fn a_release_is_taken_away_when_no_actor_is_of_it() {
    let store = MemoryStore::new();
    let mut shard = open(&store, 1);
    // A durable asker of the release 1, and the release 2 after it.
    let old = start(&mut shard, "asker");
    settle(&mut shard);
    let (app, one, two) = (app(), lib(1), lib(2));
    shard
        .declare(2, &[*app.hash(), *two.hash()])
        .expect("declared");
    // An actor is of the release 1, and new root actors of the 2.
    assert_eq!(shard.retire(usize::MAX), Some(Retired::default()));
    // In the next life the actor is in the store alone: its row is read,
    // and a shard with more rows than it may read changes nothing.
    drop(shard);
    store.lose();
    let mut shard = open(&store, 2);
    // Not while it recovers.
    assert_eq!(shard.retire(usize::MAX), None);
    settle(&mut shard);
    assert_eq!(shard.retire(0), None);
    assert_eq!(shard.retire(usize::MAX), Some(Retired::default()));
    assert_eq!(asked(&mut shard, old), int(1));
    // It has ended: the release goes, and its module that no other names.
    let gone = Retired {
        releases: vec![1],
        modules: vec![*one.hash()],
    };
    assert_eq!(shard.retire(usize::MAX), Some(gone));
    assert_eq!(shard.retire(usize::MAX), Some(Retired::default()));
    // An actor that is asked to go there finds no such release.
    let walker = walker(&mut shard, false);
    let records = tell(&mut shard, walker, &[upgrade(1)]);
    assert_eq!(ended(&shard, &records, walker), atom("badarg"));
    // And the release may be declared again, its module held again.
    shard.hold_module(&one).expect("held");
    shard
        .declare(1, &[*app.hash(), *one.hash()])
        .expect("declared");
}

#[test]
fn a_module_an_actor_stands_in_is_not_forgotten() {
    let once = once();
    for stored in [false, true] {
        let store = MemoryStore::new();
        let mut shard = open(&store, 0);
        shard.hold_module(&once).expect("held");
        shard
            .declare(1, &[*app().hash(), *once.hash()])
            .expect("declared");
        // A durable actor of the release 1 that waits in `once`, and goes
        // nowhere: it is of the release, which stays.
        let module = shard.atoms().lookup("once").expect("atom");
        let function = shard.atoms().lookup("stay").expect("atom");
        let pid = shard
            .spawn_durable(module, function, &[], Priority::Normal, true)
            .expect("spawns");
        settle(&mut shard);
        shard
            .declare(2, &[*app().hash(), *lib(2).hash()])
            .expect("declared");
        if stored {
            drop(shard);
            store.lose();
            // The next life is declared the release 2 alone, and holds
            // the module in no release: the actor is in the store.
            shard = open(&store, 0);
            shard.hold_module(&once).expect("held");
            shard.hold_module(&lib(2)).expect("held");
            shard
                .declare(2, &[*app().hash(), *lib(2).hash()])
                .expect("declared");
            settle(&mut shard);
        }
        let retired = shard.retire(usize::MAX).expect("few actors");
        assert!(!retired.modules.contains(once.hash()), "stored: {stored}");
        assert!(!retired.releases.contains(&1), "stored: {stored}");
        assert_eq!(asked(&mut shard, pid), int(9));
        // With the actor gone, both go.
        let retired = shard.retire(usize::MAX).expect("few actors");
        assert!(retired.modules.contains(once.hash()), "stored: {stored}");
    }
}

/// The releases 3 and 4 after the two a shard was opened with: `once`
/// is of the 3 alone, and new root actors are of the 4.
fn declare_four(shard: &mut Shard, once: &Module) {
    shard.hold_module(once).expect("held");
    shard
        .declare(3, &[*app().hash(), *once.hash()])
        .expect("declared");
    shard
        .declare(4, &[*app().hash(), *lib(2).hash()])
        .expect("declared");
}

#[test]
fn a_module_of_a_release_that_goes_stays_for_an_actor_of_another_that_stands_in_it() {
    let once = once();
    let closure = Term::Closure(Box::new(
        Closure::new(*once.hash(), 3, Vec::new()).expect("a closure"),
    ));
    for stored in [false, true] {
        let store = MemoryStore::new();
        // Every module is of a release, so none could be forgotten
        // before a release goes.
        let mut shard = open(&store, 2);
        declare_four(&mut shard, &once);
        // A durable actor of the release 4 that waits in a closure of
        // `once`, which the release 3 alone names.
        let (pid, records) = called(&mut shard, true, &closure);
        let exits: Vec<_> = records
            .iter()
            .filter(|r| matches!(r, Record::Exited { .. }))
            .collect();
        assert!(exits.is_empty(), "{exits:?}");
        if stored {
            drop(shard);
            store.lose();
            shard = open(&store, 2);
            declare_four(&mut shard, &once);
            settle(&mut shard);
        }
        let retired = shard.retire(usize::MAX).expect("few actors");
        assert_eq!(retired.releases, [1, 2, 3], "stored: {stored}");
        assert_eq!(retired.modules, [*lib(1).hash()], "stored: {stored}");
        assert_eq!(asked(&mut shard, pid), int(9), "stored: {stored}");
        let retired = shard.retire(usize::MAX).expect("few actors");
        assert_eq!(retired.modules, [*once.hash()], "stored: {stored}");
    }
}

#[test]
fn a_closure_of_a_module_that_was_forgotten_waits_for_it() {
    let once = once();
    let mut shard = open(&MemoryStore::new(), 0);
    shard.fetching(true);
    shard.hold_module(&once).expect("held");
    let closure = Term::Closure(Box::new(
        Closure::new(*once.hash(), 1, Vec::new()).expect("a closure"),
    ));
    let (pid, records) = called(&mut shard, true, &closure);
    assert_eq!(ended(&shard, &records, pid), int(9));
    let retired = shard.retire(usize::MAX).expect("few actors");
    // With the two modules of `lib` that no release was declared with.
    assert!(retired.modules.contains(once.hash()) && retired.modules.len() == 3);
    let (pid, records) = called(&mut shard, true, &closure);
    assert_eq!(wanted(&records), [*once.hash()]);
    shard.hold_module(&once).expect("held");
    let records = settle(&mut shard);
    assert_eq!(ended(&shard, &records, pid), int(9));
}
