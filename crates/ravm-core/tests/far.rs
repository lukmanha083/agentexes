//! Links, monitors, exit signals and exits between the actors of two
//! shards (contract 08 §4, contract 05 §4): the tests of `signals.rs`
//! that make sense across shards, with the two actors in two shards and
//! a host that carries the channels between them.

mod common;

use common::vm::{atom, int, tuple};
use ravm_core::atoms::AtomTable;
use ravm_core::channel::{self, Body};
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::{Class, Process};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard, TOLD_REDUCTIONS};
use ravm_core::store::{MemoryStore, rows};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::{Id, Term};

const SOURCE: &str = include_str!("signals.rasm");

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

fn shard_with(id: u32, store: Option<&MemoryStore>, config: Config) -> Shard {
    let (atoms, release) = parts(id);
    match store {
        Some(store) => {
            Shard::open(id, config, atoms, release, Box::new(store.clone())).expect("activates")
        }
        None => Shard::new(id, config, atoms, release),
    }
}

/// Two shards, the stores they are over if they have any, and what
/// each has recorded.
struct Pair {
    a: Shard,
    b: Shard,
    stores: Option<(MemoryStore, MemoryStore)>,
    records: (Vec<Record>, Vec<Record>),
}

/// Runs shard slices until nothing is runnable, and holds the shard
/// against itself and its store after each.
fn settle(shard: &mut Shard, records: &mut Vec<Record>) {
    for _ in 0..1_000_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        assert_ne!(progress, Progress::Stopped);
        shard.check().expect("agrees with itself");
        shard.check_stored().expect("is what the store holds");
        if progress == Progress::Idle {
            return;
        }
    }
    panic!("still runnable");
}

/// Carries what `from` has for `to`, and the answers back, until it
/// holds nothing for it. Returns whether anything was carried.
fn carry(from: &mut Shard, to: &mut Shard, records: &mut Vec<Record>) -> bool {
    let mut carried = false;
    while let Some(batch) = from.batch(to.id()) {
        carried = true;
        let before = records.len();
        to.deliver(&batch).expect("is taken");
        settle(to, records);
        let marks: Vec<_> = records[before..]
            .iter()
            .filter_map(|record| match record {
                Record::Applied { peer, mark } if *peer == from.id() => Some(*mark),
                _ => None,
            })
            .collect();
        let [mark] = marks[..] else {
            panic!("one batch has one answer");
        };
        from.acked(to.id(), mark).expect("an answer");
        assert!(from.persist());
        from.check().expect("agrees with itself");
        from.check_stored().expect("is what the store holds");
    }
    carried
}

impl Pair {
    fn new(stored: bool) -> Self {
        Self::with(stored, Config::default())
    }

    fn with(stored: bool, config: Config) -> Self {
        let stores = stored.then(|| (MemoryStore::new(), MemoryStore::new()));
        let (a, b) = match &stores {
            Some((a, b)) => (Some(a), Some(b)),
            None => (None, None),
        };
        Self {
            a: shard_with(A, a, config),
            b: shard_with(B, b, config),
            stores,
            records: (Vec::new(), Vec::new()),
        }
    }

    fn of(&mut self, id: u32) -> &mut Shard {
        if id == A { &mut self.a } else { &mut self.b }
    }

    /// Spawns s:`function` in the shard `id`, volatile.
    fn spawn(&mut self, id: u32, function: &str, arguments: &[Term]) -> Id {
        self.spawn_as(id, function, arguments, false)
    }

    fn spawn_as(&mut self, id: u32, function: &str, arguments: &[Term], durable: bool) -> Id {
        let shard = self.of(id);
        let module = shard.atoms().lookup("s").expect("module atom");
        let function = shard.atoms().lookup(function).expect("function atom");
        shard
            .spawn_durable(module, function, arguments, Priority::Normal, durable)
            .expect("spawns")
    }

    /// Sends `message` to `to` from outside.
    fn tell(&mut self, to: Id, message: Term) {
        self.of(to.shard).send(to, &message).expect("is taken");
    }

    /// Runs both shards and carries both channels until neither has
    /// anything to do or to give.
    fn rest(&mut self) {
        for _ in 0..1_000 {
            settle(&mut self.a, &mut self.records.0);
            settle(&mut self.b, &mut self.records.1);
            let there = carry(&mut self.a, &mut self.b, &mut self.records.1);
            let back = carry(&mut self.b, &mut self.a, &mut self.records.0);
            if !there && !back && !self.a.is_runnable() && !self.b.is_runnable() {
                return;
            }
        }
        panic!("the shards do not come to rest");
    }

    /// How `pid` ended, if it has.
    fn ended(&self, pid: Id) -> Option<End> {
        let (shard, records) = if pid.shard == A {
            (&self.a, &self.records.0)
        } else {
            (&self.b, &self.records.1)
        };
        records.iter().find_map(|record| match record {
            Record::Exited {
                pid: exited,
                exit,
                remains,
            } if *exited == pid => Some(end(shard, exit, remains)),
            _ => None,
        })
    }

    fn end_of(&self, pid: Id) -> End {
        self.ended(pid)
            .unwrap_or_else(|| panic!("{pid:?} did not exit"))
    }

    /// Whether `pid` is alive, and has nothing in its mailbox.
    fn waits(&self, pid: Id) -> bool {
        let shard = if pid.shard == A { &self.a } else { &self.b };
        self.ended(pid).is_none() && shard.mailbox(pid) == Some(0)
    }

    /// The rows of `table` in the store of the shard `id`.
    fn table(&self, id: u32, table: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
        let (a, b) = self.stores.as_ref().expect("stores");
        let store = if id == A { a } else { b };
        store
            .rows()
            .into_iter()
            .filter(|(name, _, _)| name == table)
            .map(|(_, key, value)| (key, value))
            .collect()
    }
}

/// How an actor ended.
#[derive(Debug, Clone, PartialEq)]
enum End {
    Normal,
    /// It raised `exit` with this reason.
    Exit(Term),
    /// An exit signal with this reason ended it.
    Signal(Term),
    Other(Exit),
}

fn end(shard: &Shard, exit: &Exit, remains: &Process) -> End {
    match exit {
        Exit::Normal => End::Normal,
        Exit::Raised {
            class: Class::Exit,
            reason,
        } => End::Exit(
            remains
                .arena()
                .export(*reason, shard.atoms())
                .expect("a term"),
        ),
        Exit::Signal(reason) => End::Signal(reason.term().expect("a reason")),
        other => End::Other(other.clone()),
    }
}

fn pid(id: Id) -> Term {
    Term::Pid(id)
}

fn signalled(reason: &str) -> End {
    End::Signal(atom(reason))
}

/// The message an exit signal from `from` becomes.
fn exit_message(from: Id, reason: Term) -> Term {
    tuple(vec![atom("EXIT"), pid(from), reason])
}

/// A Pid of the shard `id` that names no actor.
fn nobody(id: u32) -> Id {
    Id::new(id, 900_000).expect("serial")
}

/// The elements of the tuple an actor ended with.
fn elements(end: End) -> Vec<Term> {
    let End::Exit(Term::Tuple(tuple)) = &end else {
        panic!("{end:?}");
    };
    tuple.elements().to_vec()
}

/// The document of `term` as a channel carries it.
fn document(term: &Term) -> Vec<u8> {
    encode_document(term, Context::Channel, usize::MAX).expect("encodes")
}

fn down(reference: Term, target: Id, reason: Term) -> Term {
    tuple(vec![atom("DOWN"), reference, pid(target), reason])
}

// Contract 05 §4.1 and §4.2, over a channel.

#[test]
fn a_linked_actor_of_another_shard_ends_with_its_partner_unless_it_traps_exits() {
    for stored in [false, true] {
        let mut pair = Pair::new(stored);
        let target = pair.spawn(B, "idle", &[]);
        let linked = pair.spawn(A, "link_wait", &[pid(target)]);
        let trapping = pair.spawn(A, "trap_link_wait", &[pid(target)]);
        pair.rest();
        assert!(pair.waits(linked) && pair.waits(trapping) && pair.waits(target));
        pair.tell(target, atom("boom"));
        pair.rest();
        assert_eq!(pair.end_of(target), End::Exit(atom("boom")));
        assert_eq!(pair.end_of(linked), signalled("boom"));
        assert_eq!(
            pair.end_of(trapping),
            End::Exit(exit_message(target, atom("boom")))
        );
        // And the other way: the one that linked ends, and the one it
        // linked with is told.
        let target = pair.spawn(B, "idle", &[]);
        let linked = pair.spawn(A, "link_wait", &[pid(target)]);
        pair.rest();
        pair.tell(linked, atom("bang"));
        pair.rest();
        assert_eq!(pair.end_of(linked), End::Exit(atom("bang")));
        assert_eq!(pair.end_of(target), signalled("bang"));
    }
}

#[test]
fn a_normal_exit_ends_no_partner_of_another_shard_and_is_told_to_one_that_traps() {
    let mut pair = Pair::new(false);
    let plain = pair.spawn(B, "idle", &[]);
    let trapping = pair.spawn(B, "trap", &[]);
    let first = pair.spawn(A, "link_return", &[pid(plain)]);
    let second = pair.spawn(A, "link_return", &[pid(trapping)]);
    pair.rest();
    assert_eq!(
        (pair.end_of(first), pair.end_of(second)),
        (End::Normal, End::Normal)
    );
    assert!(pair.waits(plain));
    assert_eq!(
        pair.end_of(trapping),
        End::Exit(exit_message(second, atom("normal")))
    );
}

#[test]
fn the_reason_is_any_term_that_may_leave_the_shard() {
    let mut pair = Pair::new(true);
    let target = pair.spawn(B, "idle", &[]);
    let trapping = pair.spawn_as(A, "trap_link_wait", &[pid(target)], true);
    pair.rest();
    // A reason with a Pid and an atom the other shard has not.
    let reason = tuple(vec![atom("an_atom_of_b_only"), pid(target), int(7)]);
    pair.tell(target, reason.clone());
    pair.rest();
    assert_eq!(
        pair.end_of(trapping),
        End::Exit(exit_message(target, reason))
    );
    assert!(pair.a.atoms().lookup("an_atom_of_b_only").is_some());
}

#[test]
fn a_link_with_nobody_of_another_shard_is_an_exit_signal_with_noproc() {
    let mut pair = Pair::new(false);
    let linked = pair.spawn(A, "link_wait", &[pid(nobody(B))]);
    let trapping = pair.spawn(A, "trap_link_wait", &[pid(nobody(B))]);
    // Until the other shard has answered the link stands.
    settle(&mut pair.a, &mut pair.records.0);
    assert!(pair.waits(linked) && pair.waits(trapping));
    pair.rest();
    assert_eq!(pair.end_of(linked), signalled("noproc"));
    assert_eq!(
        pair.end_of(trapping),
        End::Exit(exit_message(nobody(B), atom("noproc")))
    );
}

#[test]
fn a_link_that_is_removed_tells_nobody_in_either_shard() {
    let mut pair = Pair::new(true);
    let first = pair.spawn(B, "idle", &[]);
    let second = pair.spawn_as(B, "idle", &[], true);
    let unlinked = pair.spawn(A, "link_unlink_wait", &[pid(first)]);
    let other = pair.spawn_as(A, "link_unlink_wait", &[pid(second)], true);
    pair.rest();
    // No row of the link is left on either side, nor of the unlink,
    // which was answered.
    assert_eq!(
        (pair.table(A, "relation"), pair.table(B, "relation")),
        (vec![], vec![])
    );
    assert_eq!(
        (pair.table(A, "volatile"), pair.table(B, "volatile")),
        (vec![], vec![])
    );
    pair.tell(first, atom("boom"));
    pair.rest();
    assert!(pair.waits(unlinked));
    pair.tell(other, atom("bang"));
    pair.rest();
    assert_eq!(pair.end_of(other), End::Exit(atom("bang")));
    assert!(pair.waits(second));
}

/// Contract 08 §4.2, X7: an actor unlinks an actor of another shard
/// while that one links it. The two records cross, and neither side is
/// left with a link whose other end tells it nothing.
#[test]
fn a_link_that_crosses_an_unlink_leaves_no_link() {
    let mut pair = Pair::new(true);
    // The actor that unlinks, which is not there yet.
    let first = Id::new(A, pair.a.next_serials()[0]).expect("a serial");
    let second = pair.spawn_as(B, "trap_link_wait", &[pid(first)], true);
    settle(&mut pair.b, &mut pair.records.1);
    assert_eq!(
        pair.spawn_as(A, "link_unlink_wait", &[pid(second)], true),
        first
    );
    settle(&mut pair.a, &mut pair.records.0);
    // It has linked and unlinked, and has one unlink that is not
    // answered; the other has linked it.
    let own = first.serial.get();
    assert_eq!(
        pair.table(A, "relation"),
        [(rows::unlinks(own, second), vec![1])]
    );
    assert_eq!(
        pair.table(B, "relation"),
        [(rows::link(second.serial.get(), first), vec![])]
    );
    // The link of the other arrives first: it is passed over.
    assert!(carry(&mut pair.b, &mut pair.a, &mut pair.records.0));
    assert_eq!(
        pair.table(A, "relation"),
        [(rows::unlinks(own, second), vec![1])]
    );
    // Then its own link and unlink arrive there, and the answer here.
    pair.rest();
    assert_eq!(
        (pair.table(A, "relation"), pair.table(B, "relation")),
        (vec![], vec![])
    );
    pair.tell(first, atom("boom"));
    pair.rest();
    assert_eq!(pair.end_of(first), End::Exit(atom("boom")));
    assert!(pair.waits(second));

    // A link that is made after the unlink was answered stands.
    let third = pair.spawn(A, "link_wait", &[pid(second)]);
    pair.rest();
    pair.tell(third, atom("bang"));
    pair.rest();
    assert_eq!(
        pair.end_of(second),
        End::Exit(exit_message(third, atom("bang")))
    );
}

#[test]
fn an_exit_goes_through_links_between_shards_and_back() {
    let mut pair = Pair::new(false);
    let first = pair.spawn(A, "idle", &[]);
    let second = pair.spawn(B, "link_wait", &[pid(first)]);
    let third = pair.spawn(A, "link_wait", &[pid(second)]);
    let last = pair.spawn(B, "trap_link_wait", &[pid(third)]);
    pair.rest();
    pair.tell(first, atom("boom"));
    pair.rest();
    assert_eq!(pair.end_of(second), signalled("boom"));
    assert_eq!(pair.end_of(third), signalled("boom"));
    assert_eq!(
        pair.end_of(last),
        End::Exit(exit_message(third, atom("boom")))
    );
}

// Contract 05 §4.3, over a channel.

#[test]
fn an_exit_signal_ends_its_target_in_another_shard_or_becomes_a_message() {
    for stored in [false, true] {
        let mut pair = Pair::new(stored);
        let plain = pair.spawn(B, "idle", &[]);
        let trapping = pair.spawn(B, "trap", &[]);
        let spared = pair.spawn(B, "idle", &[]);
        let killed = pair.spawn(B, "trap", &[]);
        pair.rest();
        pair.spawn(A, "op_signal", &[pid(plain), atom("boom")]);
        let sender = pair.spawn_as(A, "op_signal", &[pid(trapping), atom("boom")], stored);
        pair.spawn(A, "op_signal", &[pid(spared), atom("normal")]);
        pair.spawn(A, "op_signal", &[pid(killed), atom("kill")]);
        pair.spawn(A, "op_signal", &[pid(nobody(B)), atom("boom")]);
        pair.rest();
        assert_eq!(pair.end_of(plain), signalled("boom"));
        assert_eq!(
            pair.end_of(trapping),
            End::Exit(exit_message(sender, atom("boom")))
        );
        assert!(pair.waits(spared));
        // Not `kill`, and no trapping saves from it.
        assert_eq!(pair.end_of(killed), signalled("killed"));
    }
}

#[test]
fn an_exit_signal_keeps_its_place_before_a_later_message() {
    let mut pair = Pair::new(false);
    let target = pair.spawn(B, "trap_two", &[]);
    pair.rest();
    let sender = pair.spawn(A, "signal_then_send", &[pid(target), atom("boom")]);
    pair.rest();
    // {Second, First}.
    assert_eq!(
        elements(pair.end_of(target)),
        [atom("after"), exit_message(sender, atom("boom"))]
    );
}

// Contract 05 §4.5, over a channel.

#[test]
fn a_monitor_on_an_actor_of_another_shard_gets_one_down_with_the_reason() {
    for stored in [false, true] {
        let mut pair = Pair::new(stored);
        let target = pair.spawn_as(B, "idle", &[], stored);
        let watcher = pair.spawn_as(A, "monitor", &[pid(target)], stored);
        let twice = pair.spawn(A, "monitor_twice", &[pid(target)]);
        pair.rest();
        assert!(pair.waits(watcher) && pair.waits(target));
        if stored {
            // The target has a row for each monitor, under a reference
            // of the other shard; the watcher one under its own.
            assert_eq!(pair.table(B, "relation").len(), 3);
            assert_eq!(pair.table(A, "relation").len(), 1);
            assert_eq!(pair.table(A, "volatile").len(), 2);
        }
        pair.tell(target, atom("boom"));
        pair.rest();
        let [reference, message] = &elements(pair.end_of(watcher))[..] else {
            panic!("a pair");
        };
        assert!(matches!(reference, Term::Reference(id) if id.shard == A));
        assert_eq!(*message, down(reference.clone(), target, atom("boom")));
        let [first, second, one, other] = &elements(pair.end_of(twice))[..] else {
            panic!("four");
        };
        assert_ne!(first, second);
        let downs = [
            down(first.clone(), target, atom("boom")),
            down(second.clone(), target, atom("boom")),
        ];
        assert!(downs.contains(one) && downs.contains(other) && one != other);
        if stored {
            assert_eq!(
                (pair.table(A, "relation"), pair.table(B, "relation")),
                (vec![], vec![])
            );
        }
    }
}

#[test]
fn a_monitor_on_nobody_of_another_shard_gets_its_down_from_there() {
    let mut pair = Pair::new(false);
    let watcher = pair.spawn(A, "monitor", &[pid(nobody(B))]);
    settle(&mut pair.a, &mut pair.records.0);
    assert!(pair.waits(watcher));
    pair.rest();
    let [reference, message] = &elements(pair.end_of(watcher))[..] else {
        panic!("a pair");
    };
    assert_eq!(*message, down(reference.clone(), nobody(B), atom("noproc")));
}

/// A monitor and a link that were made while nothing was carried have not
/// arrived when their target ends: the target's shard never knew of them,
/// and answers them as those of an actor that is not there (contract 08
/// §4.2), once, however the target ended.
#[test]
fn a_monitor_and_a_link_that_had_not_arrived_when_their_target_ended_are_answered_noproc() {
    for (stored, lost) in [(false, false), (true, false), (true, true)] {
        let mut pair = Pair::new(stored);
        // A target that is lost with its shard's memory is volatile.
        let target = pair.spawn_as(B, "idle", &[], stored && !lost);
        pair.rest();
        let watcher = pair.spawn_as(A, "monitor", &[pid(target)], stored);
        let linked = pair.spawn_as(A, "trap_link_wait", &[pid(target)], stored);
        // The records are made, and are not carried.
        settle(&mut pair.a, &mut pair.records.0);
        assert!(pair.waits(watcher) && pair.waits(linked) && pair.waits(target));
        assert_eq!(pair.a.channels(), [B]);
        if lost {
            let (_, store) = pair.stores.clone().expect("stores");
            store.lose();
            pair.b = shard_with(B, Some(&store), Config::default());
            pair.records.1.clear();
        } else {
            pair.tell(target, atom("boom"));
        }
        settle(&mut pair.b, &mut pair.records.1);
        // Nobody of the other shard was told: none was known there.
        assert_eq!(pair.b.channels(), []);
        assert!(pair.waits(watcher) && pair.waits(linked));
        pair.rest();
        let [reference, message] = &elements(pair.end_of(watcher))[..] else {
            panic!("a pair");
        };
        assert_eq!(*message, down(reference.clone(), target, atom("noproc")));
        assert_eq!(
            pair.end_of(linked),
            End::Exit(exit_message(target, atom("noproc")))
        );
        // Once: nothing is left in either shard that would tell again.
        pair.rest();
        assert_eq!((pair.a.channels(), pair.b.channels()), (vec![], vec![]));
        if stored {
            assert_eq!(
                (pair.table(A, "relation"), pair.table(B, "relation")),
                (vec![], vec![])
            );
            assert_eq!(
                (pair.table(A, "volatile"), pair.table(B, "volatile")),
                (vec![], vec![])
            );
        }
    }
}

#[test]
fn a_monitor_that_is_removed_gets_nothing_from_another_shard() {
    let mut pair = Pair::new(true);
    let target = pair.spawn_as(B, "idle", &[], true);
    let watcher = pair.spawn_as(A, "demonitor", &[pid(target)], true);
    pair.rest();
    assert_eq!(
        (pair.table(A, "relation"), pair.table(B, "relation")),
        (vec![], vec![])
    );
    pair.tell(target, atom("boom"));
    pair.rest();
    assert!(pair.waits(watcher));
}

#[test]
fn the_monitors_an_actor_held_on_actors_of_another_shard_end_with_it() {
    let mut pair = Pair::new(true);
    let target = pair.spawn_as(B, "idle", &[], true);
    let durable = pair.spawn_as(A, "monitor", &[pid(target)], true);
    let volatile = pair.spawn(A, "monitor", &[pid(target)]);
    pair.rest();
    assert_eq!(pair.table(B, "relation").len(), 2);
    assert!(pair.a.kill(durable) && pair.a.kill(volatile));
    pair.rest();
    assert_eq!(pair.table(B, "relation"), []);
    assert_eq!(
        (pair.table(A, "relation"), pair.table(A, "volatile")),
        (vec![], vec![])
    );
    assert!(pair.waits(target));
}

// Contract 08 §4.2, §6.3: records as a shard may be given them.

/// A batch of the shard B for the shard A with these records, from the
/// position `first` on.
fn batch(first: u64, bodies: &[Body]) -> Vec<u8> {
    let mut batch = channel::head(B, A, bodies.len());
    for (number, body) in (first..).zip(bodies) {
        channel::push(&mut batch, (1, number), &body.encode());
    }
    batch
}

#[test]
fn a_reason_that_does_not_decode_is_invalid_reason_and_the_signal_arrives() {
    let mut pair = Pair::new(true);
    let far = nobody(B);
    let linked = pair.spawn_as(A, "trap_link_wait", &[pid(far)], true);
    let watcher = pair.spawn_as(A, "monitor", &[pid(far)], true);
    let trapping = pair.spawn_as(A, "trap", &[], true);
    settle(&mut pair.a, &mut pair.records.0);
    // The reference of the monitor, from its row.
    let reference = pair
        .table(A, "relation")
        .iter()
        .find_map(|(key, _)| (key[8] == rows::MONITOR).then(|| key[9..].to_vec()))
        .map(|bytes| u64::from_be_bytes(bytes.try_into().expect("eight bytes")))
        .expect("a monitor");
    let bad = [1, 0xFF];
    let bodies = [
        Body::Exit {
            from: far.serial.get(),
            to: linked.serial.get(),
            reason: &bad,
        },
        Body::Down {
            reference,
            from: far.serial.get(),
            to: watcher.serial.get(),
            reason: &bad,
        },
        Body::Signal {
            from: far.serial.get(),
            to: trapping.serial.get(),
            reason: &[],
        },
    ];
    pair.a.deliver(&batch(1, &bodies)).expect("is taken");
    settle(&mut pair.a, &mut pair.records.0);
    let invalid = atom("invalid_reason");
    assert_eq!(
        pair.end_of(linked),
        End::Exit(exit_message(far, invalid.clone()))
    );
    let [_, message] = &elements(pair.end_of(watcher))[..] else {
        panic!("a pair");
    };
    assert!(
        matches!(message, Term::Tuple(tuple) if tuple.elements()[3] == invalid && tuple.elements()[2] == pid(far))
    );
    assert_eq!(pair.end_of(trapping), End::Exit(exit_message(far, invalid)));
    assert_eq!(pair.a.dropped(), (0, 0));
}

#[test]
fn a_record_for_what_is_not_there_does_nothing_or_is_answered() {
    let mut pair = Pair::new(true);
    let far = nobody(B);
    let reason = document(&atom("boom"));
    let plain = pair.spawn_as(A, "idle", &[], true);
    let watcher = pair.spawn_as(A, "monitor", &[pid(far)], true);
    settle(&mut pair.a, &mut pair.records.0);
    let before = pair.table(A, "relation");
    let (nobody, plain_serial) = (nobody(A).serial.get(), plain.serial.get());
    let bodies = [
        // An exit for an actor that has no link with its sender, and
        // one for nobody.
        Body::Exit {
            from: 5,
            to: plain_serial,
            reason: &reason,
        },
        Body::Exit {
            from: 5,
            to: nobody,
            reason: &reason,
        },
        // A down for a monitor nobody holds, and one for a monitor that
        // is on another actor.
        Body::Down {
            reference: 1 << 40,
            from: 5,
            to: plain_serial,
            reason: &reason,
        },
        Body::Down {
            reference: 1 << 40,
            from: 5,
            to: watcher.serial.get(),
            reason: &reason,
        },
        // An answer to no unlink, and the end of no monitor.
        Body::Unlinked {
            from: 5,
            to: plain_serial,
        },
        Body::Demonitor {
            reference: 9,
            from: 5,
            to: plain_serial,
        },
        Body::Signal {
            from: 5,
            to: nobody,
            reason: &reason,
        },
    ];
    pair.a.deliver(&batch(1, &bodies)).expect("is taken");
    settle(&mut pair.a, &mut pair.records.0);
    assert!(pair.waits(plain) && pair.waits(watcher));
    assert_eq!(pair.table(A, "relation"), before);
    assert_eq!(
        pair.table(A, "outbox").len(),
        1,
        "the monitor of the watcher"
    );

    // What asks something of nobody is answered: a link with `noproc`,
    // a monitor with its down, an unlink with `unlinked`.
    let bodies = [
        Body::Link {
            from: 5,
            to: nobody,
        },
        Body::Monitor {
            reference: 7,
            from: 5,
            to: nobody,
        },
        Body::Unlink {
            from: 5,
            to: nobody,
        },
        Body::Unlink {
            from: 5,
            to: plain_serial,
        },
    ];
    pair.a.deliver(&batch(8, &bodies)).expect("is taken");
    settle(&mut pair.a, &mut pair.records.0);
    let noproc = document(&atom("noproc"));
    let answers: Vec<Vec<u8>> = pair
        .table(A, "outbox")
        .into_iter()
        .skip(1)
        .map(|(_, body)| body)
        .collect();
    assert_eq!(
        answers,
        [
            Body::Exit {
                from: nobody,
                to: 5,
                reason: &noproc
            }
            .encode(),
            Body::Down {
                reference: 7,
                from: nobody,
                to: 5,
                reason: &noproc
            }
            .encode(),
            Body::Unlinked {
                from: nobody,
                to: 5
            }
            .encode(),
            Body::Unlinked {
                from: plain_serial,
                to: 5
            }
            .encode(),
        ]
    );
}

// Contract 05 §4.9, contract 08 §7.4: a shard that lost its memory.

/// A volatile actor of A that actors of B are linked with and monitor,
/// and a durable one beside it. A's memory is lost, and its store
/// fails at the write `fuse` of the life that follows, if it writes so
/// many. Returns whether it did.
fn lost_at(fuse: Option<u64>) -> bool {
    let mut pair = Pair::new(true);
    let lost = pair.spawn(A, "idle", &[]);
    let kept = pair.spawn_as(A, "idle", &[], true);
    let linked = pair.spawn_as(B, "trap_link_two", &[pid(lost)], true);
    let watcher = pair.spawn_as(B, "monitor_hold", &[pid(lost)], true);
    let steady = pair.spawn_as(B, "trap_link_two", &[pid(kept)], true);
    // One that the lost actor monitors, and one it is linked with from
    // its own side.
    let target = pair.spawn_as(B, "idle", &[], true);
    let holder = pair.spawn(A, "monitor", &[pid(target)]);
    pair.rest();
    assert_eq!(pair.table(A, "volatile").len(), 3);
    // Two links, a monitor, and a monitor of the other shard.
    assert_eq!(pair.table(B, "relation").len(), 4);

    // The memory of A is lost, perhaps more than once.
    let (store, _) = pair.stores.clone().expect("stores");
    let mut failed = false;
    pair.a = shard_with(A, Some(&store), Config::default());
    if let Some(fuse) = fuse {
        store.fail_after(fuse);
        for _ in 0..10_000 {
            if pair.a.run() != Progress::More {
                break;
            }
        }
        failed = pair.a.stopped().is_some();
        store.lose();
        pair.a = shard_with(A, Some(&store), Config::default());
    }
    pair.records.0.clear();
    pair.rest();
    // Every actor of B is told of the lost actors, and the monitor a
    // lost actor held is gone there.
    assert_eq!(pair.table(A, "volatile"), []);
    assert_eq!(
        pair.table(B, "relation"),
        [(rows::link(steady.serial.get(), kept), vec![])]
    );
    assert!(pair.waits(target) && pair.waits(steady) && pair.waits(kept));
    assert!(pair.ended(holder).is_some() || pair.a.mailbox(holder).is_none());
    // Once: no second message comes.
    pair.b.advance(1_000);
    pair.rest();
    let restart = atom("shard_restart");
    assert_eq!(
        elements(pair.end_of(linked)),
        [exit_message(lost, restart.clone()), atom("none")],
        "fuse {fuse:?}"
    );
    assert!(pair.waits(watcher) || pair.b.mailbox(watcher) == Some(0));
    pair.tell(watcher, atom("go"));
    pair.rest();
    let [reference, message] = &elements(pair.end_of(watcher))[..] else {
        panic!("a pair");
    };
    assert_eq!(*message, down(reference.clone(), lost, restart));
    // The durable actor is there as before, and its link holds.
    pair.tell(kept, atom("boom"));
    pair.rest();
    pair.b.advance(2_000);
    pair.rest();
    assert_eq!(
        elements(pair.end_of(steady)),
        [exit_message(kept, atom("boom")), atom("none")]
    );
    failed
}

#[test]
fn a_shard_that_lost_its_volatile_actors_tells_the_actors_of_another_shard_once() {
    assert!(!lost_at(None));
    let mut fuse = 0;
    // Until a life in which the store did not fail any more.
    while lost_at(Some(fuse)) {
        fuse += 1;
        assert!(fuse < 1_000);
    }
    assert!(fuse > 4, "the store failed at {fuse} writes only");
}

/// A reason is copied into the record of each actor of another shard,
/// and the piece is charged for its bytes: 1 for every 32.
#[test]
fn a_large_reason_told_to_actors_of_another_shard_is_charged_by_its_bytes() {
    const TOLD: usize = 12;
    let config = Config {
        shard_slice: 50,
        ..Config::default()
    };
    let slices = |reason: Term| {
        let mut pair = Pair::with(false, config);
        let target = pair.spawn(A, "idle", &[]);
        for _ in 0..TOLD {
            pair.spawn(B, "link_wait", &[pid(target)]);
        }
        pair.rest();
        pair.tell(target, reason);
        let mut slices = 0;
        while pair.a.run() == Progress::More {
            slices += 1;
            pair.a.check().expect("agrees with itself");
        }
        slices
    };
    // Twelve pieces of 4 are one slice of 50; with 3,200 bytes each is
    // 104, a slice of its own.
    let large = Term::binary(vec![7; 3_200]).expect("a binary");
    assert!(slices(atom("boom")) <= 3);
    assert!(slices(large) >= TOLD);
}

// Contract 05 §4.10: an exit is the shard's work in pieces, also where
// those it tells are in another shard.

#[test]
fn an_exit_that_many_actors_of_another_shard_are_told_of_is_cut_into_slices() {
    const TOLD: usize = 60;
    let config = Config {
        shard_slice: 5 * TOLD_REDUCTIONS,
        ..Config::default()
    };
    let mut pair = Pair::with(false, config);
    let target = pair.spawn(A, "idle", &[]);
    let linked: Vec<Id> = (0..TOLD)
        .map(|_| pair.spawn(B, "link_wait", &[pid(target)]))
        .collect();
    let watchers: Vec<Id> = (0..TOLD)
        .map(|_| pair.spawn(B, "monitor", &[pid(target)]))
        .collect();
    pair.rest();
    pair.tell(target, atom("boom"));
    // Five are told in a slice, and no more.
    let mut slices = 0;
    while pair.a.run() == Progress::More {
        slices += 1;
        pair.a.check().expect("agrees with itself");
    }
    assert!(slices >= 2 * TOLD / 5, "{slices} slices");
    pair.rest();
    for actor in linked {
        assert_eq!(pair.end_of(actor), signalled("boom"));
    }
    for actor in watchers {
        let [reference, message] = &elements(pair.end_of(actor))[..] else {
            panic!("a pair");
        };
        assert_eq!(*message, down(reference.clone(), target, atom("boom")));
    }
}

// Contract 08 §8: what a limit of a channel refuses, and what it does
// not.

#[test]
fn an_exit_signal_counts_for_the_channel_and_no_other_record_is_refused() {
    let config = Config {
        max_outbox_messages: 1,
        ..Config::default()
    };
    let mut pair = Pair::with(false, config);
    let target = pair.spawn(B, "trap_two", &[]);
    // A signal and a message in one turn are one more than the channel
    // holds: nothing of the turn leaves.
    let sender = pair.spawn(A, "signal_then_send", &[pid(target), atom("boom")]);
    settle(&mut pair.a, &mut pair.records.0);
    assert_eq!(pair.end_of(sender), End::Other(Exit::OutboxFull));
    assert!(pair.a.batch(B).is_none());
    // One signal fits; and a second, of another actor, does not.
    pair.spawn(A, "op_signal", &[pid(target), atom("first")]);
    let second = pair.spawn(A, "op_signal", &[pid(target), atom("second")]);
    settle(&mut pair.a, &mut pair.records.0);
    assert_eq!(pair.end_of(second), End::Other(Exit::OutboxFull));
    // A link, a monitor and what an exit tells are never refused: the
    // channel holds more than its limit by them.
    let linked = pair.spawn(A, "link_wait", &[pid(target)]);
    let watcher = pair.spawn(A, "monitor", &[pid(target)]);
    settle(&mut pair.a, &mut pair.records.0);
    assert!(pair.waits(linked) && pair.waits(watcher));
    assert!(pair.a.kill(linked));
    settle(&mut pair.a, &mut pair.records.0);
    let batch = channel::read(&pair.a.batch(B).expect("a batch")).expect("a batch");
    assert_eq!(batch.records.len(), 4);
    // And all of it arrives.
    pair.rest();
    assert_eq!(
        elements(pair.end_of(target)),
        [
            exit_message(linked, atom("killed")),
            exit_message(
                Id::new(A, sender.serial.get() + 1).expect("a serial"),
                atom("first")
            )
        ]
    );
}
