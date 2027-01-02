//! What a shard keeps in its store (contract 06 §5, §6): the rows of a
//! durable actor at each step of its life, and the store that holds
//! everything in memory.
//!
//! The simulation compares the store with the shard after every step of
//! its seeded runs (`tests/simulation.rs`); here the rows are spelled out.

mod common;

use common::vm::*;
use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{
    Config, Exit, OpenError, Priority, Progress, Record, SendError, Shard, SpawnError,
};
use ravm_core::store::{
    MAX_KEY_BYTES, MAX_VALUE_BYTES, MemoryStore, Store, StoreError, is_table, rows,
};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::{Id, Term};

const SOURCE: &str = include_str!("store.rasm");

fn shard_over(store: &MemoryStore, config: Config) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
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

/// Spawns s:`function` from an actor of the shard, durable or not, and
/// gives its Pid.
fn child(shard: &mut Shard, function: &str, arguments: Vec<Term>, durable: bool) -> Id {
    let options = Term::map(vec![(
        atom("durable"),
        atom(if durable { "true" } else { "false" }),
    )])
    .expect("a map");
    let module = shard.atoms().lookup("s").expect("module atom");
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

/// The rows of `table`, in order.
fn table(store: &MemoryStore, table: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    store
        .rows()
        .into_iter()
        .filter(|(name, _, _)| name == table)
        .map(|(_, key, value)| (key, value))
        .collect()
}

/// The rows of actors: all but the shard's own.
fn actors(store: &MemoryStore) -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let mut rows = store.rows();
    rows.retain(|(table, _, _)| table != "meta" && table != "atom");
    rows
}

fn keys(store: &MemoryStore, name: &str) -> Vec<Vec<u8>> {
    table(store, name).into_iter().map(|(key, _)| key).collect()
}

#[test]
fn the_memory_store_is_ordered_and_has_one_transaction() {
    let handle = MemoryStore::new();
    let mut store = handle.clone();
    // A table is there when it has a row; keys are in byte order, a
    // prefix before what it is a prefix of.
    assert_eq!(store.next("t", b""), Ok(None));
    for key in [&b"b"[..], b"a", b"ab", b"a\x00", b"\xff"] {
        store.put("t", key, key).expect("put");
    }
    let mut seen = Vec::new();
    let mut from = Vec::new();
    while let Some((key, value)) = store.next("t", &from).expect("next") {
        assert_eq!(key, value);
        from.clone_from(&key);
        from.push(0);
        seen.push(key);
    }
    assert_eq!(
        seen,
        [&b"a"[..], b"a\x00", b"ab", b"b", b"\xff"].map(<[u8]>::to_vec)
    );
    assert_eq!(store.get("t", b"ab"), Ok(Some(b"ab".to_vec())));
    assert_eq!(store.get("t", b"abc"), Ok(None));
    assert_eq!(store.get("other", b"ab"), Ok(None));
    assert_eq!(
        store.next("t", b"aa").expect("next").expect("a row").0,
        b"ab"
    );
    assert_eq!(store.next("t", b"\xff\x00"), Ok(None));
    assert_eq!(
        store.prev("t", None).expect("prev").expect("a row").0,
        b"\xff"
    );
    assert_eq!(
        store
            .prev("t", Some(b"ab"))
            .expect("prev")
            .expect("a row")
            .0,
        b"a\x00"
    );
    assert_eq!(store.prev("t", Some(b"a")), Ok(None));

    // A put replaces; a delete of what is not there is no error.
    store.put("t", b"a", b"again").expect("put");
    assert_eq!(store.get("t", b"a"), Ok(Some(b"again".to_vec())));
    store.delete("t", b"nothing").expect("delete");
    store.delete("none", b"nothing").expect("delete");
    store.delete("t", b"a").expect("delete");
    assert_eq!(store.get("t", b"a"), Ok(None));

    // A range: from ≤ key < to, and without `to` everything from `from`.
    store.delete_range("t", b"a", Some(b"b")).expect("range");
    assert_eq!(keys(&handle, "t"), [&b"b"[..], b"\xff"].map(<[u8]>::to_vec));
    store.delete_range("t", b"c", Some(b"b")).expect("range");
    assert_eq!(keys(&handle, "t").len(), 2);
    store.delete_range("t", b"c", None).expect("range");
    assert_eq!(keys(&handle, "t"), [b"b".to_vec()]);

    // What is not committed goes with the memory; what is, stays.
    assert!(handle.is_open());
    store.commit().expect("commit");
    assert!(!handle.is_open());
    assert_eq!(handle.commits(), 1);
    let committed = handle.rows();
    store.put("t", b"b", b"changed").expect("put");
    store.put("u", b"new", b"").expect("put");
    store.delete_range("t", b"", None).expect("range");
    assert_eq!(store.get("t", b"b"), Ok(None));
    assert_eq!(store.get("u", b"new"), Ok(Some(Vec::new())));
    handle.lose();
    assert_eq!(handle.rows(), committed);
    assert!(!handle.is_open());

    // What the contract does not allow is refused.
    assert!(is_table("a_table_0") && !is_table("") && !is_table("Table") && !is_table("a-b"));
    assert!(!is_table(&"t".repeat(33)) && is_table(&"t".repeat(32)));
    assert_eq!(store.put("T", b"k", b""), Err(StoreError::Refused));
    assert_eq!(store.put("t", b"", b""), Err(StoreError::Refused));
    assert_eq!(
        store.put("t", &[0; MAX_KEY_BYTES + 1], b""),
        Err(StoreError::Refused)
    );
    assert_eq!(
        store.put("t", b"k", &vec![0; MAX_VALUE_BYTES + 1]),
        Err(StoreError::Refused)
    );
    store
        .put("t", &[0; MAX_KEY_BYTES], &vec![0; MAX_VALUE_BYTES])
        .expect("the largest row");
    assert_eq!(store.get("", b"k"), Err(StoreError::Refused));
    handle.lose();

    // A store that fails: the writes before the failure are in the open
    // transaction, and go with it.
    handle.fail_after(1);
    store
        .put("t", b"x", b"")
        .expect("the last write that succeeds");
    assert_eq!(store.put("t", b"y", b""), Err(StoreError::Failed));
    assert_eq!(store.commit(), Err(StoreError::Failed));
    assert_eq!(store.get("t", b"x"), Ok(Some(Vec::new())));
    handle.lose();
    assert_eq!(handle.rows(), committed);
    store.put("t", b"x", b"").expect("writes again");
}

#[test]
fn a_durable_actor_is_stored_row_by_row() {
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    // A volatile actor that only runs writes nothing.
    let idle = child(&mut shard, "keeper", vec![list(vec![])], false);
    assert_eq!(actors(&store), []);
    // What is committed for it is the shard's own: here an atom or two.
    assert!(table(&store, "meta").len() == 7 && !table(&store, "atom").is_empty());

    // A durable actor that waits for ever: its row, and its continuation.
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let own = keeper.serial.get();
    let state = shard.continuation(keeper).expect("stored");
    assert_eq!(
        actors(&store),
        [
            (
                "actor".to_string(),
                rows::actor(own),
                vec![2, 0, 0, 0, 0, 0]
            ),
            ("state".to_string(), rows::state(own, 0), state.clone()),
        ]
    );
    assert!(!store.is_open());
    let commits = store.commits();

    // A message from outside is stored when it is taken, in a transaction
    // that the host ends.
    shard.send(keeper, &atom("a")).expect("sent");
    shard.send(idle, &atom("a")).expect("sent");
    shard.send(keeper, &int(7)).expect("sent");
    assert!(store.is_open());
    let mailbox = table(&store, "mailbox");
    assert_eq!(
        mailbox
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>(),
        [rows::mailbox(own, 0), rows::mailbox(own, 1)]
    );
    // The stamp, no key, and the document.
    let document = encode_document(&int(7), Context::Storage, usize::MAX).expect("encodes");
    assert_eq!(mailbox[1].1[1], 0);
    assert_eq!(mailbox[1].1[2..], document);
    assert_eq!(mailbox[0].1[..2], mailbox[1].1[..2]);
    shard.check_stored().expect("is what the store holds");
    assert!(shard.persist());
    assert!(!store.is_open());
    assert_eq!(store.commits(), commits + 1);

    // Its turns take them, and the continuation follows.
    settle(&mut shard);
    assert_eq!(table(&store, "mailbox"), []);
    let grown = shard.continuation(keeper).expect("stored");
    assert_ne!(grown, state);
    assert_eq!(table(&store, "state"), [(rows::state(own, 0), grown)]);
    assert!(!store.is_open());

    // An actor that ties itself to it and waits with a timeout.
    shard.advance(10);
    let ties = child(&mut shard, "ties", vec![Term::Pid(keeper), int(50)], true);
    let tied = ties.serial.get();
    assert_eq!(
        store.get("actor", &rows::actor(tied)),
        Ok(Some(vec![2, 1, 1, 60, 0, 0, 0]))
    );
    assert_eq!(keys(&store, "due"), [rows::due(60, tied)]);
    let holder = vec![u8::try_from(tied).expect("a small serial")];
    assert_eq!(table(&store, "name"), [(b"tied".to_vec(), holder)]);
    let relation = table(&store, "relation");
    assert_eq!(relation.len(), 5);
    assert!(relation.contains(&(rows::link(own, ties), Vec::new())));
    assert!(relation.contains(&(rows::link(tied, keeper), Vec::new())));
    assert!(relation.contains(&(rows::relation(tied, rows::NAMED), b"tied".to_vec())));
    let monitor = relation
        .iter()
        .find(|(key, _)| key.starts_with(&rows::relation(tied, rows::MONITOR)))
        .expect("the monitor it holds");
    assert_eq!(monitor.1, rows::id(keeper));
    let watcher = relation
        .iter()
        .find(|(key, _)| key.starts_with(&rows::relation(own, rows::WATCHER)))
        .expect("the monitor on its target");
    assert_eq!(watcher.1, rows::id(ties));
    assert_eq!(table(&store, "volatile"), []);

    // The timeout: it undoes all of it, and then waits for ever.
    assert_eq!(shard.advance(60), 1);
    settle(&mut shard);
    assert_eq!(table(&store, "relation"), []);
    assert_eq!(table(&store, "name"), []);
    assert_eq!(table(&store, "due"), []);
    assert_eq!(
        store.get("actor", &rows::actor(tied)),
        Ok(Some(vec![2, 0, 0, 0, 0, 0]))
    );

    // A volatile actor has rows only for its ties with a durable one.
    let loose = child(&mut shard, "ties", vec![Term::Pid(keeper), int(50)], false);
    let volatile = keys(&store, "volatile");
    assert_eq!(volatile.len(), 2);
    assert!(
        volatile
            .iter()
            .all(|key| key.starts_with(&rows::actor(loose.serial.get())))
    );
    assert_eq!(keys(&store, "relation").len(), 2);
    assert!(
        store
            .get("actor", &rows::actor(loose.serial.get()))
            .expect("get")
            .is_none()
    );
    assert_eq!(table(&store, "name"), []);
    assert_eq!(table(&store, "due"), []);

    // An exit takes its rows and those on the other side with it: the
    // volatile actor's, and then the durable one's, with what was in its
    // mailbox.
    shard.send(keeper, &atom("left")).expect("sent");
    assert!(shard.kill(loose));
    settle(&mut shard);
    assert_eq!(table(&store, "volatile"), []);
    assert_eq!(table(&store, "relation"), []);
    assert_eq!(keys(&store, "actor"), [rows::actor(tied)]);
    assert_eq!(keys(&store, "state"), [rows::state(tied, 0)]);
    assert_eq!(table(&store, "mailbox"), []);
    assert!(shard.continuation(keeper).is_none());

    // The last durable actor ends by itself: nothing of it is left.
    shard.send(ties, &atom("go")).expect("sent");
    settle(&mut shard);
    assert_eq!(actors(&store), []);
    assert!(!store.is_open());
}

#[test]
fn a_large_continuation_is_stored_in_pieces() {
    let store = MemoryStore::new();
    let config = Config {
        actor_words: 1 << 21,
        max_turn_reductions: u64::MAX,
        ..Config::default()
    };
    let mut shard = shard_over(&store, config);
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let own = keeper.serial.get();
    for byte in 1..=3 {
        shard
            .send(keeper, &binary(&vec![byte; 900_000]))
            .expect("sent");
    }
    settle(&mut shard);
    let state = shard.continuation(keeper).expect("stored");
    // The three in its list, and the last of them once more as the
    // message it took.
    assert!(state.len() > 3 * rows::PIECE_BYTES && state.len() < 4 * rows::PIECE_BYTES);
    let pieces = table(&store, "state");
    assert_eq!(
        pieces
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>(),
        (0..4)
            .map(|chunk| rows::state(own, chunk))
            .collect::<Vec<_>>()
    );
    assert!(
        pieces[..3]
            .iter()
            .all(|(_, piece)| piece.len() == rows::PIECE_BYTES)
    );
    assert_eq!(pieces.concat_values(), state);
    // The same bytes in pieces of other sizes are not what is stored.
    assert_eq!(shard.check_stored(), Ok(()));
    let (first, second) = (&pieces[0], &pieces[1]);
    let (front, moved) = first.1.split_at(rows::PIECE_BYTES - 10);
    let mut handle = store.clone();
    handle.put("state", &first.0, front).expect("put");
    handle
        .put("state", &second.0, &[moved, &second.1].concat())
        .expect("put");
    handle.commit().expect("commit");
    assert!(shard.check_stored().is_err());
    handle.put("state", &first.0, &first.1).expect("put");
    handle.put("state", &second.0, &second.1).expect("put");
    handle.commit().expect("commit");
    assert_eq!(shard.check_stored(), Ok(()));

    // A smaller one after it leaves no piece of the larger.
    shard.send(keeper, &atom("drop")).expect("sent");
    settle(&mut shard);
    let state = shard.continuation(keeper).expect("stored");
    assert_eq!(table(&store, "state"), [(rows::state(own, 0), state)]);
}

trait Values {
    fn concat_values(&self) -> Vec<u8>;
}

impl Values for Vec<(Vec<u8>, Vec<u8>)> {
    fn concat_values(&self) -> Vec<u8> {
        self.iter().flat_map(|(_, value)| value.clone()).collect()
    }
}

#[test]
fn a_store_that_fails_stops_the_shard() {
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    assert_eq!(shard.stopped(), None);
    // Records of a transaction that was committed, which nobody has taken
    // yet.
    let (module, boss) = (
        shard.atoms().lookup("s").expect("an atom"),
        shard.atoms().lookup("boss").expect("an atom"),
    );
    let options = Term::map(vec![(atom("durable"), atom("true"))]).expect("a map");
    let arguments = [atom("keeper"), list(vec![list(vec![])]), options];
    shard
        .spawn(module, boss, &arguments, Priority::Normal)
        .expect("spawns");
    while shard.run() != Progress::Idle {}
    assert!(!store.is_open());
    let committed = store.rows();

    // A message whose row is not written is not taken.
    store.fail_after(0);
    assert_eq!(shard.send(keeper, &atom("a")), Err(SendError::Stopped));
    assert_eq!(shard.stopped(), Some(StoreError::Failed));
    assert!(!shard.is_runnable());
    assert!(!shard.request_collection(keeper));
    assert!(shard.continuation(keeper).is_none());
    assert!(shard.check_stored().is_err());
    // From here on the shard does nothing.
    assert!(!shard.persist());
    assert_eq!(shard.run(), Progress::Stopped);
    assert_eq!(shard.send(keeper, &atom("b")), Err(SendError::Stopped));
    let (module, function) = (
        shard.atoms().lookup("s").expect("an atom"),
        shard.atoms().lookup("keeper").expect("an atom"),
    );
    assert_eq!(
        shard.spawn(module, function, &[int(1)], Priority::Normal),
        Err(SpawnError::Stopped)
    );
    assert!(!shard.kill(keeper));
    assert!(!shard.register("name", keeper));
    assert_eq!(shard.advance(1_000), 0);
    // What was committed is still told, and nothing else.
    let records = shard.take_records();
    assert!(
        records
            .iter()
            .any(|record| matches!(record, Record::Spawned { durable: true, .. }))
    );
    assert!(shard.take_records().is_empty());
    // Its memory is dropped, and the store is as its last transaction
    // left it.
    drop(shard);
    store.lose();
    assert_eq!(store.rows(), committed);
}

#[test]
fn a_write_that_fails_in_a_commit_ends_it_there() {
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    shard.send(keeper, &atom("a")).expect("sent");
    assert!(shard.persist());
    let committed = store.rows();
    // The turn that takes the message commits: its first write fails.
    // Nothing of that slice is told, and nothing was committed.
    let commits = store.commits();
    store.fail_after(0);
    let module = shard.atoms().lookup("s").expect("an atom");
    let function = shard.atoms().lookup("keeper").expect("an atom");
    shard
        .spawn(module, function, &[int(1)], Priority::Normal)
        .expect("a volatile actor writes nothing");
    assert_eq!(shard.run(), Progress::Stopped);
    assert_eq!(shard.stopped(), Some(StoreError::Failed));
    assert!(shard.take_records().is_empty());
    assert_eq!(store.commits(), commits);
    drop(shard);
    store.lose();
    assert_eq!(store.rows(), committed);
}

#[test]
fn a_turn_that_is_refused_leaves_no_row_of_its_actor() {
    let store = MemoryStore::new();
    let config = Config {
        max_mailbox_messages: 1,
        ..Config::default()
    };
    let mut shard = shard_over(&store, config);
    let peer = child(&mut shard, "keeper", vec![list(vec![])], false);
    let pusher = child(&mut shard, "pusher", vec![Term::Pid(peer)], true);
    assert_eq!(keys(&store, "actor"), [rows::actor(pusher.serial.get())]);
    // It takes its only message and sends two to a mailbox that holds
    // one: the turn does not commit, and the actor exits with the row of
    // the message it took still there.
    shard.send(pusher, &atom("a")).expect("sent");
    let records = settle(&mut shard);
    assert!(records.iter().any(|record| matches!(
        record,
        Record::Exited { pid, exit: Exit::MailboxFull, .. } if *pid == pusher
    )));
    assert_eq!(actors(&store), []);
}

fn open(store: &MemoryStore, id: u32, atoms: usize) -> Result<Shard, OpenError> {
    let mut table = AtomTable::new(atoms);
    let module = assemble(SOURCE, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    let mut release = Release::new();
    release
        .add(LoadedModule::load(&module, id, &mut table).expect("loads"))
        .expect("a new name");
    Shard::open(
        id,
        Config::default(),
        table,
        release,
        Box::new(store.clone()),
    )
}

fn meta(store: &MemoryStore, name: &str) -> Vec<u8> {
    store
        .get("meta", name.as_bytes())
        .expect("reads")
        .unwrap_or_else(|| panic!("no row {name}"))
}

#[test]
fn an_activation_goes_on_from_what_the_shard_stored_of_itself() {
    let store = MemoryStore::new();
    let mut shard = open(&store, SHARD, 1 << 16).expect("a new store");
    // A new store: the format, the shard, the first incarnation, and a
    // block of each counter, in a transaction that is committed.
    assert!(!store.is_open());
    assert_eq!(shard.incarnation(), 1);
    assert_eq!(meta(&store, "format"), [1]);
    assert_eq!(meta(&store, "shard"), [1]);
    assert_eq!(meta(&store, "incarnation"), [1]);
    assert_eq!(meta(&store, "clock"), [0, 0, 0]);
    let block = rows::number(1 + 4096);
    for counter in ["pids", "references", "capabilities"] {
        assert_eq!(meta(&store, counter), block);
    }
    assert_eq!(shard.next_serials(), [1, 1, 1]);
    assert!(
        table(&store, "atom")
            .iter()
            .any(|(key, _)| key == b"keeper")
    );
    shard.check_stored().expect("is what the store holds");

    // It issues serials, learns an atom and is told the time.
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], false);
    shard
        .send(keeper, &atom("never_seen_before"))
        .expect("sent");
    shard.advance(77);
    settle(&mut shard);
    assert_eq!(meta(&store, "clock"), [77, 0, 0]);
    assert!(
        store
            .get("atom", b"never_seen_before")
            .expect("reads")
            .is_some()
    );
    let issued = shard.next_serials();
    assert_eq!(issued, [3, 1, 1]);

    // The next life: one incarnation on, at the stored time, with the
    // atom, and with no serial that the first may have issued.
    drop(shard);
    store.lose();
    let mut shard = open(&store, SHARD, 1 << 16).expect("the store of this shard");
    assert_eq!(shard.incarnation(), 2);
    assert_eq!(meta(&store, "incarnation"), [2]);
    assert_eq!(shard.now(), 77);
    assert!(shard.atoms().lookup("never_seen_before").is_some());
    assert_eq!(shard.next_serials(), [4097, 4097, 4097]);
    assert_eq!(meta(&store, "pids"), rows::number(4097 + 4096));
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], false);
    assert_eq!(keeper.serial.get(), 4098);
    shard.check_stored().expect("is what the store holds");
}

#[test]
fn a_store_that_cannot_be_the_shards_is_refused_and_not_written() {
    let store = MemoryStore::new();
    drop(open(&store, SHARD, 1 << 16).expect("a new store"));
    let good = store.rows();
    // What is done to the store, and what the activation says of it.
    type Damage = fn(&mut MemoryStore);
    let cases: [(Damage, OpenError); 12] = [
        (
            // A format after the newest of any build of these tests.
            |store| store.put("meta", b"format", &[6]).expect("put"),
            OpenError::Format(6),
        ),
        (
            // A capability whose name is no text, and one of no name.
            |store| {
                store
                    .put("capability", &rows::actor(1), &[0xff])
                    .expect("put")
            },
            OpenError::Capability,
        ),
        (
            |store| store.put("capability", &rows::actor(1), b"").expect("put"),
            OpenError::Capability,
        ),
        (
            |store| store.delete("meta", b"format").expect("delete"),
            OpenError::Meta("format"),
        ),
        (
            |store| store.delete("meta", b"incarnation").expect("delete"),
            OpenError::Meta("incarnation"),
        ),
        (
            // Not minimal.
            |store| store.put("meta", b"references", &[0x81, 0]).expect("put"),
            OpenError::Meta("references"),
        ),
        (
            |store| store.put("meta", b"clock", &[1, 2]).expect("put"),
            OpenError::Meta("clock"),
        ),
        (
            |store| store.put("atom", &[0xff, 0xfe], &[]).expect("put"),
            OpenError::Atom,
        ),
        (
            |store| store.put("atom", b"valued", &[1]).expect("put"),
            OpenError::Atom,
        ),
        (
            // A bound beyond what a Pid can be.
            |store| {
                store
                    .put("meta", b"pids", &rows::number(u64::MAX))
                    .expect("put")
            },
            OpenError::Meta("pids"),
        ),
        (
            |store| {
                store
                    .put("meta", b"shard", &rows::number(1 << 40))
                    .expect("put")
            },
            OpenError::Meta("shard"),
        ),
        (
            // More messages than can have been counted.
            |store| {
                store
                    .put("meta", b"clock", &rows::clock((0, u64::MAX, 0)))
                    .expect("put")
            },
            OpenError::Meta("clock"),
        ),
    ];
    for (damage, error) in cases {
        let mut handle = store.clone();
        damage(&mut handle);
        handle.commit().expect("commit");
        let damaged = store.rows();
        assert_eq!(open(&store, SHARD, 1 << 16).err(), Some(error));
        assert!(!store.is_open(), "{error}");
        assert_eq!(store.rows(), damaged, "{error}");
        // Put right again.
        handle.delete_range("meta", b"", None).expect("range");
        handle.delete_range("atom", b"", None).expect("range");
        handle.delete_range("actor", b"", None).expect("range");
        handle.delete_range("capability", b"", None).expect("range");
        for (table, key, value) in &good {
            handle.put(table, key, value).expect("put");
        }
        handle.commit().expect("commit");
    }
    // A bound at the end of its counter, from which nothing is issued,
    // and the most messages that can have been counted, are a shard's.
    let fresh = MemoryStore::new();
    drop(open(&fresh, SHARD, 1 << 16).expect("a new store"));
    let mut handle = fresh.clone();
    handle
        .put("meta", b"pids", &rows::number(ravm_core::word::MAX_PAYLOAD))
        .expect("put");
    handle
        .put("meta", b"clock", &rows::clock((0, u64::MAX / 2, 0)))
        .expect("put");
    handle.commit().expect("commit");
    let mut shard = open(&fresh, SHARD, 1 << 16).expect("the shard's store");
    assert_eq!(shard.id(), SHARD);
    // A value has 1 MiB and 1,024 bytes at most (contract 06 §2.1).
    assert_eq!(ravm_core::store::MAX_VALUE_BYTES, 1_049_600);
    let elsewhere = open(&MemoryStore::new(), SHARD + 6, 1 << 16).expect("a new store");
    assert_eq!(elsewhere.id(), SHARD + 6);
    // Nothing is left to reserve for a counter at its end: it is not a
    // reason to write.
    assert!(shard.persist());
    let commits = fresh.commits();
    assert!(shard.persist());
    assert_eq!(fresh.commits(), commits);
    assert_eq!(shard.check_stored(), Ok(()));
    // The store of another shard, and more atoms than the table takes.
    assert_eq!(
        open(&store, SHARD + 1, 1 << 16).err(),
        Some(OpenError::Shard(1))
    );
    let mut handle = store.clone();
    for extra in 0..300 {
        handle
            .put("atom", format!("extra_{extra}").as_bytes(), &[])
            .expect("put");
    }
    handle.commit().expect("commit");
    assert_eq!(open(&store, SHARD, 200).err(), Some(OpenError::Atoms));
    // A store that fails while it is read or written.
    store.fail_after(3);
    assert_eq!(
        open(&MemoryStore::new(), SHARD, 1 << 16).map(|_| ()),
        Ok(())
    );
    assert_eq!(
        open(&store, SHARD, 1 << 16).err(),
        Some(OpenError::Store(StoreError::Failed))
    );
    store.lose();
    assert!(open(&store, SHARD, 1 << 16).is_ok());
}

#[test]
fn a_turn_that_needs_more_serials_than_are_reserved_goes_on() {
    // More references in one turn than two blocks hold.
    let run = |store: Option<&MemoryStore>| {
        let config = Config {
            max_turn_reductions: u64::MAX,
            ..Config::default()
        };
        let mut shard = match store {
            Some(store) => shard_over(store, config),
            None => {
                let Vm { atoms, release } = vm(&[SOURCE]);
                Shard::new(SHARD, config, atoms, release)
            }
        };
        let module = shard.atoms().lookup("s").expect("an atom");
        let function = shard.atoms().lookup("refs").expect("an atom");
        let pid = shard
            .spawn(module, function, &[int(10_000)], Priority::Normal)
            .expect("spawns");
        let records = settle(&mut shard);
        let last = records
            .iter()
            .find_map(|record| match record {
                Record::Exited {
                    pid: exited,
                    exit: Exit::Raised { reason, .. },
                    remains,
                } if *exited == pid => remains.arena().export(*reason, shard.atoms()),
                _ => None,
            })
            .expect("it ended with its last reference");
        (last, shard.next_serials())
    };
    let store = MemoryStore::new();
    let stored = run(Some(&store));
    assert_eq!(stored, run(None));
    assert_eq!(stored.1, [2, 10_001, 1]);
    // Every block was in a committed transaction before a serial of it
    // was issued: the stored bound is beyond the last.
    let [bound] = rows::numbers::<1>(&meta(&store, "references")).expect("a number");
    assert!(bound > 10_000 && bound <= 10_001 + 4096, "{bound}");

    // A reservation that cannot be written stops the shard, and the actor
    // does not go on.
    let store = MemoryStore::new();
    let mut shard = shard_over(
        &store,
        Config {
            max_turn_reductions: u64::MAX,
            ..Config::default()
        },
    );
    let module = shard.atoms().lookup("s").expect("an atom");
    let function = shard.atoms().lookup("refs").expect("an atom");
    shard
        .spawn(module, function, &[int(10_000)], Priority::Normal)
        .expect("spawns");
    store.fail_after(0);
    while shard.run() == Progress::More {}
    assert_eq!(shard.stopped(), Some(StoreError::Failed));
    assert!(shard.next_serials()[1] <= 4097);
    assert!(shard.take_records().is_empty());
    // Nor in a handler: the actor is not told of the failure, and is
    // where it was.
    let store = MemoryStore::new();
    let mut shard = shard_over(
        &store,
        Config {
            max_turn_reductions: u64::MAX,
            ..Config::default()
        },
    );
    let module = shard.atoms().lookup("s").expect("an atom");
    let function = shard.atoms().lookup("careful").expect("an atom");
    shard
        .spawn(module, function, &[int(10_000)], Priority::Normal)
        .expect("spawns");
    store.fail_after(0);
    while shard.run() == Progress::More {}
    assert_eq!(shard.stopped(), Some(StoreError::Failed));
    assert_eq!(shard.actors(), 1);
}

#[test]
fn a_block_is_reserved_ahead_where_nothing_else_is_written() {
    // Volatile actors only, and no time: nothing but the bounds is ever
    // written.
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    let (module, function) = (
        shard.atoms().lookup("s").expect("an atom"),
        shard.atoms().lookup("refs").expect("an atom"),
    );
    let spawn = |shard: &mut Shard| shard.spawn(module, function, &[int(1)], Priority::Normal);
    let block = |store: &MemoryStore| {
        let [bound] = rows::numbers::<1>(&meta(store, "pids")).expect("a number");
        bound
    };
    assert_eq!(block(&store), 4097);
    // Half a block of spawns, each run to its end: half a block is left,
    // which is not less than half.
    for _ in 0..2_048 {
        spawn(&mut shard).expect("spawns");
        settle(&mut shard);
    }
    assert_eq!(block(&store), 4097);
    // One more, and less than half is.
    spawn(&mut shard).expect("spawns");
    settle(&mut shard);
    assert_eq!(block(&store), 4097 + 4096);
    for _ in 0..51 {
        spawn(&mut shard).expect("spawns");
        settle(&mut shard);
    }
    assert!(!store.is_open());
    // So the spawns from outside that follow find serials without a
    // transaction of their own, for more than the rest of the first
    // block.
    let commits = store.commits();
    for _ in 0..2_100 {
        spawn(&mut shard).expect("spawns");
    }
    assert_eq!(store.commits(), commits);
    assert!(shard.next_serials()[0] > 4097);
    settle(&mut shard);

    // A store that fails when a spawn from outside needs a block: the
    // shard has stopped, and the spawn says so.
    let store = MemoryStore::new();
    let mut shard = shard_over(
        &store,
        Config {
            max_actors: 10_000,
            ..Config::default()
        },
    );
    store.fail_after(0);
    let mut refused = None;
    for _ in 0..5_000 {
        if let Err(error) = spawn(&mut shard) {
            refused = Some(error);
            break;
        }
    }
    assert_eq!(refused, Some(SpawnError::Stopped));
    assert_eq!(shard.stopped(), Some(StoreError::Failed));
}

#[test]
fn no_serial_is_issued_past_the_bound_where_none_can_be_reserved() {
    let store = MemoryStore::new();
    let mut shard = shard_over(
        &store,
        Config {
            max_actors: 10_000,
            ..Config::default()
        },
    );
    let (module, keeper, ties) = (
        shard.atoms().lookup("s").expect("an atom"),
        shard.atoms().lookup("keeper").expect("an atom"),
        shard.atoms().lookup("ties").expect("an atom"),
    );
    let spawn = |shard: &mut Shard, function: u32, arguments: &[Term]| {
        shard.spawn(module, function, arguments, Priority::Normal)
    };
    // An actor is killed that another is linked with: until that one is
    // told, the shard is not settled, and no transaction can end.
    let peer = spawn(&mut shard, keeper, &[list(vec![])]).expect("spawns");
    spawn(&mut shard, ties, &[Term::Pid(peer), atom("infinity")]).expect("spawns");
    settle(&mut shard);
    assert!(shard.kill(peer));
    assert!(!shard.is_settled());
    // Nor is the time that the shard is told written before it is.
    shard.advance(5);
    assert!(!shard.persist());
    // The spawns from outside take what is reserved, and then there is
    // no serial.
    let [bound] = rows::numbers::<1>(&meta(&store, "pids")).expect("a number");
    let mut spawned = 0;
    let refused = loop {
        match spawn(&mut shard, keeper, &[list(vec![])]) {
            Ok(_) => spawned += 1,
            Err(error) => break error,
        }
        assert!(spawned < 5_000);
    };
    assert_eq!(refused, SpawnError::SystemLimit);
    assert_eq!(shard.next_serials()[0], bound);
    assert_eq!(shard.stopped(), None);
    // Settled, it reserves the next block.
    settle(&mut shard);
    spawn(&mut shard, keeper, &[list(vec![])]).expect("spawns");
}

#[test]
fn a_mailbox_is_held_against_what_a_turn_sends_whether_its_actor_is_in_memory_or_not() {
    let store = MemoryStore::new();
    let config = Config {
        max_mailbox_messages: 1,
        max_loaded: 0,
        ..Config::default()
    };
    let mut shard = shard_over(&store, config);
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let pusher = child(&mut shard, "pusher", vec![Term::Pid(keeper)], false);
    assert_eq!((shard.actors(), shard.in_memory()), (2, 1));
    // Two messages in one turn to a mailbox of one.
    shard.send(pusher, &int(1)).expect("sent");
    let records = settle(&mut shard);
    assert!(records.iter().any(|record| matches!(
        record,
        Record::Exited { pid, exit: Exit::MailboxFull, .. } if *pid == pusher
    )));
    assert_eq!(shard.mailbox(keeper), Some(0));
}

#[test]
fn a_row_that_is_not_what_the_shard_holds_is_found() {
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    assert!(shard.persist());
    assert_eq!(shard.check_stored(), Ok(()));
    // Each row is put in place of the one that is there, found, and put
    // back.
    let wrong = |shard: &Shard, table: &str, key: &[u8], value: &[u8]| {
        let mut handle = store.clone();
        let good = store.get(table, key).expect("reads").expect("a row");
        handle.put(table, key, value).expect("put");
        handle.commit().expect("commit");
        let found = shard.check_stored();
        handle.put(table, key, &good).expect("put");
        handle.commit().expect("commit");
        assert!(found.is_err(), "{table} {key:?}");
        assert_eq!(shard.check_stored(), Ok(()));
    };
    // A bound that is not the one the shard has reserved.
    wrong(&shard, "meta", b"pids", &rows::number(5));
    // Another format, another shard, another life: each by itself.
    wrong(&shard, "meta", b"format", &rows::number(2));
    wrong(
        &shard,
        "meta",
        b"shard",
        &rows::number(u64::from(SHARD) + 1),
    );
    let life = store.get("meta", b"incarnation").expect("reads");
    let [life] = rows::numbers(&life.expect("a row")).expect("a number");
    wrong(&shard, "meta", b"incarnation", &rows::number(life + 1));
    // A piece of a continuation that is not there in full.
    wrong(&shard, "state", &rows::state(keeper.serial.get(), 0), &[]);
    wrong(&shard, "meta", b"clock", &rows::clock((7, 7, 7)));
    // The clock is the one that was last written, also while the shard
    // has a later time that it has not written yet.
    shard.advance(5);
    assert_eq!(shard.check_stored(), Ok(()));
    wrong(&shard, "meta", b"clock", &rows::clock((7, 7, 7)));
}

/// The rows of a channel (contract 08 §7): a record for another shard
/// under its position, the mark of a sender, and the format that says
/// there are such rows.
#[test]
fn a_channel_is_stored_record_by_record() {
    use ravm_core::channel;
    const PEER: u32 = SHARD + 1;
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    let far = Id::new(PEER, 9).expect("a pid");
    let document =
        |term: &Term| encode_document(term, Context::Channel, usize::MAX).expect("encodes");
    let durable = child(&mut shard, "pusher", vec![Term::Pid(far)], true);
    let volatile = child(&mut shard, "pusher", vec![Term::Pid(far)], false);
    assert_eq!(
        (table(&store, "outbox"), meta(&store, "format")),
        (vec![], vec![1])
    );

    // What a volatile actor sends has no row.
    shard.send(volatile, &int(7)).expect("is taken");
    settle(&mut shard);
    assert_eq!(shard.channels(), [PEER]);
    assert_eq!(
        (table(&store, "outbox"), meta(&store, "format")),
        (vec![], vec![1])
    );

    // What a durable actor sends has one, in the transaction of its
    // turn: and so has then what stands in front of it. The key is the
    // receiving shard and the position, the value the kind (a message),
    // the serial of the receiver and the document behind its length.
    shard.send(durable, &atom("ok")).expect("is taken");
    settle(&mut shard);
    let key = |number: u64| {
        [
            &PEER.to_be_bytes()[..],
            &1u64.to_be_bytes(),
            &number.to_be_bytes(),
        ]
        .concat()
    };
    let value = |term: &Term| {
        let document = document(term);
        let length = u8::try_from(document.len()).expect("short");
        [&[0x01, 9, length][..], &document].concat()
    };
    assert_eq!(
        table(&store, "outbox"),
        [
            (key(1), value(&int(7))),
            (key(2), value(&int(7))),
            (key(3), value(&atom("ok"))),
            (key(4), value(&atom("ok"))),
        ]
    );
    assert_eq!(key(3), rows::outbox(PEER, (1, 3)));
    assert_eq!(value(&int(7)), channel::message(9, &document(&int(7))));
    // A store with a row of a channel has the format of channels.
    assert_eq!(meta(&store, "format"), [2]);

    // An answer deletes what it covers, with the next commit.
    shard.acked(PEER, (1, 2)).expect("an answer");
    assert!(shard.persist());
    assert_eq!(keys(&store, "outbox"), [key(3), key(4)]);

    // A batch of that shard leaves its mark: the sender, and the
    // position of the last record that was applied.
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let mut batch = channel::head(PEER, SHARD, 2);
    for number in [4, 6] {
        let body = channel::message(keeper.serial.get(), &document(&int(number)));
        channel::push(&mut batch, (3, number.unsigned_abs()), &body);
    }
    assert_eq!(table(&store, "inbox"), []);
    let before = table(&store, "state");
    shard.deliver(&batch).expect("is taken");
    settle(&mut shard);
    // The keeper has what was sent: its continuation is another.
    assert_ne!(table(&store, "state"), before);
    assert_eq!(
        table(&store, "inbox"),
        [(PEER.to_be_bytes().to_vec(), vec![3, 6])]
    );
    assert_eq!(rows::peer(PEER), PEER.to_be_bytes());
    assert_eq!(rows::mark((3, 6)), [3, 6]);
    assert_eq!(keys(&store, "mailbox").len(), 0);
    assert_eq!(shard.mailbox(keeper), Some(0));

    // A row that is not what the shard holds is found.
    let wrong = |shard: &Shard, table: &str, key: &[u8], value: Option<&[u8]>| {
        let mut handle = store.clone();
        let good = store.get(table, key).expect("reads");
        match value {
            Some(value) => handle.put(table, key, value).expect("put"),
            None => handle.delete(table, key).expect("delete"),
        }
        handle.commit().expect("commit");
        let found = shard.check_stored();
        match &good {
            Some(good) => handle.put(table, key, good).expect("put"),
            None => handle.delete(table, key).expect("delete"),
        }
        handle.commit().expect("commit");
        assert!(found.is_err(), "{table} {key:?}");
        assert_eq!(shard.check_stored(), Ok(()));
    };
    wrong(&shard, "outbox", &key(3), None);
    wrong(&shard, "outbox", &key(3), Some(&value(&int(7))));
    wrong(&shard, "outbox", &key(5), Some(&value(&int(7))));
    wrong(
        &shard,
        "outbox",
        &rows::outbox(PEER + 1, (1, 3)),
        Some(&value(&int(7))),
    );
    wrong(&shard, "inbox", &rows::peer(PEER), None);
    wrong(
        &shard,
        "inbox",
        &rows::peer(PEER),
        Some(&rows::mark((3, 5))),
    );
    wrong(&shard, "meta", b"format", Some(&rows::number(1)));

    // The next life has the mark, and holds the records again.
    drop(shard);
    let mut shard = shard_over(&store, Config::default());
    settle(&mut shard);
    assert_eq!(shard.channels(), [PEER]);
    shard.deliver(&batch).expect("is taken");
    let records = settle(&mut shard);
    assert!(records.iter().any(|record| matches!(
        record,
        Record::Applied {
            peer: PEER,
            mark: (3, 6)
        }
    )));
    assert_eq!(
        table(&store, "inbox"),
        [(PEER.to_be_bytes().to_vec(), vec![3, 6])]
    );
}

/// The rows of what an actor has with actors of another shard (contract
/// 08 §7.3): its links and monitors as those within the shard, the
/// monitors that are held on it under their references of the other
/// shard, and the unlinks that are not answered yet. A volatile actor
/// has a row for each, since the other shard must be told when it is
/// lost.
#[test]
fn the_ties_with_actors_of_another_shard_are_stored_row_by_row() {
    use ravm_core::channel::{self, Body};
    const PEER: u32 = SHARD + 1;
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    let id = |serial| Id::new(PEER, serial).expect("an id");
    let far = id(9);
    let batch = |first: u64, bodies: &[Body]| {
        let mut batch = channel::head(PEER, SHARD, bodies.len());
        for (number, body) in (first..).zip(bodies) {
            channel::push(&mut batch, (1, number), &body.encode());
        }
        batch
    };
    // A row is put in place of the one that is there, or where none is,
    // found, and taken back.
    let wrong = |shard: &Shard, table: &str, key: &[u8], value: Option<&[u8]>| {
        let mut handle = store.clone();
        let good = store.get(table, key).expect("reads");
        match value {
            Some(value) => handle.put(table, key, value).expect("put"),
            None => handle.delete(table, key).expect("delete"),
        }
        handle.commit().expect("commit");
        let found = shard.check_stored();
        match &good {
            Some(good) => handle.put(table, key, good).expect("put"),
            None => handle.delete(table, key).expect("delete"),
        }
        handle.commit().expect("commit");
        assert!(found.is_err(), "{table} {key:?}");
        assert_eq!(shard.check_stored(), Ok(()));
    };

    let tied = child(
        &mut shard,
        "ties",
        vec![Term::Pid(far), atom("infinity")],
        true,
    );
    let own = tied.serial.get();
    let tail = [&PEER.to_be_bytes()[..], &9u64.to_be_bytes()].concat();
    let key = |kind: u8| [&own.to_be_bytes()[..], &[kind], &tail].concat();
    assert_eq!(rows::link(own, far), key(0x01));
    let relation = table(&store, "relation");
    assert_eq!(relation.len(), 3, "a link, a monitor and a name");
    assert!(relation.contains(&(key(0x01), vec![])));
    let monitor = relation
        .iter()
        .find(|(key, _)| key.starts_with(&rows::relation(own, rows::MONITOR)))
        .expect("the monitor it holds");
    assert_eq!(monitor.1, rows::id(far));

    // A link and a monitor of actors of the other shard: the monitor is
    // under the reference of its holder, which is one of that shard.
    let asked = [
        Body::Monitor {
            reference: 77,
            from: 9,
            to: own,
        },
        Body::Link { from: 4, to: own },
    ];
    shard.deliver(&batch(1, &asked)).expect("is taken");
    settle(&mut shard);
    let watcher = [
        &own.to_be_bytes()[..],
        &[0x03],
        &PEER.to_be_bytes(),
        &77u64.to_be_bytes(),
    ]
    .concat();
    assert_eq!(rows::watcher(own, id(77)), watcher);
    assert_eq!(store.get("relation", &watcher), Ok(Some(rows::id(far))));
    assert_eq!(
        store.get("relation", &rows::link(own, id(4))),
        Ok(Some(vec![]))
    );
    assert_eq!(table(&store, "relation").len(), 5);
    // A reference holds one monitor: a second under it changes nothing.
    let again = Body::Monitor {
        reference: 77,
        from: 8,
        to: own,
    };
    shard.deliver(&batch(3, &[again])).expect("is taken");
    settle(&mut shard);
    assert_eq!(store.get("relation", &watcher), Ok(Some(rows::id(far))));
    wrong(&shard, "relation", &watcher, None);
    wrong(&shard, "relation", &watcher, Some(&rows::id(id(8))));
    wrong(
        &shard,
        "relation",
        &rows::watcher(own, id(78)),
        Some(&rows::id(far)),
    );
    wrong(&shard, "relation", &rows::link(own, id(4)), None);
    wrong(&shard, "relation", &rows::link(own, id(5)), Some(&[]));

    // It removes its link and its monitor: what is left of them is that
    // the other shard has an unlink to answer, and how many.
    shard.send(tied, &atom("undo")).expect("is taken");
    settle(&mut shard);
    assert_eq!(rows::unlinks(own, far), key(0x05));
    let relation = table(&store, "relation");
    assert_eq!(relation.len(), 3);
    assert!(relation.contains(&(key(0x05), vec![1])));
    assert!(!relation.contains(&(key(0x01), vec![])));
    wrong(&shard, "relation", &key(0x05), None);
    wrong(&shard, "relation", &key(0x05), Some(&[2]));
    wrong(&shard, "relation", &rows::unlinks(own, id(4)), Some(&[1]));
    // The answer.
    shard
        .deliver(&batch(4, &[Body::Unlinked { from: 9, to: own }]))
        .expect("is taken");
    settle(&mut shard);
    assert_eq!(store.get("relation", &key(0x05)), Ok(None));
    assert_eq!(table(&store, "volatile"), []);

    // A volatile actor has the same rows in the table of its own, also
    // for what an actor of the other shard has with it; and no count of
    // unlinks, which nobody needs after it is lost.
    let loose = child(
        &mut shard,
        "ties",
        vec![Term::Pid(far), atom("infinity")],
        false,
    );
    let own = loose.serial.get();
    let asked = [
        Body::Monitor {
            reference: 78,
            from: 9,
            to: own,
        },
        Body::Link { from: 4, to: own },
    ];
    shard.deliver(&batch(5, &asked)).expect("is taken");
    settle(&mut shard);
    let volatile = table(&store, "volatile");
    assert_eq!(volatile.len(), 4);
    assert!(volatile.contains(&(rows::link(own, far), vec![])));
    assert!(volatile.contains(&(rows::link(own, id(4)), vec![])));
    assert!(volatile.contains(&(rows::watcher(own, id(78)), rows::id(far))));
    assert!(volatile.iter().any(|(key, value)| {
        key.starts_with(&rows::relation(own, rows::MONITOR)) && *value == rows::id(far)
    }));
    wrong(&shard, "volatile", &rows::watcher(own, id(78)), None);
    wrong(&shard, "volatile", &rows::link(own, far), None);
    wrong(&shard, "volatile", &rows::link(own, id(5)), Some(&[]));
    shard.send(loose, &atom("undo")).expect("is taken");
    settle(&mut shard);
    let volatile = keys(&store, "volatile");
    assert_eq!(
        volatile,
        [rows::link(own, id(4)), rows::watcher(own, id(78))]
    );
    wrong(&shard, "volatile", &rows::unlinks(own, far), Some(&[1]));

    // An exit takes the rows with it, and tells the other shard.
    let before = table(&store, "outbox").len();
    assert!(shard.kill(loose));
    settle(&mut shard);
    assert_eq!(table(&store, "volatile"), []);
    assert_eq!(table(&store, "outbox").len(), before + 2);
    assert!(shard.kill(tied));
    settle(&mut shard);
    assert_eq!(table(&store, "relation"), []);
    assert_eq!(table(&store, "outbox").len(), before + 4);
}

#[test]
fn the_pieces_of_an_actor_in_its_turn_are_held_to_their_sizes() {
    // One reduction in a slice, so that a turn can be looked at.
    let store = MemoryStore::new();
    let config = Config {
        actor_slice: 1,
        shard_slice: 1,
        ..Config::default()
    };
    let mut shard = shard_over(&store, config);
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    shard.send(keeper, &int(1)).expect("sent");
    // In its turn the actor is not what its continuation says, which is
    // then held to what a continuation is stored as (contract 06 §5.4).
    while shard.memory().0 == 0 {
        assert_eq!(shard.run(), Progress::More);
    }
    assert_eq!(shard.check_stored(), Ok(()));
    let key = rows::state(keeper.serial.get(), 0);
    let good = store.get("state", &key).expect("reads").expect("a piece");
    let mut handle = store.clone();
    handle.put("state", &key, &[]).expect("put");
    handle.commit().expect("commit");
    assert!(shard.check_stored().is_err());
    handle.put("state", &key, &good).expect("put");
    handle.commit().expect("commit");
    assert_eq!(shard.check_stored(), Ok(()));
    settle(&mut shard);
}

/// A store that counts the ranges it is asked to delete.
#[derive(Debug)]
struct Ranges(MemoryStore, std::rc::Rc<std::cell::Cell<u64>>);

/// A store whose reads fail once it is told so.
#[derive(Debug)]
struct Unread(MemoryStore, std::rc::Rc<std::cell::Cell<bool>>);

impl Unread {
    fn read<T>(&self, read: Result<T, StoreError>) -> Result<T, StoreError> {
        if self.1.get() {
            Err(StoreError::Failed)
        } else {
            read
        }
    }
}

impl Store for Unread {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.read(self.0.get(table, key))
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.0.put(table, key, value)
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.0.delete(table, key)
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.0.delete_range(table, from, to)
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<ravm_core::store::Row>, StoreError> {
        self.read(self.0.next(table, from))
    }

    fn prev(
        &self,
        table: &str,
        before: Option<&[u8]>,
    ) -> Result<Option<ravm_core::store::Row>, StoreError> {
        self.read(self.0.prev(table, before))
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        self.0.commit()
    }
}

#[test]
fn a_read_that_fails_stops_the_shard() {
    let store = MemoryStore::new();
    let fails = std::rc::Rc::new(std::cell::Cell::new(false));
    let Vm { atoms, release } = vm(&[SOURCE]);
    let config = Config {
        max_loaded: 0,
        ..Config::default()
    };
    let unread = Unread(store.clone(), fails.clone());
    let mut shard =
        Shard::open(SHARD, config, atoms, release, Box::new(unread)).expect("activates");
    assert_eq!(shard.id(), SHARD);
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let volatile = child(&mut shard, "keeper", vec![list(vec![])], false);
    assert!(shard.persist());
    assert_eq!((shard.actors(), shard.in_memory()), (2, 1));
    // The actor is in the store only: to take a message it is read.
    fails.set(true);
    assert_eq!(shard.send(keeper, &int(1)), Err(SendError::Stopped));
    assert_eq!(shard.stopped(), Some(StoreError::Failed));
    assert_eq!(shard.run(), Progress::Stopped);
    // Nor is one that is in memory ended on a shard that has stopped.
    assert!(!shard.kill(volatile));
    assert_eq!(shard.actors(), 2);
    // It stays stopped when the store reads again.
    fails.set(false);
    assert_eq!(shard.send(keeper, &int(1)), Err(SendError::Stopped));
    assert_eq!(table(&store, "mailbox"), []);
}

impl Store for Ranges {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.get(table, key)
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.0.put(table, key, value)
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.0.delete(table, key)
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.1.set(self.1.get() + 1);
        self.0.delete_range(table, from, to)
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<ravm_core::store::Row>, StoreError> {
        self.0.next(table, from)
    }

    fn prev(
        &self,
        table: &str,
        before: Option<&[u8]>,
    ) -> Result<Option<ravm_core::store::Row>, StoreError> {
        self.0.prev(table, before)
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        self.0.commit()
    }
}

#[test]
fn no_range_is_deleted_in_which_no_row_can_be() {
    let store = MemoryStore::new();
    let ranges = std::rc::Rc::new(std::cell::Cell::new(0));
    let Vm { atoms, release } = vm(&[SOURCE]);
    let counting = Ranges(store.clone(), ranges.clone());
    let mut shard = Shard::open(SHARD, Config::default(), atoms, release, Box::new(counting))
        .expect("activates");
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let volatile = child(&mut shard, "keeper", vec![list(vec![])], false);
    assert!(shard.persist());
    // A turn that leaves the continuation in as many pieces as it was
    // in has no piece to delete, and neither has a turn of a volatile
    // actor, or its end when it has no row.
    let before = ranges.get();
    for to in [keeper, volatile, keeper] {
        shard.send(to, &int(1)).expect("sent");
        settle(&mut shard);
    }
    assert!(shard.kill(volatile));
    settle(&mut shard);
    assert!(shard.persist());
    assert_eq!(ranges.get(), before);
    assert_eq!(shard.actors(), 1);
}

#[test]
fn a_durable_actor_from_outside_is_stored_within_what_a_turn_may_spend() {
    // What it costs to write the continuation of a keeper that begins.
    let spawn = |reductions: u64| {
        let store = MemoryStore::new();
        let config = Config {
            max_turn_reductions: reductions,
            ..Config::default()
        };
        let mut shard = shard_over(&store, config);
        let (module, keeper) = (
            shard.atoms().lookup("s").expect("an atom"),
            shard.atoms().lookup("keeper").expect("an atom"),
        );
        let kept = list((0..40).map(int).collect());
        let spawned = shard.spawn_durable(module, keeper, &[kept], Priority::Normal, true);
        (
            spawned.map(|_| ()),
            shard.actors(),
            table(&store, "state").len(),
        )
    };
    let needed = (1..10_000)
        .find(|reductions| spawn(*reductions).0.is_ok())
        .expect("it is stored for less");
    assert!(needed > 1, "{needed}");
    assert_eq!(spawn(needed), (Ok(()), 1, 1));
    // With any less it is not there, and nothing of it is stored.
    for reductions in 1..needed {
        assert_eq!(
            spawn(reductions),
            (Err(SpawnError::SystemLimit), 0, 0),
            "{reductions}"
        );
    }
}

#[test]
fn records_of_what_needed_no_transaction_outlast_a_stop() {
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    assert!(shard.persist());
    // A volatile actor runs to its end: nothing is written for it, and
    // the shard has nothing open.
    let (module, function) = (
        shard.atoms().lookup("s").expect("an atom"),
        shard.atoms().lookup("refs").expect("an atom"),
    );
    let pid = shard
        .spawn(module, function, &[int(1)], Priority::Normal)
        .expect("spawns");
    while shard.run() != Progress::Idle {}
    assert!(shard.persist() && !store.is_open());
    // Then the store fails. What had happened before is still told.
    store.fail_after(0);
    assert_eq!(shard.send(keeper, &int(1)), Err(SendError::Stopped));
    let records = shard.take_records();
    assert!(
        records
            .iter()
            .any(|record| matches!(record, Record::Exited { pid: exited, .. } if *exited == pid))
    );
}

#[test]
fn the_store_in_memory_does_what_every_store_must() {
    let store = MemoryStore::new();
    ravm_core::conformance::store(&mut || {
        store.lose();
        Ok(Box::new(store.clone()))
    })
    .expect("conforms");
    assert!(!store.is_open());
}
