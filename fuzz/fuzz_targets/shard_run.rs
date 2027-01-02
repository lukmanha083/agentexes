//! Any bytes that are a valid module, run as actors of a shard under an
//! event log (specification §9.7).
//!
//! The first four bytes choose the shard's configuration. The fifth says
//! how many events follow, two bytes each: what is done, and to what. The
//! rest is a module file. An event spawns an exported function with small
//! integers and Pids as arguments, sends a message, kills an actor, asks
//! one to collect, gives one a name, lets time pass, gives the shard a
//! batch of another shard, answers a part of what the shard has for that
//! one (contract 08), declares the shard a second release and asks an
//! actor to go there (specification §11), or runs shard slices.
//!
//! Nothing may panic. After every event and every slice the shard must
//! agree with itself ([`Shard::check`]) and its store must hold it
//! ([`Shard::check_stored`]), no actor may end with a fault of the
//! runtime, and the same log replayed by a shard without a store must
//! give the same sequence of actors beginning and ending and the same
//! reductions in every slice. A third replay loses shards (contract 06
//! §6.4): after half of the events, and where the first byte of an event
//! says so, the shard's memory is lost, or its store fails some writes
//! later and the shard stops. Each time it goes on with a shard that is
//! activated over the same store and recovers (06 §7), under the same
//! checks.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ravm_core::atoms::AtomTable;
use ravm_core::channel::{self, Body};
use ravm_core::code::{LoadedModule, Release};
use ravm_core::host::{Class, Kind, Resource, Seeded};
use ravm_core::shard::{AckError, Config, Exit, Priority, Progress, Record, Shard};
use ravm_core::store::MemoryStore;
use ravm_format::module::Module;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::{Id, Term};

const MODULE_LIMIT: usize = 1 << 16;
const SHARD: u32 = 1;
/// The shard at the other end of the channel (contract 08).
const PEER: u32 = 2;
/// Shard slices one replay runs, at most.
const SLICES: usize = 400;
/// The serials events are about.
const SERIALS: u64 = 12;

/// A function a log can spawn: its name and how many arguments it takes.
struct Entry {
    name: u32,
    arity: u8,
}

struct World<'a> {
    module: &'a Module,
    config: Config,
    events: &'a [[u8; 2]],
}

/// How a log is replayed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Life {
    /// By a shard without a store.
    Bare,
    /// By a shard over a store.
    Stored,
    /// Over a store, by one shard after another: a shard's memory is
    /// lost after half of the events and where the log says, and a shard
    /// stops where the log lets its store fail.
    Lives,
}

fn pid(serial: u64) -> Id {
    Id::new(SHARD, serial).expect("a serial that is not 0")
}

/// An actor of the other shard.
fn far(serial: u64) -> Id {
    Id::new(PEER, serial).expect("a serial that is not 0")
}

fn message(choice: u8) -> Term {
    match choice % 6 {
        5 => Term::Pid(far(1 + u64::from(choice) % SERIALS)),
        0 => Term::atom("hello").expect("an atom"),
        1 => Term::Integer(i64::from(choice)),
        2 => Term::Pid(pid(1 + u64::from(choice) % SERIALS)),
        3 => Term::tuple(vec![
            Term::Pid(pid(1 + u64::from(choice) % SERIALS)),
            Term::Integer(i64::from(choice)),
        ])
        .expect("a tuple"),
        _ => Term::binary(vec![choice; usize::from(choice)]).expect("a binary"),
    }
}

impl World<'_> {
    /// Replays the log. `None` if the module does not load.
    fn replay(&self, life: Life) -> Option<Vec<u64>> {
        let load = || {
            let mut atoms = AtomTable::default();
            let loaded = LoadedModule::load(self.module, SHARD, &mut atoms).ok()?;
            let mut release = Release::new();
            release.add(loaded).expect("the first module of a release");
            Some((atoms, release))
        };
        let (atoms, release) = load()?;
        let parts = self.module.parts();
        let atom = |index: u32| {
            let name = parts.atoms.get(usize::try_from(index).ok()?)?;
            atoms.lookup(name.as_str())
        };
        let module = atom(parts.name)?;
        let entries: Vec<Entry> = parts
            .functions
            .iter()
            .filter(|function| function.exported)
            .filter_map(|function| {
                Some(Entry {
                    name: atom(function.name)?,
                    arity: function.arity,
                })
            })
            .collect();

        let store = MemoryStore::new();
        let mut shard = if life == Life::Bare {
            Shard::new(SHARD, self.config, atoms, release)
        } else {
            // The store must hold the shard after every step.
            Shard::open(SHARD, self.config, atoms, release, Box::new(store.clone()))
                .expect("a new store")
        };
        shard.trace_slices(true);
        resources(&mut shard);
        let mut sequence = Vec::new();
        let mut slices = 0;
        // The requests the host was given and has not answered: it
        // loses them with the shard, and is given those of durable
        // actors again.
        let asked = std::cell::RefCell::new(Vec::<Id>::new());
        // And those of a transaction that is still open, which a host
        // makes nothing of before its commit.
        let fresh = std::cell::RefCell::new(Vec::<Id>::new());
        // The requests the host said it would make, in a transaction
        // that is still open, and those of which that is committed: it
        // makes one of the class Once only then (contract 09 §5.3).
        let marked = std::cell::RefCell::new(Vec::<Id>::new());
        let made = std::cell::RefCell::new(Vec::<Id>::new());
        let note = |shard: &mut Shard, sequence: &mut Vec<u64>| {
            for record in shard.take_records() {
                match record {
                    Record::Spawned { pid, parent, .. } => sequence.extend([
                        1,
                        pid.serial.get(),
                        parent.map_or(0, |parent| parent.serial.get()),
                    ]),
                    Record::Exited { pid, exit, .. } => {
                        let kind = match exit {
                            Exit::Normal => 0,
                            Exit::Raised { class, .. } => 1 + class as u64,
                            Exit::HeapLimit => 4,
                            Exit::TurnLimit => 5,
                            Exit::MailboxFull => 6,
                            Exit::NameConflict => 7,
                            Exit::Signal(_) => 8,
                            // `HOST_CALL` has no host yet.
                            Exit::Unsupported(_) => 9,
                            Exit::SystemLimit => 10,
                            Exit::OutboxFull => 11,
                            Exit::Fault(what) => panic!("the runtime reports a fault: {what}"),
                        };
                        sequence.extend([2, pid.serial.get(), kind]);
                    }
                    Record::Slice {
                        pid,
                        reductions,
                        beyond,
                    } => {
                        sequence.extend([3, pid.serial.get(), reductions, beyond]);
                    }
                    Record::Applied { peer, mark } => {
                        sequence.extend([4, u64::from(peer), mark.0, mark.1]);
                    }
                    Record::Wanted { .. } => panic!("no host of this target gives a module"),
                    // What the host is asked (contract 09 §3.4), and
                    // what it need not do any more.
                    Record::Requested(request) => {
                        assert_eq!(request.reference.shard, SHARD);
                        sequence.extend([
                            5,
                            request.reference.serial.get(),
                            request.actor.serial.get(),
                            u64::from(request.function),
                            request.class as u64,
                            request.until,
                            request.arguments.len() as u64,
                        ]);
                        fresh.borrow_mut().push(request.reference);
                    }
                    Record::Unwanted { reference } => {
                        sequence.extend([6, reference.serial.get()]);
                        let (mut asked, mut fresh) = (asked.borrow_mut(), fresh.borrow_mut());
                        let before = asked.len() + fresh.len();
                        asked.retain(|one| *one != reference);
                        fresh.retain(|one| *one != reference);
                        assert_eq!(
                            asked.len() + fresh.len() + 1,
                            before,
                            "not wanted, and never asked"
                        );
                    }
                }
            }
            // A shard that has stopped is to be dropped: nothing of it
            // holds.
            if shard.stopped().is_some() {
                return;
            }
            if let Err(what) = shard.check() {
                panic!("the shard does not agree with itself: {what}");
            }
            if let Err(what) = shard.check_stored() {
                panic!("the store does not hold the shard: {what}");
            }
        };
        // The memory is lost, and with it the open transaction. The next
        // life recovers under the events that follow.
        // The first serial of the life: a later life issues far larger
        // ones (contract 06 §6.3), and half of the events are about its
        // actors.
        let first = std::cell::Cell::new(1);
        // Whether the release 1 was declared: the module again, under a
        // number of its own (specification §11).
        let upgraded = std::cell::Cell::new(false);
        let revive = |shard: &mut Shard| {
            store.lose();
            asked.borrow_mut().clear();
            fresh.borrow_mut().clear();
            marked.borrow_mut().clear();
            made.borrow_mut().clear();
            let (atoms, release) = load().expect("it loaded before");
            *shard = Shard::open(SHARD, self.config, atoms, release, Box::new(store.clone()))
                .expect("the store of this shard");
            shard.trace_slices(true);
            resources(shard);
            // A host declares its releases to every life.
            if upgraded.get() {
                let _ = shard.declare(1, &[*self.module.hash()]);
            }
            first.set(shard.next_serials()[0]);
        };
        for (index, [kind, to]) in self.events.iter().enumerate() {
            if life == Life::Lives {
                match kind / 12 {
                    _ if index == self.events.len() / 2 => revive(&mut shard),
                    1 => revive(&mut shard),
                    2 => store.fail_after(u64::from(to % 16)),
                    _ => {}
                }
            }
            let from = if to & 0x80 == 0 { 1 } else { first.get() };
            let serial = from + u64::from(*to) % SERIALS;
            let came_to = match kind % 12 {
                0 if !entries.is_empty() => {
                    let entry = &entries[usize::from(*to) % entries.len()];
                    let arguments: Vec<Term> = (0..entry.arity)
                        .map(|n| {
                            if (to >> (n % 8)) & 1 == 0 {
                                Term::Integer(i64::from(n))
                            } else if n % 2 == 1 {
                                // One to send to over the channel.
                                Term::Pid(far(1 + u64::from(n) % SERIALS))
                            } else {
                                Term::Pid(pid(1 + u64::from(n) % SERIALS))
                            }
                        })
                        .collect();
                    // Bit 6 of `to` makes the actor durable (contract 06 §6.2).
                    let durable = (to >> 6) & 1 == 1;
                    // Bit 5 starts it with the resources of the shard
                    // granted, as its first argument (contract 09 §2.6).
                    let spawned = if (to >> 5) & 1 == 1 && entry.arity > 0 {
                        shard
                            .start(
                                module,
                                entry.name,
                                &arguments[1..],
                                Priority::Normal,
                                durable,
                                &GRANTED,
                            )
                            .map(|(pid, _)| pid)
                    } else {
                        shard.spawn_durable(
                            module,
                            entry.name,
                            &arguments,
                            Priority::Normal,
                            durable,
                        )
                    };
                    spawned.map_or(0, |pid| pid.serial.get())
                }
                1 => u64::from(shard.send(pid(serial), &message(*to)).is_ok()),
                // The release 1 is declared, and an actor asked to go
                // there: one that knows the message does (`REBIND`),
                // and any other has a message more.
                11 => {
                    if shard.declare(1, &[*self.module.hash()]).is_ok() {
                        upgraded.set(true);
                    }
                    let asked = Term::atom("upgrade")
                        .and_then(|upgrade| Term::tuple(vec![upgrade, Term::Integer(1)]));
                    match asked {
                        Some(message) if upgraded.get() => {
                            u64::from(shard.send(pid(serial), &message).is_ok())
                        }
                        _ => 2,
                    }
                }
                2 => u64::from(shard.kill(pid(serial))),
                3 => u64::from(shard.request_collection(pid(serial))),
                4 => u64::from(shard.register("name", pid(serial))),
                5 => {
                    let now = shard.now() + u64::from(*to);
                    shard.advance(now) as u64
                }
                6 => {
                    // A batch of the other shard: up to three records
                    // from a position the log gives, so that some are
                    // above the mark and some are not; one in eight
                    // with a body that is no record. The records are of
                    // every kind (contract 08 §3), about an actor of
                    // each shard and a reference that may be one.
                    let count = 1 + usize::from(to % 3);
                    let mut batch = channel::head(PEER, SHARD, count);
                    let document = encode_document(&message(*to), Context::Channel, usize::MAX)
                        .expect("a term of a channel");
                    for n in 0..count as u64 {
                        let position = (1 + u64::from(to >> 7), u64::from(to % 8) + n);
                        if to % 8 == 7 {
                            channel::push(&mut batch, position, &[0x0A]);
                        } else {
                            let from = 1 + u64::from(*to) % SERIALS;
                            // A reference two holders may share.
                            let reference = 1 + u64::from(to % 4) % (1 + n);
                            let reason = &document[..];
                            let to = serial;
                            let body = match (from + n) % 11 {
                                3 => Body::Signal { from, to, reason },
                                4 => Body::Exit { from, to, reason },
                                5 => Body::Down { reference, from, to, reason },
                                6 => Body::Link { from, to },
                                7 => Body::Unlink { from, to },
                                8 => Body::Unlinked { from, to },
                                9 => Body::Monitor { reference, from, to },
                                10 => Body::Demonitor { reference, from, to },
                                _ => Body::Message { to, document: reason },
                            };
                            channel::push(&mut batch, position, &body.encode());
                        }
                    }
                    u64::from(shard.deliver(&batch).is_ok())
                }
                7 => {
                    // What the shard has for the other, and an answer
                    // for a part of it.
                    assert_eq!(shard.channels().contains(&PEER), shard.batch(PEER).is_some());
                    match shard.batch(PEER) {
                        Some(batch) => {
                            let batch = channel::read(&batch).expect("a batch of this build");
                            assert_eq!((batch.from, batch.to), (SHARD, PEER));
                            let (mark, _) = batch.records[usize::from(*to) % batch.records.len()];
                            // The store may fail under the answer.
                            assert_ne!(shard.acked(PEER, mark), Err(AckError::BadInput));
                            batch.records.len() as u64
                        }
                        None => 0,
                    }
                }
                9 | 10 => {
                    // The host says that it makes one of its requests,
                    // and with 10 gives its result: one in four a
                    // failure, and one in eight a term that is none.
                    let reference = {
                        let asked = asked.borrow();
                        asked.get(usize::from(*to) % asked.len().max(1)).copied()
                    };
                    match reference {
                        Some(reference) => {
                            let begun = shard.begun(reference);
                            let once = shard.requests().any(|request| {
                                request.reference == reference && request.class == Class::Once
                            });
                            let waits = once && !made.borrow().contains(&reference);
                            if begun && waits {
                                marked.borrow_mut().push(reference);
                            }
                            if kind % 12 == 10 && !waits {
                                let atom = |name: &str| Term::atom(name).expect("an atom");
                                let pair = |tag: &str, value: Term| {
                                    Term::tuple(vec![atom(tag), value]).expect("a tuple")
                                };
                                let result = match to % 8 {
                                    7 => message(*to),
                                    0 | 1 => pair("error", atom("unavailable")),
                                    _ => pair("ok", message(*to)),
                                };
                                let given = shard.result(reference, &result);
                                if to % 8 != 7 {
                                    asked.borrow_mut().retain(|one| *one != reference);
                                }
                                2 + u64::from(begun) + 2 * u64::from(given == Ok(true))
                            } else {
                                u64::from(begun)
                            }
                        }
                        None => 0,
                    }
                }
                _ => {
                    for _ in 0..=to % 8 {
                        if slices >= SLICES {
                            break;
                        }
                        slices += 1;
                        let progress = shard.run();
                        note(&mut shard, &mut sequence);
                        // A run that leaves the shard settled has
                        // committed.
                        if shard.stopped().is_none() && shard.is_settled() {
                            asked.borrow_mut().append(&mut fresh.borrow_mut());
                            made.borrow_mut().append(&mut marked.borrow_mut());
                        }
                        if progress != Progress::More {
                            break;
                        }
                    }
                    0
                }
            };
            sequence.extend([0, came_to]);
            note(&mut shard, &mut sequence);
            // A shard whose store failed is dropped, and the next
            // activated (contract 06 §9.1).
            if shard.stopped().is_some() {
                revive(&mut shard);
            }
        }
        // To rest, or as far as the slices allowed go.
        while slices < SLICES {
            slices += 1;
            let progress = shard.run();
            note(&mut shard, &mut sequence);
            if progress == Progress::More {
                continue;
            }
            if shard.stopped().is_some() {
                revive(&mut shard);
                continue;
            }
            match shard.next_timer() {
                Some(time) => shard.advance(time),
                None => break,
            };
        }
        Some(sequence)
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&[slice, words, ceiling, limits, count], rest)) = data.split_first_chunk() else {
        return;
    };
    let Some((events, bytes)) = rest.split_at_checked(2 * usize::from(count)) else {
        return;
    };
    let Ok(module) = Module::decode(bytes, MODULE_LIMIT) else {
        return;
    };
    let small = |bit: u8| limits >> bit & 1 == 1;
    let world = World {
        module: &module,
        config: Config {
            actor_slice: u64::from(slice % 64) + 1,
            shard_slice: 2_000,
            max_actors: if small(0) { 4 } else { 32 },
            // 64 to 16,384 words.
            actor_words: 64 << (words % 9),
            // No less than a durable turn needs for its continuation.
            max_turn_reductions: 200 << (ceiling % 8),
            max_message_bytes: if small(1) { 32 } else { 1 << 16 },
            max_mailbox_messages: if small(2) { 2 } else { 1_000 },
            max_mailbox_bytes: if small(3) { 128 } else { 1 << 20 },
            max_turn_messages: if small(4) { 2 } else { 1_000 },
            max_turn_message_bytes: if small(5) { 64 } else { 1 << 20 },
            // A channel that takes two records of a turn, or many.
            max_outbox_messages: if small(5) { 2 } else { 1_000 },
            max_outbox_bytes: if small(3) { 96 } else { 1 << 20 },
            max_monitors: if small(6) { 1 } else { 1_000 },
            max_state_bytes: if small(7) { 96 } else { 1 << 20 },
            // No actor that waits is kept in memory, or all are.
            max_loaded: if small(1) { 0 } else { usize::MAX },
            passivate_after: if small(2) { 0 } else { u64::MAX },
            // So little that spawns and sends are refused, or no limit.
            shard_bytes: if small(4) { 4 << 10 } else { usize::MAX },
            // Not drawn: a trace changes nothing (contract 10 §5.3).
            max_trace_records: 1 << 12,
            level: 1,
            // An actor that may ask twice, and a shard five times.
            max_actor_requests: if small(6) { 2 } else { 16 },
            max_requests: if small(7) { 5 } else { 1_024 },
            max_request_bytes: if small(5) { 96 } else { 8 << 20 },
        },
        events: events.as_chunks().0,
    };
    let Some(first) = world.replay(Life::Stored) else {
        return;
    };
    // A store changes nothing that can be seen.
    let second = world.replay(Life::Bare).expect("it loaded before");
    assert!(first == second, "two replays of one log differ");
    // A shard that is built again from its store holds together.
    world.replay(Life::Lives).expect("it loaded before");
});

/// The resources of the shard, by the names the world of the simulation
/// and the suite ask for, and one name no shard declares.
const GRANTED: [&str; 7] = ["clock", "random", "log", "bucket", "base", "web", "absent"];

/// Gives the shard its resources and a host whose bytes follow from a
/// seed, as every activation does (contract 09 §2.6).
fn resources(shard: &mut Shard) {
    let list = [
        ("clock", Kind::Clock, 0, ""),
        ("random", Kind::Random, 0, ""),
        ("log", Kind::Log, 0, ""),
        ("bucket", Kind::R2, 3, ""),
        ("base", Kind::D1, 2, ""),
        ("web", Kind::Http, 3, "https://a.example/"),
    ]
    .iter()
    .map(|(name, kind, rights, scope)| Resource {
        rights: *rights,
        scope: scope.as_bytes().to_vec(),
        ..Resource::plain(name, *kind)
    })
    .collect();
    let (host, _) = Seeded::new(0);
    shard.resources(list, Box::new(host)).expect("resources");
}
