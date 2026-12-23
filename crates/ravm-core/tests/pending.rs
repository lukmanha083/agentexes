//! The store that keeps the open transaction in memory (contract 06
//! §2.4, `ravm_core::pending`): it does what every store must, it reads
//! as the store below would if it had been given every write at once,
//! what it gives the store below is the transaction and no more, and a
//! shard over it that is lost at any write of a commit is as one that
//! was lost before that commit.

#[path = "common/sim.rs"]
mod sim;

use std::cell::Cell;
use std::rc::Rc;

use ravm_core::pending::Pending;
use ravm_core::shard::Config;
use ravm_core::store::{MemoryStore, Row, Store, StoreError};
use sim::{Replay, Rng};

fn over(store: &MemoryStore) -> Pending<MemoryStore> {
    Pending::new(store.clone())
}

#[test]
fn it_does_what_every_store_must() {
    let store = MemoryStore::new();
    ravm_core::conformance::store(&mut || {
        store.lose();
        Ok(Box::new(over(&store)))
    })
    .expect("conforms");
    // Nothing is left open below: a transaction is there for the time
    // of its commit only.
    assert!(!store.is_open());
}

/// Keys that are near each other, so that ranges, rows and searches
/// meet: one to three bytes of four values.
fn key(rng: &mut Rng) -> Vec<u8> {
    (0..=rng.below(3))
        .map(|_| rng.pick(&[0x00, 0x01, 0x7f, 0xff]))
        .collect()
}

/// A bound of a search or a range: a key, or no byte.
fn bound(rng: &mut Rng) -> Vec<u8> {
    if rng.below(8) == 0 {
        Vec::new()
    } else {
        key(rng)
    }
}

/// Everything that can be read of a store over the keys of [`key`]: each
/// row by `get`, and `next` and `prev` from every bound.
fn read(store: &dyn Store, table: &str) -> Vec<Option<Row>> {
    let mut bounds = vec![Vec::new()];
    for first in [0x00, 0x01, 0x7f, 0xff] {
        bounds.push(vec![first]);
        for second in [0x00, 0x01, 0x7f, 0xff] {
            bounds.push(vec![first, second]);
            for third in [0x00, 0x01, 0x7f, 0xff] {
                bounds.push(vec![first, second, third]);
            }
        }
    }
    let mut seen = vec![store.prev(table, None).expect("reads")];
    for bound in &bounds {
        if !bound.is_empty() {
            let value = store.get(table, bound).expect("reads");
            seen.push(value.map(|value| (bound.clone(), value)));
        }
        seen.push(store.next(table, bound).expect("reads"));
        seen.push(store.prev(table, Some(bound)).expect("reads"));
    }
    seen
}

#[test]
fn it_reads_as_a_store_that_was_given_every_write() {
    let (mut ranges, mut commits, mut losses) = (0, 0, 0);
    for seed in 0..60 {
        let mut rng = Rng::new(seed);
        // The same operations on a store that takes each write at once,
        // and on one that holds them over a store of its own.
        let plain = MemoryStore::new();
        let below = MemoryStore::new();
        let mut direct = plain.clone();
        let mut pending = over(&below);
        for step in 0..400 {
            let table = rng.pick(&["a", "b"]);
            match rng.below(20) {
                0..=8 => {
                    let (key, value) = (key(&mut rng), vec![rng.below(250) as u8]);
                    direct.put(table, &key, &value).expect("puts");
                    pending.put(table, &key, &value).expect("puts");
                }
                9..=13 => {
                    let key = key(&mut rng);
                    direct.delete(table, &key).expect("deletes");
                    pending.delete(table, &key).expect("deletes");
                }
                14..=16 => {
                    let from = bound(&mut rng);
                    let to = (rng.below(4) != 0).then(|| bound(&mut rng));
                    direct
                        .delete_range(table, &from, to.as_deref())
                        .expect("deletes");
                    pending
                        .delete_range(table, &from, to.as_deref())
                        .expect("deletes");
                    ranges += 1;
                }
                17..=18 => {
                    direct.commit().expect("commits");
                    pending.commit().expect("commits");
                    assert!(!pending.is_open());
                    // What was committed is below, and nothing else.
                    assert_eq!(below.rows(), plain.rows(), "seed {seed}, step {step}");
                    commits += 1;
                }
                _ => {
                    // The memory is lost, and the open transaction.
                    plain.lose();
                    drop(pending);
                    below.lose();
                    pending = over(&below);
                    losses += 1;
                }
            }
            for table in ["a", "b"] {
                assert_eq!(
                    read(&pending, table),
                    read(&direct, table),
                    "seed {seed}, step {step}, table {table}"
                );
            }
            // Between two commits the store below is only read.
            assert!(!below.is_open(), "seed {seed}, step {step}");
        }
    }
    assert!(
        ranges > 2_000 && commits > 1_500 && losses > 800,
        "{ranges} {commits} {losses}"
    );
}

#[test]
fn it_gives_the_store_below_the_transaction_and_no_more() {
    let below = MemoryStore::new();
    let mut pending = over(&below);
    pending.put("t", b"kept", b"1").expect("puts");
    pending.commit().expect("commits");
    let before = below.writes();

    // A row that is put again and again is put once.
    for value in 0..10u8 {
        pending.put("t", b"clock", &[value]).expect("puts");
    }
    // Of a row that is put and deleted the delete is left: a row of
    // that key may be below, as `kept` is.
    pending.put("t", b"message", b"m").expect("puts");
    pending.delete("t", b"message").expect("deletes");
    pending.put("t", b"kept", b"2").expect("puts");
    pending.delete("t", b"kept").expect("deletes");
    // A row that is put into a range that was deleted is put after it,
    // and one that is deleted in it is not deleted again.
    pending.put("u", b"a", b"gone").expect("puts");
    pending.delete_range("u", b"", None).expect("deletes");
    pending.put("u", b"b", b"there").expect("puts");
    pending.delete("u", b"c").expect("deletes");
    // A range in which no key is deletes nothing, and is not given.
    pending
        .delete_range("t", b"x", Some(b"x"))
        .expect("deletes");
    pending
        .delete_range("t", b"x", Some(b"w"))
        .expect("deletes");
    assert!(pending.is_open());
    assert_eq!(
        below.writes(),
        before,
        "a write went below before the commit"
    );

    pending.commit().expect("commits");
    // The clock, two deletes, the range, the row put after it, and the
    // commit.
    assert_eq!(below.writes() - before, 6);
    assert_eq!(
        below.rows(),
        [
            ("t".to_owned(), b"clock".to_vec(), vec![9]),
            ("u".to_owned(), b"b".to_vec(), b"there".to_vec()),
        ]
    );
    // A commit of nothing is a commit of the store below.
    let commits = below.commits();
    pending.commit().expect("commits");
    assert_eq!(below.commits(), commits + 1);
}

#[test]
fn it_does_nothing_more_once_the_store_below_has_failed() {
    let below = MemoryStore::new();
    let mut pending = over(&below);
    pending.put("t", b"a", b"1").expect("puts");
    pending.commit().expect("commits");

    pending.put("t", b"a", b"2").expect("puts");
    pending.put("t", b"b", b"2").expect("puts");
    pending.put("t", b"c", b"2").expect("puts");
    // The store below takes two of the three and fails.
    below.fail_after(2);
    assert_eq!(pending.commit(), Err(StoreError::Failed));
    assert_eq!(pending.get("t", b"a"), Err(StoreError::Failed));
    assert_eq!(pending.next("t", b""), Err(StoreError::Failed));
    assert_eq!(pending.put("t", b"d", b"3"), Err(StoreError::Failed));
    assert_eq!(pending.commit(), Err(StoreError::Failed));
    // What is not a table's name is still that.
    assert_eq!(pending.get("T", b"a"), Err(StoreError::Refused));

    // With the memory, the half of a transaction is gone.
    drop(pending);
    below.lose();
    let pending = over(&below);
    assert_eq!(pending.get("t", b"a"), Ok(Some(b"1".to_vec())));
    assert_eq!(pending.get("t", b"b"), Ok(None));
}

/// A store that counts the searches it is asked for.
#[derive(Debug)]
struct Sought {
    store: MemoryStore,
    searches: Rc<Cell<u64>>,
}

impl Store for Sought {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.store.get(table, key)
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
        self.searches.set(self.searches.get() + 1);
        self.store.next(table, from)
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.searches.set(self.searches.get() + 1);
        self.store.prev(table, before)
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        self.store.commit()
    }
}

/// A queue is read from its head while rows are deleted there (contract
/// 06 §2.5): what a search costs must not grow with the rows that the
/// open transaction deleted in front of what it finds.
#[test]
fn a_search_does_not_pay_again_for_the_rows_deleted_in_front_of_it() {
    let key = |at: u32| at.to_be_bytes().to_vec();
    let searches = Rc::new(Cell::new(0));
    let below = MemoryStore::new();
    let mut pending = Pending::new(Sought {
        store: below.clone(),
        searches: Rc::clone(&searches),
    });
    let cost = |pending: &dyn Store, search: &dyn Fn(&dyn Store) -> Option<Row>| {
        let before = searches.get();
        (search(pending), searches.get() - before)
    };
    let head = |store: &dyn Store| store.next("queue", b"").expect("reads");
    let tail = |store: &dyn Store| store.prev("queue", None).expect("reads");

    // Rows that are below, and are deleted in a later transaction.
    for at in 0..1_000 {
        pending.put("queue", &key(at), b"below").expect("puts");
    }
    pending.commit().expect("commits");
    for at in 0..400 {
        pending.delete("queue", &key(at)).expect("deletes");
    }
    for at in 700..1_000 {
        pending.delete("queue", &key(at)).expect("deletes");
    }
    // The first search passes each of them once, and none after it does.
    let (found, first) = cost(&pending, &head);
    assert_eq!(found.map(|(key, _)| key), Some(key(400)));
    assert!(first <= 401, "{first}");
    assert_eq!(cost(&pending, &head).1, 1);
    let (found, first) = cost(&pending, &tail);
    assert_eq!(found.map(|(key, _)| key), Some(key(699)));
    assert!(first <= 301, "{first}");
    assert_eq!(cost(&pending, &tail).1, 1);
    // A search that begins among them begins where they do.
    let among = |store: &dyn Store| store.prev("queue", Some(&key(850))).expect("reads");
    let (found, searches_made) = cost(&pending, &among);
    assert_eq!(found.map(|(key, _)| key), Some(key(699)));
    assert_eq!(searches_made, 1);
    // One more row deleted at the head costs one more search, once.
    pending.delete("queue", &key(400)).expect("deletes");
    assert!(cost(&pending, &head).1 <= 2);
    assert_eq!(cost(&pending, &head).1, 1);

    // Rows that were put and deleted within the transaction are not
    // below, and cost no search of their own at all.
    for at in 2_000..3_000 {
        pending.put("fresh", &key(at), b"new").expect("puts");
    }
    for at in 2_000..2_999 {
        pending.delete("fresh", &key(at)).expect("deletes");
    }
    let fresh = |store: &dyn Store| store.next("fresh", b"").expect("reads");
    let (found, searches_made) = cost(&pending, &fresh);
    assert_eq!(found.map(|(key, _)| key), Some(key(2_999)));
    assert_eq!(searches_made, 1);

    // What was learned changes nothing of what is committed.
    pending.commit().expect("commits");
    let left: Vec<Vec<u8>> = below.rows().into_iter().map(|(_, key, _)| key).collect();
    // By table: `fresh` is before `queue`.
    let expected: Vec<Vec<u8>> = [2_999].into_iter().chain(401..700).map(key).collect();
    assert!(left == expected, "{} rows are left", left.len());
}

/// A replay with lives whose shards hold their open transaction in
/// memory, over a store in memory. The fuse is below what holds the
/// transaction: a shard is lost at a write of a commit.
fn living(config: Config) -> Replay {
    let store = MemoryStore::new();
    let mut replay = Replay::living(sim::memory(&store), move |store| {
        sim::shard_on(config, Box::new(Pending::new(store)))
    });
    replay.follow = true;
    replay
}

/// The same, with the fuse above what holds the transaction: it counts
/// the writes the shard asks for, as it does of a shard over the store
/// in memory, so that a log that fails after so many writes loses both
/// at the same place.
fn counted(config: Config) -> Replay {
    let store = MemoryStore::new();
    let mut open = sim::memory(&store);
    let mut replay = Replay::living(
        move || Box::new(Pending::new(open())),
        move |store| sim::shard_on(config, store),
    );
    replay.follow = true;
    replay
}

#[test]
fn a_shard_over_it_does_what_a_shard_over_the_store_below_does() {
    let (mut lost, mut ended) = (0, 0);
    for seed in 0..40 {
        let log = sim::generate_crashing(seed);
        let direct = sim::run_lives(&log);
        let pending = sim::run_in_replay(counted(log.config), &log);
        assert!(direct.sequence == pending.sequence, "seed {seed} differs");
        lost += pending.lost();
        ended += pending.exits.len();
        assert_eq!(pending.into_rows(), direct.into_rows(), "seed {seed}");
    }
    assert!(lost > 150 && ended > 300, "{lost} {ended}");
}

#[test]
fn a_shard_over_it_that_is_lost_at_any_write_of_a_commit_is_as_one_lost_before_it() {
    let (mut losses, mut transactions) = (0, 0);
    for seed in [1, 2, 3] {
        let log = sim::generate_durable(seed);
        let config = log.config;
        let swept = sim::sweep(&|| living(config), &sim::steps(&log), &[], 0.., true)
            .unwrap_or_else(|what| panic!("seed {seed}: {what}"));
        assert_eq!(swept.late, swept.between - 1, "seed {seed}");
        losses += swept.losses;
        transactions += swept.between;
    }
    assert!(losses > 200 && transactions > 50, "{losses} {transactions}");
}
