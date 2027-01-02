//! Two shards that send to each other (contract 08): the records of a
//! channel, the batch, the mark, and what each end stores.

mod common;

use common::vm::{atom, int, list};
use ravm_core::atoms::AtomTable;
use ravm_core::channel::{self, MAX_BATCH_BYTES};
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::Class;
use ravm_core::shard::{
    AckError, Config, DeliverError, Exit, PASSED_REDUCTIONS, Priority, Progress, RECORD_REDUCTIONS,
    Record, Shard,
};
use ravm_core::store::{MemoryStore, Store, rows};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, DecodeOptions, decode_document, encode_document};
use ravm_format::term::{Id, Term};

const SOURCE: &str = r"
module c abi 1

; Sends N, N-1, .. 1 to To, each in a turn of its own.
func feed/2 export locals 2 stack 3
loop:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    INT 0
    RECEIVE @loop
    POP
    JUMP @loop
done:
    ATOM done
    RAISE exit
end

; Sends N, N-1, .. 1 to To in one turn.
func burst/2 export locals 2 stack 3
loop:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
done:
    ATOM done
    RAISE exit
end

; Sends what it is sent on to To, for ever.
func relay/1 export locals 2 stack 2
loop:
    ATOM infinity
    RECEIVE @loop
    STORE_LOCAL 1
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    JUMP @loop
end

; Receives N messages and ends with them as a list, the newest first.
func collect/1 export locals 2 stack 2
    NIL
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @done
    LOAD_LOCAL 1
    CONS
    STORE_LOCAL 1
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    LOAD_LOCAL 1
    RAISE exit
end

; Keeps what it is sent in its mailbox: it waits for a reference that
; nobody has.
func hold/0 export locals 0 stack 2
    MAKE_REF
    ATOM infinity
    RECEIVE_REF @none
    RAISE exit
none:
    ATOM done
    RAISE exit
end
";

const A: u32 = 1;
const B: u32 = 2;

fn parts(id: u32) -> (AtomTable, Release) {
    let mut atoms = AtomTable::default();
    let module = assemble(SOURCE, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    let loaded = LoadedModule::load(&module, id, &mut atoms).expect("loads");
    let mut release = Release::new();
    release.add(loaded).expect("a new name");
    (atoms, release)
}

/// A shard over `store`, or one without a store.
fn shard(id: u32, store: Option<&MemoryStore>) -> Shard {
    let (atoms, release) = parts(id);
    match store {
        Some(store) => Shard::open(
            id,
            Config::default(),
            atoms,
            release,
            Box::new(store.clone()),
        )
        .expect("activates"),
        None => Shard::new(id, Config::default(), atoms, release),
    }
}

fn spawn(shard: &mut Shard, function: &str, arguments: &[Term], durable: bool) -> Id {
    let module = shard.atoms().lookup("c").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard
        .spawn_durable(module, function, arguments, Priority::Normal, durable)
        .expect("spawns")
}

/// Runs shard slices until nothing is runnable, and holds the shard
/// against itself and its store after each.
fn settle(shard: &mut Shard) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..100_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        if progress == Progress::Stopped {
            return records;
        }
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
        if progress == Progress::Idle {
            return records;
        }
    }
    panic!("still runnable");
}

/// The answers among `records`: the sender and the mark of each.
fn answers(records: &[Record]) -> Vec<(u32, (u64, u64))> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Applied { peer, mark } => Some((*peer, *mark)),
            _ => None,
        })
        .collect()
}

/// The list an actor that ended with `RAISE exit` gave as its reason.
fn reason(shard: &Shard, records: &[Record], pid: Id) -> Option<Term> {
    records.iter().find_map(|record| match record {
        Record::Exited {
            pid: exited,
            exit:
                Exit::Raised {
                    class: Class::Exit,
                    reason,
                },
            remains,
        } if *exited == pid => remains.arena().export(*reason, shard.atoms()),
        _ => None,
    })
}

/// Carries what `from` has for `to`, and the answer back, with nothing
/// lost: until `from` holds nothing for it. Returns what `to` recorded.
fn carry(from: &mut Shard, to: &mut Shard) -> Vec<Record> {
    let mut records = Vec::new();
    while let Some(batch) = from.batch(to.id()) {
        to.deliver(&batch).expect("is taken");
        let applied = settle(to);
        let [(peer, mark)] = answers(&applied)[..] else {
            panic!("one batch has one answer");
        };
        assert_eq!(peer, from.id());
        from.acked(to.id(), mark).expect("an answer");
        assert!(from.persist());
        from.check().expect("agrees with itself");
        from.check_stored().expect("is what the store holds");
        records.extend(applied);
    }
    assert!(!from.channels().contains(&to.id()));
    records
}

fn table(store: &MemoryStore, table: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    store
        .rows()
        .into_iter()
        .filter(|(name, _, _)| name == table)
        .map(|(_, key, value)| (key, value))
        .collect()
}

fn format(store: &MemoryStore) -> Vec<u8> {
    store
        .get("meta", b"format")
        .expect("reads")
        .expect("a format")
}

fn document(term: &Term) -> Vec<u8> {
    encode_document(term, Context::Channel, usize::MAX).expect("encodes")
}

/// The numbers `count` down to 1.
fn countdown(count: i64) -> Vec<Term> {
    (1..=count).rev().map(int).collect()
}

/// A generator of numbers below a bound, from a seed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }

    /// An index into a list of `length`.
    fn index(&mut self, length: usize) -> usize {
        usize::try_from(self.below(length as u64)).expect("below a length")
    }
}

#[test]
fn a_message_to_another_shard_arrives() {
    for stores in [false, true] {
        let (store_a, store_b) = (MemoryStore::new(), MemoryStore::new());
        let mut a = shard(A, stores.then_some(&store_a));
        let mut b = shard(B, stores.then_some(&store_b));
        let collector = spawn(&mut b, "collect", &[int(5)], false);
        settle(&mut b);
        assert_eq!((a.channels(), a.batch(B)), (vec![], None));
        spawn(&mut a, "feed", &[Term::Pid(collector), int(5)], false);
        settle(&mut a);
        assert_eq!(a.channels(), [B]);
        assert_eq!(a.batch(A), None);
        // The same batch until it is answered.
        assert_eq!(a.batch(B), a.batch(B));
        let records = carry(&mut a, &mut b);
        assert_eq!(a.channels(), [] as [u32; 0]);
        // The newest first: they came in the order they were sent.
        assert_eq!(
            reason(&b, &records, collector),
            Some(list((1..=5).map(int).collect()))
        );
        assert_eq!(b.dropped(), (0, 0));
    }
}

#[test]
fn batches_that_are_lost_repeated_and_late_are_applied_once_and_in_order() {
    const COUNT: i64 = 40;
    for seed in 0..60 {
        let stores = seed % 2 == 0;
        let durable = seed % 4 < 2;
        let (store_a, store_b) = (MemoryStore::new(), MemoryStore::new());
        let mut a = shard(A, stores.then_some(&store_a));
        let mut b = shard(B, stores.then_some(&store_b));
        let collector = spawn(&mut b, "collect", &[int(COUNT)], false);
        let mut records = settle(&mut b);
        let relay = spawn(&mut a, "relay", &[Term::Pid(collector)], durable && stores);
        settle(&mut a);
        let mut dice = Dice(seed);
        // Every batch and every answer that was ever made, to be given
        // at any later time, or never.
        let (mut batches, mut marks): (Vec<Vec<u8>>, Vec<(u64, u64)>) = (Vec::new(), Vec::new());
        let mut next = COUNT;
        for _ in 0..600 {
            match dice.below(6) {
                0 if next > 0 => {
                    a.send(relay, &int(next)).expect("is taken");
                    next -= 1;
                    settle(&mut a);
                }
                1 => batches.extend(a.batch(B)),
                2 if !batches.is_empty() => {
                    let batch = &batches[dice.index(batches.len())];
                    match b.deliver(batch) {
                        Ok(()) | Err(DeliverError::Busy) => {}
                        Err(error) => panic!("{error}"),
                    }
                }
                3 => {
                    // One slice, or all of them.
                    if dice.below(2) == 0 {
                        b.run();
                        records.extend(b.take_records());
                    } else {
                        records.extend(settle(&mut b));
                    }
                    marks.extend(answers(&records).into_iter().map(|(_, mark)| mark));
                }
                4 if !marks.is_empty() => {
                    let mark = marks[dice.index(marks.len())];
                    a.acked(B, mark).expect("an answer");
                    a.persist();
                }
                _ => {}
            }
            a.check().expect("agrees with itself");
            a.check_stored().expect("is what the store holds");
            b.check().expect("agrees with itself");
            b.check_stored().expect("is what the store holds");
        }
        // Then everything that is left, with nothing lost.
        while next > 0 {
            a.send(relay, &int(next)).expect("is taken");
            next -= 1;
        }
        settle(&mut a);
        records.extend(settle(&mut b));
        records.extend(carry(&mut a, &mut b));
        assert_eq!(
            reason(&b, &records, collector),
            Some(list((1..=COUNT).map(int).collect())),
            "seed {seed}"
        );
        assert_eq!(b.dropped(), (0, 0));
        if stores {
            assert_eq!(table(&store_a, "outbox"), []);
        }
    }
}

#[test]
fn the_rows_of_a_channel_are_these() {
    let (store_a, store_b) = (MemoryStore::new(), MemoryStore::new());
    let mut a = shard(A, Some(&store_a));
    let mut b = shard(B, Some(&store_b));
    let holder = spawn(&mut b, "hold", &[], true);
    settle(&mut b);
    // A store that holds no row of a channel has the format it had.
    assert_eq!((format(&store_a), format(&store_b)), (vec![1], vec![1]));

    // What a volatile actor sends has no row, and changes no format.
    spawn(&mut a, "burst", &[Term::Pid(holder), int(2)], false);
    settle(&mut a);
    assert_eq!(a.channels(), [B]);
    assert_eq!(table(&store_a, "outbox"), []);
    assert_eq!(format(&store_a), [1]);

    // What a durable actor sends has: and with it what stood in front of
    // it in memory only (contract 08 §2.3).
    spawn(&mut a, "burst", &[Term::Pid(holder), int(1)], true);
    settle(&mut a);
    let body = |number: i64| channel::message(holder.serial.get(), &document(&int(number)));
    let key = |number: u64| rows::outbox(B, (1, number));
    assert_eq!(
        key(3),
        [&[0, 0, 0, 2][..], &1u64.to_be_bytes(), &3u64.to_be_bytes()].concat()
    );
    assert_eq!(
        table(&store_a, "outbox"),
        [(key(1), body(2)), (key(2), body(1)), (key(3), body(1))]
    );
    // The kind, the receiver's serial, and the document behind its length.
    assert_eq!(holder.serial.get(), 1);
    assert_eq!(body(1), [&[0x01, 1, 3][..], &document(&int(1))].concat());
    assert_eq!(format(&store_a), [2]);

    // The batch is the rows, each behind its position.
    let batch = a.batch(B).expect("a batch");
    let mut expected = channel::head(A, B, 3);
    for number in 1..=3 {
        channel::push(
            &mut expected,
            (1, number),
            &table(&store_a, "outbox")[number as usize - 1].1,
        );
    }
    assert_eq!(batch, expected);
    assert_eq!(&batch[..5], [1, 1, 1, 2, 3]);

    // The receiver stores its mark, and has the format of channels from
    // then on.
    assert_eq!(table(&store_b, "inbox"), []);
    b.deliver(&batch).expect("is taken");
    let records = settle(&mut b);
    assert_eq!(answers(&records), [(A, (1, 3))]);
    assert_eq!(table(&store_b, "inbox"), [(vec![0, 0, 0, 1], vec![1, 3])]);
    assert_eq!(format(&store_b), [2]);
    assert_eq!(b.mailbox(holder), Some(3));
    assert_eq!(table(&store_b, "outbox"), []);

    // An answer deletes what it covers, and no more.
    a.acked(B, (1, 2)).expect("an answer");
    assert!(a.persist());
    assert_eq!(table(&store_a, "outbox"), [(key(3), body(1))]);
    a.acked(B, (1, 3)).expect("an answer");
    assert!(a.persist());
    assert_eq!(table(&store_a, "outbox"), []);
    assert_eq!(a.channels(), [] as [u32; 0]);
    // The format does not go back.
    assert_eq!(format(&store_a), [2]);
    a.check_stored().expect("is what the store holds");

    // Both are activated again over what they stored.
    drop((a, b));
    let (a, mut b) = (shard(A, Some(&store_a)), shard(B, Some(&store_b)));
    assert_eq!(a.incarnation(), 2);
    settle(&mut b);
    // What was applied is not applied again.
    b.deliver(&batch).expect("is taken");
    assert_eq!(answers(&settle(&mut b)), [(A, (1, 3))]);
    assert_eq!(b.mailbox(holder), Some(3));
}

#[test]
fn a_shard_that_is_built_again_goes_on_sending_what_it_stored() {
    let (store_a, store_b) = (MemoryStore::new(), MemoryStore::new());
    let mut a = shard(A, Some(&store_a));
    let mut b = shard(B, Some(&store_b));
    let collector = spawn(&mut b, "collect", &[int(4)], false);
    settle(&mut b);
    // Two from a durable actor, and behind them two from a volatile one.
    spawn(&mut a, "burst", &[Term::Pid(collector), int(2)], true);
    settle(&mut a);
    spawn(&mut a, "burst", &[Term::Pid(collector), int(9)], false);
    settle(&mut a);
    let before = a.batch(B).expect("a batch");
    assert_eq!(channel::read(&before).expect("a batch").records.len(), 11);
    assert_eq!(table(&store_a, "outbox").len(), 2);

    // Its memory is lost: what had no row is gone with the actor that
    // sent it, and the rest is held again when the recovery is finished.
    drop(a);
    let mut a = shard(A, Some(&store_a));
    assert!(a.is_recovering());
    assert_eq!((a.channels(), a.batch(B)), (vec![], None));
    settle(&mut a);
    assert!(!a.is_recovering());
    assert_eq!(a.channels(), [B]);
    let after = a.batch(B).expect("a batch");
    let read = channel::read(&after).expect("a batch");
    assert_eq!(
        read.records
            .iter()
            .map(|(position, _)| *position)
            .collect::<Vec<_>>(),
        [(1, 1), (1, 2)]
    );

    // What the new life sends stands behind all of it, also behind what
    // was lost: the receiver may have applied that.
    b.deliver(&before).expect("is taken");
    assert_eq!(answers(&settle(&mut b)), [(A, (1, 11))]);
    spawn(&mut a, "burst", &[Term::Pid(collector), int(2)], true);
    settle(&mut a);
    let batch = a.batch(B).expect("a batch");
    assert_eq!(
        channel::read(&batch)
            .expect("a batch")
            .records
            .iter()
            .map(|(position, _)| *position)
            .collect::<Vec<_>>(),
        [(1, 1), (1, 2), (2, 1), (2, 2)]
    );
    let records = carry(&mut a, &mut b);
    assert_eq!(table(&store_a, "outbox"), []);
    // The collector had its four with the first batch; the rest waits
    // for nobody.
    drop(records);
    assert_eq!(b.dropped(), (0, 0));
}

#[test]
fn an_answer_that_comes_while_a_shard_recovers_deletes_its_rows() {
    let store = MemoryStore::new();
    let mut a = shard(A, Some(&store));
    spawn(
        &mut a,
        "burst",
        &[Term::Pid(Id::new(B, 7).expect("a pid")), int(3)],
        true,
    );
    settle(&mut a);
    assert_eq!(table(&store, "outbox").len(), 3);
    drop(a);
    let mut a = shard(A, Some(&store));
    assert!(a.is_recovering());
    a.acked(B, (1, 2)).expect("an answer");
    assert_eq!(table(&store, "outbox").len(), 1);
    settle(&mut a);
    let batch = a.batch(B).expect("a batch");
    assert_eq!(channel::read(&batch).expect("a batch").records[0].0, (1, 3));
}

#[test]
fn a_batch_that_is_not_one_for_this_shard_is_refused() {
    let store = MemoryStore::new();
    let mut b = shard(B, Some(&store));
    let holder = spawn(&mut b, "hold", &[], true);
    settle(&mut b);
    let body = channel::message(holder.serial.get(), &document(&int(1)));
    let batch = |from: u32, to: u32, position: (u64, u64)| {
        let mut batch = channel::head(from, to, 1);
        channel::push(&mut batch, position, &body);
        batch
    };
    let rows = store.rows();
    // For another shard; not a batch; of another version; too long.
    assert_eq!(b.deliver(&batch(A, 3, (1, 1))), Err(DeliverError::BadBatch));
    assert_eq!(b.deliver(&[1, 1, 1]), Err(DeliverError::BadBatch));
    let mut other = batch(A, B, (1, 1));
    other[0] = channel::NEWEST + 1;
    assert_eq!(b.deliver(&other), Err(DeliverError::BadVersion));
    assert_eq!(
        b.deliver(&vec![1; MAX_BATCH_BYTES + 1]),
        Err(DeliverError::BadBatch)
    );
    assert!(!b.is_runnable());
    assert_eq!((store.rows(), b.mailbox(holder)), (rows, Some(0)));

    // One at a time, from whichever shard.
    b.deliver(&batch(A, B, (1, 1))).expect("is taken");
    assert!(b.is_runnable());
    assert_eq!(b.deliver(&batch(3, B, (1, 1))), Err(DeliverError::Busy));
    assert_eq!(answers(&settle(&mut b)), [(A, (1, 1))]);
    b.deliver(&batch(3, B, (1, 1))).expect("is taken");
    assert_eq!(answers(&settle(&mut b)), [(3, (1, 1))]);
    assert_eq!(b.mailbox(holder), Some(2));
    // Each sender has a mark of its own.
    assert_eq!(
        table(&store, "inbox"),
        [
            (vec![0, 0, 0, 1], vec![1, 1]),
            (vec![0, 0, 0, 3], vec![1, 1])
        ]
    );

    // An answer names another shard, and a position this shard has made.
    assert_eq!(b.acked(B, (1, 1)), Err(AckError::BadInput));
    assert_eq!(b.acked(A, (2, 1)), Err(AckError::BadInput));
    assert_eq!(b.acked(A, (1, 1)), Err(AckError::BadInput));
    assert_eq!(b.acked(A, (1, 0)), Ok(()));
    assert_eq!(b.acked(A, (0, 9)), Ok(()));
}

#[test]
fn a_message_that_cannot_arrive_is_dropped_and_the_channel_goes_on() {
    let store = MemoryStore::new();
    let config = Config {
        max_mailbox_messages: 2,
        ..Config::default()
    };
    let (atoms, release) = parts(B);
    let mut b = Shard::open(B, config, atoms, release, Box::new(store.clone())).expect("activates");
    let holder = spawn(&mut b, "hold", &[], true);
    settle(&mut b);
    let to = holder.serial.get();
    let mut batch = channel::head(A, B, 6);
    let bodies = [
        // For nobody.
        channel::message(999, &document(&int(0))),
        // No document, and one with a capability, which no channel
        // carries (contract 02 §5).
        channel::message(to, &[1, 0xFF]),
        channel::message(
            to,
            &encode_document(
                &Term::Capability(Id::new(A, 1).expect("an id")),
                Context::Storage,
                usize::MAX,
            )
            .expect("encodes"),
        ),
        channel::message(to, &document(&int(1))),
        channel::message(to, &document(&atom("an_atom_b_has_not"))),
        // The mailbox is full.
        channel::message(to, &document(&int(3))),
    ];
    for (number, body) in (1..).zip(&bodies) {
        channel::push(&mut batch, (1, number), body);
    }
    b.deliver(&batch).expect("is taken");
    // The mark passes what was dropped: nothing is sent again for it.
    assert_eq!(answers(&settle(&mut b)), [(A, (1, 6))]);
    assert_eq!(b.dropped(), (1, 2));
    assert_eq!(b.mailbox(holder), Some(2));
    let held: Vec<Term> = table(&store, "mailbox")
        .iter()
        .map(|(_, value)| {
            let (_, _, document) = rows::read_mailbox(value).expect("a message");
            decode_document(document, &DecodeOptions::new(Context::Storage, usize::MAX))
                .expect("decodes")
        })
        .collect();
    assert_eq!(held, [int(1), atom("an_atom_b_has_not")]);
    // The atom it brought is one of the shard's now, and is stored.
    assert!(b.atoms().lookup("an_atom_b_has_not").is_some());
    assert!(
        store
            .get("atom", b"an_atom_b_has_not")
            .expect("reads")
            .is_some()
    );
}

#[test]
fn a_batch_takes_what_fits_and_always_one_record() {
    // An actor with room for a message of a megabyte.
    let config = Config {
        actor_words: 1 << 20,
        ..Config::default()
    };
    let (atoms, release) = parts(A);
    let mut a = Shard::new(A, config, atoms, release);
    let big = Term::binary(vec![7u8; (1 << 20) - 16]).expect("a binary");
    let relay = spawn(
        &mut a,
        "relay",
        &[Term::Pid(Id::new(B, 1).expect("a pid"))],
        false,
    );
    settle(&mut a);
    for _ in 0..5 {
        // Each a megabyte and a little: three fit in four mebibytes.
        a.send(relay, &big).expect("is taken");
        settle(&mut a);
    }
    let batch = a.batch(B).expect("a batch");
    assert!(batch.len() <= MAX_BATCH_BYTES);
    let read = channel::read(&batch).expect("a batch");
    assert_eq!(read.records.len(), 3);
    a.acked(B, read.records[2].0).expect("an answer");
    let rest = channel::read(&a.batch(B).expect("a batch")).expect("a batch");
    assert_eq!(rest.records.len(), 2);
}

/// The numbers in the stored mailbox of `holder`, in the order of their
/// arrival.
fn held(store: &MemoryStore, holder: Id) -> Vec<Term> {
    table(store, "mailbox")
        .iter()
        .filter(|(key, _)| key[..8] == holder.serial.get().to_be_bytes())
        .map(|(_, value)| {
            let (_, _, document) = rows::read_mailbox(value).expect("a message");
            decode_document(document, &DecodeOptions::new(Context::Storage, usize::MAX))
                .expect("decodes")
        })
        .collect()
}

/// A durable actor of A sends `COUNT` numbers to a durable actor of B,
/// each in a turn of its own, and the hosts carry batches and answers
/// until nothing is left. The store of A, or that of B, fails at its
/// `fuse`-th write from then on; a shard that has stopped is activated
/// again over what its store kept. Returns whether the store failed.
fn lose_at(fuse: u64, at_sender: bool) -> bool {
    const COUNT: i64 = 6;
    let (store_a, store_b) = (MemoryStore::new(), MemoryStore::new());
    let mut a = shard(A, Some(&store_a));
    let mut b = shard(B, Some(&store_b));
    let holder = spawn(&mut b, "hold", &[], true);
    settle(&mut b);
    spawn(&mut a, "feed", &[Term::Pid(holder), int(COUNT)], true);
    assert!(a.persist());
    let failing = if at_sender { &store_a } else { &store_b };
    failing.fail_after(fuse);
    let mut failed = false;
    for _ in 0..10_000 {
        for (shard_now, id, store) in [(&mut a, A, &store_a), (&mut b, B, &store_b)] {
            if shard_now.stopped().is_some() {
                failed = true;
                store.lose();
                *shard_now = shard(id, Some(store));
            }
        }
        settle(&mut a);
        settle(&mut b);
        if let Some(batch) = a.batch(B) {
            match b.deliver(&batch) {
                Ok(()) => {
                    let records = settle(&mut b);
                    // An answer is given for what is committed only: a
                    // shard that stopped gives none.
                    if b.stopped().is_none() {
                        let [(_, mark)] = answers(&records)[..] else {
                            panic!("one batch has one answer");
                        };
                        // The answer may be lost with the sender.
                        let _ = a.acked(B, mark);
                        a.persist();
                    }
                }
                Err(DeliverError::Busy | DeliverError::Stopped) => {}
                Err(error) => panic!("{error}"),
            }
        }
        let done = a.stopped().is_none()
            && b.stopped().is_none()
            && !a.is_runnable()
            && !b.is_runnable()
            && a.actors() == 0
            && a.channels().is_empty();
        if done {
            assert_eq!(held(&store_b, holder), countdown(COUNT), "fuse {fuse}");
            assert_eq!(table(&store_a, "outbox"), [], "fuse {fuse}");
            a.check_stored().expect("is what the store holds");
            b.check_stored().expect("is what the store holds");
            return failed;
        }
    }
    panic!("fuse {fuse}: the shards do not come to rest");
}

#[test]
fn a_shard_lost_at_any_write_sends_and_applies_each_message_once() {
    for at_sender in [true, false] {
        let mut fuse = 0;
        // Until a run in which the store did not fail any more.
        while lose_at(fuse, at_sender) {
            fuse += 1;
            assert!(fuse < 10_000);
        }
        assert!(fuse > 5, "the store failed at {fuse} writes only");
    }
}

#[test]
fn a_batch_is_applied_in_pieces_of_the_shard_slice() {
    // What a record costs the shard slice (specification §9.3).
    assert_eq!((RECORD_REDUCTIONS, PASSED_REDUCTIONS), (12, 1));
    let store = MemoryStore::new();
    let config = Config {
        shard_slice: RECORD_REDUCTIONS,
        ..Config::default()
    };
    let (atoms, release) = parts(B);
    let mut b = Shard::open(B, config, atoms, release, Box::new(store.clone())).expect("activates");
    let holder = spawn(&mut b, "hold", &[], true);
    settle(&mut b);
    let mut batch = channel::head(A, B, 4);
    for number in 1..=4 {
        let body = channel::message(holder.serial.get(), &document(&int(number)));
        channel::push(&mut batch, (1, number.unsigned_abs()), &body);
    }
    b.deliver(&batch).expect("is taken");
    // A record in each slice, each in a transaction of its own with its
    // mark; and no answer before the last.
    for applied in 1..=3 {
        assert_eq!(b.run(), Progress::More);
        assert!(answers(&b.take_records()).is_empty());
        b.check_stored().expect("is what the store holds");
        assert_eq!(b.mailbox(holder), Some(applied));
        assert_eq!(b.deliver(&batch), Err(DeliverError::Busy));
    }
    assert_eq!(answers(&settle(&mut b)), [(A, (1, 4))]);
    assert_eq!(table(&store, "inbox"), [(vec![0, 0, 0, 1], vec![1, 4])]);
    // The same again is passed over, many records to a slice.
    let commits = store.commits();
    b.deliver(&batch).expect("is taken");
    assert_eq!(b.run(), Progress::Idle);
    assert_eq!(answers(&b.take_records()), [(A, (1, 4))]);
    assert_eq!((b.mailbox(holder), store.commits()), (Some(4), commits));
}

#[test]
fn a_message_that_no_batch_can_hold_is_not_held() {
    // Only a shard that is given more than a row holds can make one.
    let config = Config {
        actor_words: 1 << 21,
        max_message_bytes: 8 << 20,
        max_turn_message_bytes: 16 << 20,
        ..Config::default()
    };
    let (atoms, release) = parts(A);
    let mut a = Shard::new(A, config, atoms, release);
    let relay = spawn(
        &mut a,
        "relay",
        &[Term::Pid(Id::new(B, 1).expect("a pid"))],
        false,
    );
    settle(&mut a);
    let fits = Term::binary(vec![7u8; MAX_BATCH_BYTES - 64]).expect("a binary");
    let over = Term::binary(vec![7u8; MAX_BATCH_BYTES]).expect("a binary");
    a.send(relay, &over).expect("is taken");
    settle(&mut a);
    assert_eq!(a.channels(), [] as [u32; 0]);
    a.send(relay, &fits).expect("is taken");
    settle(&mut a);
    let batch = a.batch(B).expect("a batch");
    assert!(batch.len() <= MAX_BATCH_BYTES);
    assert_eq!(channel::read(&batch).expect("a batch").records.len(), 1);
}

// The limits of a channel (contract 08 §8).

/// A shard with `config` over `store`, or without a store.
fn shard_with(id: u32, store: Option<&MemoryStore>, config: Config) -> Shard {
    let (atoms, release) = parts(id);
    match store {
        Some(store) => {
            Shard::open(id, config, atoms, release, Box::new(store.clone())).expect("activates")
        }
        None => Shard::new(id, config, atoms, release),
    }
}

/// How `pid` ended, if it has.
fn exit_of(records: &[Record], pid: Id) -> Option<&Exit> {
    records.iter().find_map(|record| match record {
        Record::Exited {
            pid: exited, exit, ..
        } if *exited == pid => Some(exit),
        _ => None,
    })
}

/// How many records the shard holds for `peer` that may leave it.
fn depth(shard: &Shard, peer: u32) -> usize {
    shard.batch(peer).map_or(0, |batch| {
        channel::read(&batch).expect("a batch").records.len()
    })
}

#[test]
fn a_sender_that_floods_a_shard_that_does_not_take_ends_with_outbox_full() {
    let limited = Config {
        max_outbox_messages: 5,
        ..Config::default()
    };
    for (stored, durable) in [(false, false), (true, false), (true, true)] {
        let (store, other) = (MemoryStore::new(), MemoryStore::new());
        let mut a = shard_with(A, stored.then_some(&store), limited);
        // The receiver takes two messages in its mailbox.
        let narrow = Config {
            max_mailbox_messages: 2,
            ..Config::default()
        };
        let mut b = shard_with(B, Some(&other), narrow);
        let holder = spawn(&mut b, "hold", &[], true);
        settle(&mut b);

        // Eight messages, each in a turn of its own, and nobody carries
        // them: the turn of the sixth is aborted.
        let feeder = spawn(&mut a, "feed", &[Term::Pid(holder), int(8)], durable);
        let records = settle(&mut a);
        assert_eq!(exit_of(&records, feeder), Some(&Exit::OutboxFull));
        assert_eq!(depth(&a, B), 5);
        // The channel is still full: another's first send ends it too,
        // and a turn that sends several leaves none of them.
        for function in ["feed", "burst"] {
            let late = spawn(&mut a, function, &[Term::Pid(holder), int(3)], durable);
            let records = settle(&mut a);
            assert_eq!(exit_of(&records, late), Some(&Exit::OutboxFull));
            assert_eq!(depth(&a, B), 5);
        }
        assert_eq!(a.actors(), 0);

        // The receiver's limit holds: what does not fit its mailbox is
        // dropped and counted, and the channel is empty again.
        carry(&mut a, &mut b);
        assert_eq!(b.mailbox(holder), Some(2));
        assert_eq!(b.dropped(), (3, 0));
        assert_eq!(depth(&a, B), 0);
        let again = spawn(&mut a, "burst", &[Term::Pid(holder), int(5)], durable);
        let records = settle(&mut a);
        assert_eq!(reason(&a, &records, again), Some(atom("done")));
        assert_eq!(depth(&a, B), 5);
    }
}

#[test]
fn a_channel_holds_no_more_bytes_than_its_limit_when_a_turn_sends() {
    // A binary of 30 bytes encodes to 32 (contract 02 §6.1).
    let message = Term::binary(vec![7u8; 30]).expect("a binary");
    assert_eq!(document(&message).len() - 1, 32);
    let limited = Config {
        max_outbox_bytes: 100,
        ..Config::default()
    };
    let mut a = shard_with(A, None, limited);
    let far = Term::Pid(Id::new(B, 1).expect("a pid"));
    let relay = spawn(&mut a, "relay", std::slice::from_ref(&far), false);
    settle(&mut a);
    // Three are 96 bytes; the fourth would be 128.
    let mut records = Vec::new();
    for _ in 0..4 {
        a.send(relay, &message).expect("is taken");
        records.extend(settle(&mut a));
    }
    assert_eq!(exit_of(&records, relay), Some(&Exit::OutboxFull));
    assert_eq!(depth(&a, B), 3);
    // Each shard has its channel: one that is full keeps nothing from
    // another.
    let elsewhere = Term::Pid(Id::new(B + 1, 1).expect("a pid"));
    let other = spawn(&mut a, "relay", &[elsewhere], false);
    settle(&mut a);
    a.send(other, &message).expect("is taken");
    assert_eq!(exit_of(&settle(&mut a), other), None);
    assert_eq!(depth(&a, B + 1), 1);
}

/// What a channel holds counts for the memory of its shard
/// (specification §7.6): all of it, and for what spawning and sending
/// are held against the records that are in memory only. Those with a
/// row do not: whether the shard has read them cannot be seen (X15).
#[test]
fn what_a_channel_holds_is_part_of_what_the_shard_counts_of_its_memory() {
    let far = Term::Pid(Id::new(B, 1).expect("a pid"));
    // What a small integer counts as.
    let one = u64::try_from(document(&int(1)).len() - 1).expect("small");
    let mut counted = Vec::new();
    for stored in [false, true] {
        let store = MemoryStore::new();
        let mut a = shard_with(A, stored.then_some(&store), Config::default());
        assert_eq!(a.memory(), (0, 0));
        // Actors that send in one turn and end: nothing of them is left
        // to count.
        let send = |a: &mut Shard, count: i64, durable: bool| {
            spawn(a, "burst", &[far.clone(), int(count)], durable);
            settle(a);
            assert_eq!(a.actors(), 0);
            a.memory()
        };
        let mut seen = Vec::new();
        // Two of a volatile actor: in memory only.
        seen.push(send(&mut a, 2, false));
        // One of a durable actor, which has a row, and with it those
        // before it.
        seen.push(send(&mut a, 1, true));
        // And one more that has none.
        seen.push(send(&mut a, 1, false));
        // An answer for the first two, and for all.
        let batch = channel::read(&a.batch(B).expect("a batch")).expect("a batch");
        a.acked(B, batch.records[1].0).expect("an answer");
        assert!(a.persist());
        seen.push(a.memory());
        a.acked(B, batch.records[3].0).expect("an answer");
        assert!(a.persist());
        seen.push(a.memory());
        a.check().expect("agrees with itself");
        let expected = [(2, 2), (0, 3), (1, 4), (1, 2), (0, 0)];
        assert_eq!(seen, expected.map(|(loose, all)| (loose * one, all * one)));
        counted.push(seen);
    }
    // With a store and without one it is the same.
    assert_eq!(counted[0], counted[1]);
}

/// A shard that is built again counts the records it stored, and none
/// of them against its budget.
#[test]
fn a_shard_that_is_built_again_counts_the_records_it_stored() {
    let store = MemoryStore::new();
    let limited = Config {
        max_outbox_messages: 4,
        ..Config::default()
    };
    let mut a = shard_with(A, Some(&store), limited);
    let far = Term::Pid(Id::new(B, 1).expect("a pid"));
    let feeder = spawn(&mut a, "feed", &[far.clone(), int(3)], true);
    let records = settle(&mut a);
    assert_eq!(reason(&a, &records, feeder), Some(atom("done")));
    let before = a.memory();
    drop(a);
    store.lose();
    let mut a = shard_with(A, Some(&store), limited);
    settle(&mut a);
    assert_eq!(a.memory(), before);
    assert_eq!(depth(&a, B), 3);
    // The limit is held against them: one more fits, and no second.
    let late = spawn(&mut a, "feed", &[far, int(2)], true);
    let records = settle(&mut a);
    assert_eq!(exit_of(&records, late), Some(&Exit::OutboxFull));
    assert_eq!(depth(&a, B), 4);
}

// The levels of a build (contract 10 §6).

/// A durable feeder in a shard at `level` that sends five numbers to a
/// durable collector of another: the two stores, and the first batch.
fn fed_at(level: u32) -> (MemoryStore, MemoryStore, Vec<u8>) {
    let config = Config {
        level,
        ..Config::default()
    };
    let (store_a, store_b) = (MemoryStore::new(), MemoryStore::new());
    let mut a = shard_with(A, Some(&store_a), config);
    // The other shard is of the oldest level: every build reads what a
    // build of its deployment writes.
    let mut b = shard(B, Some(&store_b));
    let collector = spawn(&mut b, "collect", &[int(5)], true);
    settle(&mut b);
    spawn(&mut a, "feed", &[Term::Pid(collector), int(5)], true);
    settle(&mut a);
    let batch = a.batch(B).expect("a batch");
    let records = carry(&mut a, &mut b);
    assert_eq!(
        reason(&b, &records, collector),
        Some(list((1..=5).map(int).collect()))
    );
    (store_a, store_b, batch)
}

#[test]
fn a_shard_is_opened_at_a_level_of_its_build_only() {
    use ravm_core::shard::{LEVELS, OpenError};
    for level in [0, LEVELS.1 + 1, u32::MAX] {
        let (atoms, release) = parts(A);
        let config = Config {
            level,
            ..Config::default()
        };
        let store = MemoryStore::new();
        let opened = Shard::open(A, config, atoms, release, Box::new(store.clone()));
        assert!(
            matches!(opened, Err(OpenError::Level(refused)) if refused == level),
            "{level}"
        );
        // Nothing was written for it.
        assert_eq!(store.rows(), vec![]);
    }
    assert_eq!(Config::default().level, LEVELS.0);
}

/// What the release before a new level reads is all a shard at the
/// level before it writes, whatever its build could write: a release
/// stores and sends nothing new before it is kept (contract 10 §6.2).
#[test]
fn a_shard_at_the_first_level_writes_nothing_of_a_later_one() {
    let (store_a, store_b, batch) = fed_at(1);
    assert_eq!(batch[0], channel::VERSION);
    for store in [&store_a, &store_b] {
        let [format] = format(store)[..] else {
            panic!("a small number");
        };
        assert!(u64::from(format) <= rows::FORMAT_RELEASES, "{format}");
    }
}

#[cfg(not(feature = "rehearsal"))]
#[test]
fn a_build_refuses_the_forms_of_a_level_after_its_newest() {
    use ravm_core::shard::{LEVELS, OpenError};
    assert_eq!(LEVELS, (1, 1));
    let (store_a, _, mut batch) = fed_at(1);
    // The batch of a later level is refused, to be sent again.
    batch[0] = channel::VERSION + 1;
    let mut b = shard(B, None);
    assert_eq!(b.deliver(&batch), Err(DeliverError::BadVersion));
    // And so is its store, whole.
    store_a
        .clone()
        .put("meta", b"format", &rows::number(rows::FORMAT_RELEASES + 1))
        .expect("puts");
    let (atoms, release) = parts(A);
    let opened = Shard::open(A, Config::default(), atoms, release, Box::new(store_a));
    assert!(matches!(opened, Err(OpenError::Format(5))));
}

#[cfg(feature = "rehearsal")]
#[test]
fn a_shard_at_the_level_of_the_rehearsal_writes_its_forms_and_does_not_go_back() {
    use ravm_core::shard::{LEVELS, OpenError};
    assert_eq!(LEVELS, (1, 2));
    // A shard of the level before reads the batch: `fed_at` carries it.
    let (store_a, store_b, batch) = fed_at(2);
    assert_eq!(batch[0], channel::NEWEST);
    assert_eq!(format(&store_a), rows::number(rows::FORMAT_REHEARSAL));
    assert!(format(&store_b) < rows::number(rows::FORMAT_REHEARSAL));
    // The store is of its level for good.
    let (atoms, release) = parts(A);
    let opened = Shard::open(
        A,
        Config::default(),
        atoms,
        release,
        Box::new(store_a.clone()),
    );
    assert!(matches!(opened, Err(OpenError::Level(1))));
    let again = shard_with(
        A,
        Some(&store_a),
        Config {
            level: 2,
            ..Config::default()
        },
    );
    again.check_stored().expect("is what the store holds");
    // A store of the level before is raised by its first commit there,
    // and by nothing before it.
    let mut raised = shard_with(
        B,
        Some(&store_b),
        Config {
            level: 2,
            ..Config::default()
        },
    );
    assert!(raised.persist());
    assert_eq!(format(&store_b), rows::number(rows::FORMAT_REHEARSAL));
}
