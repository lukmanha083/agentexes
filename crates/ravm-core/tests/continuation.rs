//! The continuation of a durable actor (contract 06 §4): what is written
//! at each of its commits, and what is built again from it.

mod common;

use common::vm::*;
use ravm_core::budget::{Budget, Step};
use ravm_core::interp::{Class, Persist, Place, Process, Restore, RestoreError, Restored};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_format::term::{Id, Term};

/// The program of these tests, and of the fuzz target
/// `continuation_restore`, whose seeds are continuations of its server.
const SOURCE: &str = include_str!("continuation.rasm");

fn shard_with(config: Config) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
    Shard::new(SHARD, config, atoms, release)
}

/// Runs shard slices until nothing is runnable.
fn settle(shard: &mut Shard) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..1_000_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        if progress == Progress::Idle {
            return records;
        }
    }
    panic!("still runnable");
}

/// Spawns k:`function` from an actor of the shard, durable or not, and
/// gives its Pid and what happened until nothing was runnable.
fn child(
    shard: &mut Shard,
    function: &str,
    arguments: Vec<Term>,
    durable: bool,
) -> (Id, Vec<Record>) {
    try_child(shard, function, arguments, durable).expect("a child")
}

/// As [`child`], where the shard may not let the spawner get so far.
fn try_child(
    shard: &mut Shard,
    function: &str,
    arguments: Vec<Term>,
    durable: bool,
) -> Option<(Id, Vec<Record>)> {
    let options = Term::map(vec![(
        atom("durable"),
        atom(if durable { "true" } else { "false" }),
    )])
    .expect("a map");
    let module = shard.atoms().lookup("k").expect("module atom");
    let boss = shard.atoms().lookup("boss").expect("function atom");
    let boss = shard
        .spawn(
            module,
            boss,
            &[atom(function), list(arguments), options],
            Priority::Normal,
        )
        .expect("spawns");
    let records = settle(shard);
    let pid = records.iter().find_map(|record| match record {
        Record::Spawned {
            pid,
            parent: Some(parent),
            durable: stored,
            ..
        } if *parent == boss => {
            assert_eq!(*stored, durable);
            Some(*pid)
        }
        _ => None,
    })?;
    Some((pid, records))
}

/// How `pid` ended, if it has: the reason of its `exit`, or the exit.
fn ended(shard: &Shard, records: &[Record], pid: Id) -> Option<Result<Term, Exit>> {
    records.iter().find_map(|record| match record {
        Record::Exited {
            pid: exited,
            exit,
            remains,
        } if *exited == pid => Some(match exit {
            Exit::Raised { class, reason } if *class == Class::Exit || *class == Class::Error => {
                Ok(remains
                    .arena()
                    .export(*reason, shard.atoms())
                    .expect("a term"))
            }
            other => Err(other.clone()),
        }),
        _ => None,
    })
}

fn messages() -> Vec<Term> {
    vec![
        int(1),
        tuple(vec![atom("a"), atom("b"), float(2.5)]),
        binary(b"some bytes that do not fit a word"),
        list((0..300).map(int).collect()),
        Term::map(vec![(int(1), atom("one")), (atom("k"), list(vec![]))]).expect("a map"),
        Term::Pid(Id::new(7, 9).expect("an id")),
        list(vec![]),
    ]
}

fn restore(shard: &Shard, bytes: &[u8], slice: u64) -> Result<Restored, RestoreError> {
    let mut restore = Restore::new(SHARD, Config::default().actor_words);
    for _ in 0..10_000_000 {
        let mut budget = Budget::new(slice);
        match restore.run(bytes, shard.release(), shard.atoms(), &mut budget)? {
            Step::Done(restored) => return Ok(restored),
            Step::Paused => {}
        }
    }
    panic!("the decoder does not end");
}

fn persist(shard: &Shard, process: &Process, turn: u64, slice: u64) -> Vec<u8> {
    let mut persist = Persist::new(turn, usize::MAX);
    for _ in 0..10_000_000 {
        let mut budget = Budget::new(slice);
        let step = persist
            .run(process, shard.release(), shard.atoms(), &mut budget)
            .expect("encodes");
        match step {
            Step::Done(bytes) => return bytes,
            Step::Paused => {}
        }
    }
    panic!("the encoder does not end");
}

/// The server's continuation at its first receive and after each of
/// `messages`, how it ended at `stop`, and its shard.
fn serve(config: Config, durable: bool) -> (Vec<Vec<u8>>, Result<Term, Exit>, Shard) {
    let mut shard = shard_with(config);
    let (server, _) = child(&mut shard, "server", vec![list(vec![])], durable);
    let mut states = Vec::new();
    let keep = |shard: &mut Shard, states: &mut Vec<Vec<u8>>| {
        if let Some(bytes) = shard.continuation(server) {
            states.push(bytes);
        }
    };
    keep(&mut shard, &mut states);
    for message in messages() {
        shard.send(server, &message).expect("sent");
        settle(&mut shard);
        keep(&mut shard, &mut states);
    }
    shard.send(server, &atom("stop")).expect("sent");
    let records = settle(&mut shard);
    let end = ended(&shard, &records, server).expect("the server ended");
    (states, end, shard)
}

#[test]
fn a_durable_actor_does_what_a_volatile_one_does() {
    let mut expected: Vec<Term> = messages();
    expected.reverse();
    let expected = Ok(tuple(vec![atom("stopped"), list(expected)]));
    let mut stored = None;
    for (actor_slice, shard_slice) in [(1, 1), (3, 50), (17, 1_000), (2_000, 150_000)] {
        let config = Config {
            actor_slice,
            shard_slice,
            ..Config::default()
        };
        let (none, volatile, _) = serve(config, false);
        assert!(none.is_empty());
        assert_eq!(volatile, expected, "{actor_slice}");
        let (states, durable, _) = serve(config, true);
        assert_eq!(durable, expected, "{actor_slice}");
        // One at its first receive and one after each message; the same bytes
        // wherever the turns were cut.
        assert_eq!(states.len(), messages().len() + 1);
        let stored = stored.get_or_insert_with(|| states.clone());
        assert_eq!(*stored, states, "{actor_slice}");
    }
}

#[test]
fn a_continuation_decodes_to_what_encodes_to_it() {
    let (states, _, shard) = serve(Config::default(), true);
    for (turn, bytes) in (1u64..).zip(&states) {
        for slice in [1, 7, u64::MAX] {
            let restored = restore(&shard, bytes, slice).expect("decodes");
            assert_eq!(restored.turn, turn);
            assert_eq!(restored.place, Place::Receive);
            // Two frames: the server's and the step's.
            assert_eq!(restored.process.depth(), 2);
            for again in [1, 5, u64::MAX] {
                assert_eq!(
                    &persist(&shard, &restored.process, turn, again),
                    bytes,
                    "turn {turn}"
                );
            }
        }
    }
}

#[test]
fn an_actor_in_front_of_receive_ref_is_stored_with_its_reference() {
    for durable in [false, true] {
        let mut shard = shard_with(Config::default());
        let extra = tuple(vec![atom("kept"), int(5)]);
        let (waiter, _) = child(
            &mut shard,
            "waiter",
            vec![extra.clone(), atom("infinity")],
            durable,
        );
        // A volatile actor's reference is the first the shard makes too.
        let mut reference = Id::new(SHARD, 1).expect("an id");
        if durable {
            let bytes = shard.continuation(waiter).expect("stored");
            let restored = restore(&shard, &bytes, 3).expect("decodes");
            let Place::ReceiveRef(waits_for) = restored.place else {
                panic!("{:?}", restored.place);
            };
            reference = waits_for;
            assert_eq!(persist(&shard, &restored.process, 1, 2), bytes);
        }
        // A message without the reference is left where it is.
        shard.send(waiter, &atom("other")).expect("sent");
        let records = settle(&mut shard);
        assert!(ended(&shard, &records, waiter).is_none());
        let answer = tuple(vec![atom("reply"), Term::Reference(reference), int(42)]);
        shard.send(waiter, &answer).expect("sent");
        let records = settle(&mut shard);
        assert_eq!(ended(&shard, &records, waiter), Some(Ok(answer)));
    }
}

#[test]
fn a_stored_actor_times_out_as_a_volatile_one() {
    for durable in [false, true] {
        let mut shard = shard_with(Config::default());
        let (waiter, _) = child(&mut shard, "waiter", vec![atom("x"), int(50)], durable);
        assert_eq!(shard.next_timer(), Some(50));
        shard.advance(50);
        let records = settle(&mut shard);
        let end = tuple(vec![atom("timeout"), atom("x")]);
        assert_eq!(ended(&shard, &records, waiter), Some(Ok(end)));
    }
}

#[test]
fn a_continuation_over_the_limit_ends_its_actor() {
    let config = Config {
        max_state_bytes: 200,
        ..Config::default()
    };
    // Volatile, the limit does not apply.
    let (_, end, _) = serve(config, false);
    assert!(end.is_ok());
    // Durable, the list of 300 integers does not fit.
    let mut shard = shard_with(config);
    let (server, _) = child(&mut shard, "server", vec![list(vec![])], true);
    shard.send(server, &int(1)).expect("sent");
    let records = settle(&mut shard);
    assert!(ended(&shard, &records, server).is_none());
    shard
        .send(server, &list((0..300).map(int).collect()))
        .expect("sent");
    let records = settle(&mut shard);
    assert_eq!(
        ended(&shard, &records, server),
        Some(Err(Exit::SystemLimit))
    );
    assert_eq!(shard.actors(), 0);
}

#[test]
fn a_durable_child_that_is_too_large_is_not_spawned() {
    let config = Config {
        max_state_bytes: 200,
        ..Config::default()
    };
    let mut shard = shard_with(config);
    let large = list((0..300).map(int).collect());
    let options = Term::map(vec![(atom("durable"), atom("true"))]).expect("a map");
    let module = shard.atoms().lookup("k").expect("module atom");
    let boss = shard.atoms().lookup("boss").expect("function atom");
    let boss = shard
        .spawn(
            module,
            boss,
            &[atom("server"), list(vec![large]), options],
            Priority::Normal,
        )
        .expect("spawns");
    let records = settle(&mut shard);
    assert_eq!(
        ended(&shard, &records, boss),
        Some(Ok(atom("system_limit")))
    );
    let spawned = records
        .iter()
        .filter(|record| matches!(record, Record::Spawned { .. }))
        .count();
    assert_eq!(spawned, 1);
}

#[test]
fn bytes_that_are_not_a_continuation_are_refused() {
    let (states, _, shard) = serve(Config::default(), true);
    // Whatever is accepted is what the encoder writes for it.
    let strict = |bytes: &[u8]| match restore(&shard, bytes, 64) {
        Ok(restored) => {
            let again = persist(&shard, &restored.process, restored.turn, u64::MAX);
            assert_eq!(again, bytes, "accepted, and encodes to something else");
            true
        }
        Err(_) => false,
    };
    for bytes in [&states[0], &states[2], &states[5]] {
        assert!(strict(bytes));
        // Cut anywhere, it is not whole; with a byte after it, neither.
        for length in 0..bytes.len() {
            assert!(!strict(&bytes[..length]), "cut at {length}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(
            restore(&shard, &longer, 64).err(),
            Some(RestoreError::Malformed)
        );
        // Every byte changed in several ways.
        for index in 0..bytes.len() {
            for change in [1u8, 0x80, 0xff] {
                let mut changed = bytes.clone();
                changed[index] ^= change;
                strict(&changed);
            }
        }
    }
    let bytes = &states[2];
    let with = |index: usize, byte: u8| {
        let mut changed = bytes.clone();
        changed[index] = byte;
        restore(&shard, &changed, 64).err()
    };
    // The layout's version and the terms' version.
    assert_eq!(with(0, 2), Some(RestoreError::BadVersion));
    assert_eq!(with(1, 2), Some(RestoreError::BadVersion));
    // turn 3, receive, one module: its hash begins at byte 5.
    assert_eq!(&bytes[2..5], &[3, 1, 1]);
    assert_eq!(with(5, bytes[5] ^ 1), Some(RestoreError::NoModule));
    // Two frames; the first is module 0, function 2 (`server`), at the
    // offset of its call.
    assert_eq!(&bytes[37..40], &[2, 0, 2]);
    assert_eq!(with(39, 9), Some(RestoreError::BadFrame));
    assert_eq!(with(40, 0), Some(RestoreError::BadFrame));
    assert_eq!(with(41, 1), Some(RestoreError::BadFrame));
    assert_eq!(with(38, 1), Some(RestoreError::Malformed));
    // A start is turn 0, and a receive is not.
    assert_eq!(with(2, 0), Some(RestoreError::Malformed));
    assert_eq!(with(3, 0), Some(RestoreError::Malformed));
}

/// The seeds of the fuzz target `continuation_restore`: a byte that
/// chooses how the work is cut, then a continuation of the server.
fn seeds() -> Vec<Vec<u8>> {
    let (states, _, _) = serve(Config::default(), true);
    states
        .into_iter()
        .map(|state| [&[3u8][..], &state].concat())
        .collect()
}

const SEEDS: [&[u8]; 8] = [
    include_bytes!("../../../fuzz/seeds/continuation_restore/0.seed"),
    include_bytes!("../../../fuzz/seeds/continuation_restore/1.seed"),
    include_bytes!("../../../fuzz/seeds/continuation_restore/2.seed"),
    include_bytes!("../../../fuzz/seeds/continuation_restore/3.seed"),
    include_bytes!("../../../fuzz/seeds/continuation_restore/4.seed"),
    include_bytes!("../../../fuzz/seeds/continuation_restore/5.seed"),
    include_bytes!("../../../fuzz/seeds/continuation_restore/6.seed"),
    include_bytes!("../../../fuzz/seeds/continuation_restore/7.seed"),
];

/// A change to the layout or to the program shows here: write the seeds
/// again with `cargo test -p ravm-core --test continuation -- --ignored`.
#[test]
fn the_fuzz_seeds_are_continuations_of_this_build() {
    let seeds = seeds();
    assert_eq!(seeds.len(), SEEDS.len());
    for (seed, stored) in seeds.iter().zip(SEEDS) {
        assert!(seed == stored, "the seeds are not current");
    }
}

#[test]
#[ignore = "writes the seeds of the fuzz target"]
fn write_the_fuzz_seeds() {
    let directory = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fuzz/seeds/continuation_restore"
    );
    std::fs::create_dir_all(directory).expect("a directory");
    for (index, seed) in seeds().iter().enumerate() {
        std::fs::write(format!("{directory}/{index}.seed"), seed).expect("written");
    }
}

/// What the turns of `pid` spent that these records show.
fn spent(records: &[Record], pid: Id) -> u64 {
    records
        .iter()
        .map(|record| match record {
            Record::Slice {
                pid: ran,
                reductions,
                beyond,
            } if *ran == pid => reductions + beyond,
            _ => 0,
        })
        .sum()
}

#[test]
fn a_durable_turn_that_spends_exactly_its_ceiling_commits() {
    // Large messages, so that the turn that takes one costs more than the
    // turns before it; of several shapes, so that the last term stored,
    // which is where the work ends, is a list, a tuple and a binary.
    let long: Vec<Term> = (0..400).map(int).collect();
    let large = [
        list(long.clone()),
        tuple(vec![atom("a"), list(long.clone())]),
        list(vec![list(long), binary(&[7; 900])]),
        binary(&[9; 4_000]),
    ];
    // In one slice, and cut into slices: what is left of the work when a
    // slice ends at the ceiling may cost nothing more.
    for (message, actor_slice) in large
        .iter()
        .flat_map(|message| [u64::MAX, 1, 2, 3, 7, 50].map(|slice| (message, slice)))
    {
        // What the turn costs, with nothing in its way.
        let turn = |ceiling: u64| {
            let mut shard = shard_with(Config {
                max_turn_reductions: ceiling,
                actor_slice,
                shard_slice: u64::MAX,
                ..Config::default()
            });
            let (server, _) = child(&mut shard, "holder", vec![list(vec![])], true);
            shard.trace_slices(true);
            shard.send(server, message).expect("sent");
            let records = settle(&mut shard);
            (spent(&records, server), ended(&shard, &records, server))
        };
        let (cost, end) = turn(Config::default().max_turn_reductions);
        assert_eq!(end, None);
        assert!(cost > 200, "{cost}");
        // With exactly that, it commits; with one less, it does not.
        let case = format!("{message:?} in slices of {actor_slice}");
        assert_eq!(turn(cost), (cost, None), "{case}");
        assert_eq!(turn(cost - 1).1, Some(Err(Exit::TurnLimit)), "{case}");
    }
}

#[test]
fn a_durable_turn_under_any_lower_ceiling_ends_there_and_as_turn_limit() {
    // States whose last pieces of work differ: a list, a map (whose last
    // key is held against the one before it, and then only put in), a
    // binary, and one that is over the limit of 500 bytes it is given.
    let long: Vec<Term> = (0..60).map(int).collect();
    let pairs = (0..40).map(|n| (int(n), binary(&[7; 20]))).collect();
    let map = Term::map(pairs).expect("a map");
    let states = [
        (list(long.clone()), None),
        (map.clone(), None),
        (tuple(vec![map, list(long.clone())]), None),
        (binary(&[9; 900]), None),
        // Found too large at its last term, when the others are paid for.
        (
            tuple(vec![list(long), binary(&[9; 900])]),
            Some(Exit::SystemLimit),
        ),
    ];
    for ((message, over), actor_slice) in states
        .iter()
        .flat_map(|state| [u64::MAX, 1, 3].map(|slice| (state, slice)))
    {
        let config = |ceiling: u64| Config {
            max_turn_reductions: ceiling,
            actor_slice,
            shard_slice: u64::MAX,
            max_state_bytes: if over.is_some() {
                500
            } else {
                Config::default().max_state_bytes
            },
            ..Config::default()
        };
        let turn = |ceiling: u64| {
            let mut shard = shard_with(config(ceiling));
            let (server, _) = child(&mut shard, "holder", vec![list(vec![])], true);
            shard.trace_slices(true);
            shard.send(server, message).expect("sent");
            let records = settle(&mut shard);
            (spent(&records, server), ended(&shard, &records, server))
        };
        let (cost, end) = turn(Config::default().max_turn_reductions);
        assert_eq!(end, over.clone().map(Err));
        // The slice in which the actor found its message is of the turn
        // and was not recorded. Where the turn commits, the slice in
        // which it looks for the next one was, in its place.
        let cost = cost + u64::from(over.is_some());
        assert_eq!(turn(cost).1, over.clone().map(Err));
        // From what the turns before it need: that of the spawner and
        // that of the actor up to its receive.
        let first = (1..cost)
            .find(|ceiling| {
                let mut shard = shard_with(config(*ceiling));
                try_child(&mut shard, "holder", vec![list(vec![])], true)
                    .is_some_and(|(server, records)| ended(&shard, &records, server).is_none())
            })
            .expect("turns that cost less");
        assert!(first < cost, "{first} {cost}");
        for ceiling in first..cost {
            let case = format!("{message:?}, slices of {actor_slice}, ceiling {ceiling}");
            let (spent, end) = turn(ceiling);
            // Whatever the turn would have come to, it did not in time.
            assert_eq!(end, Some(Err(Exit::TurnLimit)), "{case}");
            // It is stopped where it passes its ceiling: by no more than
            // its last piece of work, of which the dearest is the writing
            // of the continuation, 98 reductions at once (`calibration.md`
            // §11).
            assert!(
                (ceiling - 1..ceiling + 98).contains(&spent),
                "{spent}: {case}"
            );
        }
    }
}
