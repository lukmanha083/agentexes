//! The trace of a shard (contract 10 §5): the records, in the order
//! they are made, for the actors that are traced, and no more of them
//! than the shard holds.
//!
//! That a shard with a trace on does what it does with it off is held
//! by the simulation (`tests/crash.rs`).

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Priority, Progress, Shard};
use ravm_core::trace::{self, Traced};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

const PROGRAMS: &str = "module t abi 1

; Takes a message and ends with it.
func waits/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Sends 7 to the actor it is given, and returns.
func tells/1 export locals 0 stack 2
    LOAD_LOCAL 0
    INT 7
    SEND
    ATOM ok
    RETURN
end

; Sends 7 to the actor it is given, and fails.
func fails/1 export locals 0 stack 2
    LOAD_LOCAL 0
    INT 7
    SEND
    ATOM oops
    RAISE error
end

; Sends 7 to the first actor it is given, links with the second, and
; waits for a message.
func joins/2 export locals 0 stack 2
    LOAD_LOCAL 0
    INT 7
    SEND
    LOAD_LOCAL 1
    LINK
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end
";

fn shard(config: Config) -> Shard {
    let mut atoms = AtomTable::default();
    let module = assemble(PROGRAMS, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    let mut release = Release::new();
    release
        .add(LoadedModule::load(&module, SHARD, &mut atoms).expect("loads"))
        .expect("added");
    Shard::new(SHARD, config, atoms, release)
}

fn spawn(shard: &mut Shard, function: &str, arguments: &[Term]) -> Id {
    let module = shard.atoms().lookup("t").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard
        .spawn(module, function, arguments, Priority::Normal)
        .expect("spawns")
}

fn settle(shard: &mut Shard) {
    for _ in 0..1_000 {
        if shard.run() == Progress::Idle {
            shard.check().expect("agrees with itself");
            return;
        }
    }
    panic!("still runnable");
}

/// The records without their slices and times.
fn events(records: &[Traced]) -> Vec<Traced> {
    records
        .iter()
        .filter(|record| !matches!(record, Traced::Slice { .. } | Traced::Time(_)))
        .copied()
        .collect()
}

#[test]
fn a_trace_says_what_happened_in_the_order_it_happened() {
    let mut shard = shard(Config::default());
    assert!(shard.tracing(trace::ALL, &[]));
    shard.advance(5);
    let waiter = spawn(&mut shard, "waits", &[]);
    let teller = spawn(&mut shard, "tells", &[Term::Pid(waiter)]);
    settle(&mut shard);
    let (lost, records) = shard.traced();
    assert_eq!(lost, 0);
    // The time stands before the first record, once.
    assert_eq!(records.first(), Some(&Traced::Time(5)));
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(record, Traced::Time(_)))
            .count(),
        1
    );
    let (waiter, teller) = (waiter.serial, teller.serial);
    let sent = Traced::Sent {
        from: teller,
        shard: SHARD,
        to: waiter,
        bytes: 3,
    };
    let events = events(&records);
    let place = |record: &Traced| {
        events
            .iter()
            .position(|other| other == record)
            .unwrap_or_else(|| panic!("no {record:?} in {events:?}"))
    };
    // The waiter commits its first turn at its receive; the teller's
    // turn is its last, and its message is sent at that commit; the
    // waiter takes it and ends with it.
    let first = place(&Traced::Turn {
        serial: waiter,
        turn: 0,
        outcome: 0,
        reductions: 2,
    });
    let told = events
        .iter()
        .position(|record| {
            matches!(record, Traced::Turn { serial, turn: 0, outcome: 2, .. } if *serial == teller)
        })
        .expect("the turn of the teller");
    let taken = place(&Traced::Taken {
        serial: waiter,
        bytes: 3,
    });
    let gone = place(&Traced::Exit {
        serial: teller,
        how: 0,
    });
    let ended = place(&Traced::Exit {
        serial: waiter,
        how: 2,
    });
    assert!(
        first < taken && told < place(&sent) && place(&sent) < taken,
        "{events:?}"
    );
    assert!(place(&sent) < gone && taken < ended, "{events:?}");
    // Every slice is of one of the two, and spent something.
    assert!(records.iter().all(|record| match record {
        Traced::Slice {
            serial, reductions, ..
        } => (*serial == waiter || *serial == teller) && *reductions > 0,
        _ => true,
    }));
    // The records were taken: none is given twice.
    assert_eq!(shard.traced(), (0, Vec::new()));
}

#[test]
fn a_turn_that_aborts_is_in_the_trace_and_its_message_is_not() {
    let mut shard = shard(Config::default());
    assert!(shard.tracing(trace::ALL, &[]));
    let waiter = spawn(&mut shard, "waits", &[]);
    let failing = spawn(&mut shard, "fails", &[Term::Pid(waiter)]);
    settle(&mut shard);
    let events = events(&shard.traced().1);
    assert!(
        events.iter().any(|record| matches!(record,
            Traced::Turn { serial, outcome: 1, .. } if *serial == failing.serial)),
        "{events:?}"
    );
    assert!(events.contains(&Traced::Exit {
        serial: failing.serial,
        how: 1,
    }));
    // What the turn would have sent was never sent.
    assert!(
        !events
            .iter()
            .any(|record| matches!(record, Traced::Sent { .. } | Traced::Taken { .. })),
        "{events:?}"
    );
}

#[test]
fn a_turn_whose_actor_a_signal_ends_at_its_commit_has_committed() {
    let mut shard = shard(Config::default());
    // An actor that is gone: a link with it is answered by a signal,
    // which is held until the turn that linked has committed.
    let waiter = spawn(&mut shard, "waits", &[]);
    let gone = spawn(&mut shard, "tells", &[Term::Pid(waiter)]);
    settle(&mut shard);
    let waiter = spawn(&mut shard, "waits", &[]);
    assert!(shard.tracing(trace::TURNS | trace::MESSAGES | trace::EXITS, &[]));
    let joiner = spawn(&mut shard, "joins", &[Term::Pid(waiter), Term::Pid(gone)]);
    settle(&mut shard);
    let events = events(&shard.traced().1);
    let of_joiner: Vec<Traced> = events
        .iter()
        .filter(|record| match record {
            Traced::Turn { serial, .. } | Traced::Exit { serial, .. } => *serial == joiner.serial,
            Traced::Sent { from, .. } => *from == joiner.serial,
            _ => false,
        })
        .copied()
        .collect();
    // What it sent was sent, so its turn is none that aborted; and it
    // is told once.
    assert!(
        matches!(
            of_joiner[..],
            [
                Traced::Sent { .. },
                Traced::Turn {
                    turn: 0,
                    outcome: 0,
                    ..
                },
                Traced::Exit { how: 8, .. },
            ]
        ),
        "{of_joiner:?}"
    );
}

#[test]
fn a_trace_is_of_the_kinds_and_the_actors_it_was_asked_for() {
    let mut shard = shard(Config::default());
    let waiter = spawn(&mut shard, "waits", &[]);
    // Of the waiter alone, its messages and exits.
    assert!(shard.tracing(trace::MESSAGES | trace::EXITS, &[waiter.serial]));
    spawn(&mut shard, "tells", &[Term::Pid(waiter)]);
    settle(&mut shard);
    let (_, records) = shard.traced();
    assert_eq!(
        events(&records),
        [
            Traced::Taken {
                serial: waiter.serial,
                bytes: 3,
            },
            Traced::Exit {
                serial: waiter.serial,
                how: 2,
            },
        ]
    );
    assert!(
        !records
            .iter()
            .any(|record| matches!(record, Traced::Slice { .. }))
    );
    // Off, nothing is made; and a trace is of 64 actors at most.
    assert!(shard.tracing(0, &[]));
    let other = spawn(&mut shard, "waits", &[]);
    spawn(&mut shard, "tells", &[Term::Pid(other)]);
    settle(&mut shard);
    assert_eq!(shard.traced(), (0, Vec::new()));
    let many = vec![waiter.serial; trace::MAX_TRACED + 1];
    assert!(!shard.tracing(trace::ALL, &many));
    assert!(shard.tracing(trace::ALL, &many[1..]));
}

#[test]
fn a_shard_holds_no_more_of_a_trace_than_it_may_and_counts_what_it_dropped() {
    let mut shard = shard(Config {
        max_trace_records: 4,
        ..Config::default()
    });
    assert!(shard.tracing(trace::ALL, &[]));
    let waiter = spawn(&mut shard, "waits", &[]);
    spawn(&mut shard, "tells", &[Term::Pid(waiter)]);
    settle(&mut shard);
    let (lost, records) = shard.traced();
    assert_eq!(records.len(), 4);
    assert!(lost > 0);
    // The newest are kept: the last is the exit of the waiter.
    assert_eq!(
        records.last(),
        Some(&Traced::Exit {
            serial: waiter.serial,
            how: 2,
        })
    );
    // What was dropped is counted once.
    assert_eq!(shard.traced(), (0, Vec::new()));
    // With room for none, every record is counted.
    let mut none = self::shard(Config {
        max_trace_records: 0,
        ..Config::default()
    });
    assert!(none.tracing(trace::ALL, &[]));
    spawn(&mut none, "waits", &[]);
    settle(&mut none);
    let (lost, records) = none.traced();
    assert!(lost > 0 && records.is_empty());
}

#[test]
fn a_record_is_forty_bytes_at_most() {
    // What `max_trace_records` bounds in bytes (contract 10 §5.3).
    assert!(core::mem::size_of::<Traced>() <= 40);
}
