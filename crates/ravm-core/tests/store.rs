//! What a shard keeps in its store (contract 06 §5, §6): the rows of a
//! durable actor at each step of its life, and the store that holds
//! everything in memory.
//!
//! The simulation compares the store with the shard after every step of
//! its seeded runs (`tests/simulation.rs`); here the rows are spelled out.

mod common;

use common::vm::*;
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, SendError, Shard, SpawnError};
use ravm_core::store::{
    MAX_KEY_BYTES, MAX_VALUE_BYTES, MemoryStore, Store, StoreError, is_table, rows,
};
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::{Id, Term};

const SOURCE: &str = include_str!("store.rasm");

fn shard_over(store: &MemoryStore, config: Config) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
    Shard::new(SHARD, config, atoms, release)
        .with_store(Box::new(store.clone()))
        .expect("an empty store")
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
    assert_eq!(store.rows(), []);
    assert_eq!(store.commits(), 0);

    // A durable actor that waits for ever: its row, and its continuation.
    let keeper = child(&mut shard, "keeper", vec![list(vec![])], true);
    let own = keeper.serial.get();
    let state = shard.continuation(keeper).expect("stored");
    assert_eq!(
        store.rows(),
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

    // A store that holds actors is not given to another shard.
    let Vm { atoms, release } = vm(&[SOURCE]);
    let another = Shard::new(SHARD, Config::default(), atoms, release);
    assert_eq!(
        another.with_store(Box::new(store.clone())).err(),
        Some(StoreError::Refused)
    );

    // The last durable actor ends by itself: nothing of it is left.
    shard.send(ties, &atom("go")).expect("sent");
    settle(&mut shard);
    assert_eq!(store.rows(), []);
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
    assert_eq!(store.rows(), []);
}
