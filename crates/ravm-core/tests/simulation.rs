//! Deterministic simulation (specification §9.7, §15.2): event logs from
//! seeds, replayed, with faults. `tests/common/sim.rs` has the world, the
//! logs and the replay; `examples/simulate.rs` prints the digests that CI
//! compares between the native run and the Wasm run.

mod common;
#[path = "common/sim.rs"]
mod sim;

use proptest::collection::vec;
use proptest::prelude::*;
use ravm_core::interp::Class;
use ravm_core::shard::{Config, Exit, Progress, Record, Shard};
use ravm_core::store::Store;
use ravm_format::term::{Id, Term};

/// Seeds the tests replay. CI replays many more with the example.
const SEEDS: u64 = 60;

#[test]
fn the_same_log_gives_the_same_commit_sequence() {
    let mut ends = [0u64; 10];
    for seed in 0..SEEDS {
        let log = sim::generate(seed);
        // The replay checks the shard after every event and every slice.
        let first = sim::run(&log);
        let second = sim::replay(&log);
        assert!(
            first.sequence == second,
            "seed {seed} differs between two runs"
        );
        for (total, count) in ends.iter_mut().zip(first.ends) {
            *total += count;
        }
    }
    // The logs reach the ways an actor can end, so the faults are real.
    // `name_conflict` needs two turns that overlap in the right way and is
    // rare: `tests/names.rs` has it. A continuation over its limit needs a
    // durable actor that grows after it was spawned:
    // `tests/continuation.rs` has it.
    let reached = ends
        .iter()
        .enumerate()
        .all(|(kind, count)| kind == 7 || kind == 9 || *count > 0);
    assert!(reached, "{ends:?}");
}

#[test]
fn an_actor_of_the_world_that_calls_the_host_ends_with_the_time() {
    // Two logs of three have such actors behind their drawn events
    // (contract 09): one reads the clock, draws twice, writes a line,
    // and ends with the time, whatever it drew.
    let mut stamped = 0;
    for seed in 0..SEEDS {
        let log = sim::generate(seed);
        let asked = log
            .events
            .iter()
            .filter(|event| matches!(event, sim::Event::Spawn("stamp", _)))
            .count();
        assert_eq!(asked as u64, seed % 3, "seed {seed}");
        let run = sim::run(&log);
        let ended = run
            .exits
            .iter()
            .filter(|(_, reason)| {
                // The time of a shard that began at 0 and only went on.
                matches!(reason, Some(Term::Tuple(tuple))
                    if matches!(tuple.elements(), [tag, Term::Integer(time)]
                        if *tag == atom("stamped") && *time >= 0))
            })
            .count();
        // One that the shard had no room for was not started.
        assert!(ended <= asked, "seed {seed}");
        stamped += ended;
    }
    assert!(stamped > 40, "{stamped}");
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

/// A configuration in which a shard slice is one reduction.
fn step_by_step() -> Config {
    Config {
        actor_slice: 1,
        shard_slice: 1,
        ..Config::default()
    }
}

/// How an actor ended, as far as these tests tell ends apart.
#[derive(Debug, PartialEq)]
enum How {
    /// It raised `exit` with this reason.
    Exit(Term),
    /// An exit signal with this reason ended it.
    Signal(Term),
    TurnLimit,
    Other,
}

/// What is left when everything has come to rest: how each actor that
/// ended did so, how many are alive, and whether the name is given.
#[derive(Debug, PartialEq)]
struct Left {
    ends: Vec<(Id, How)>,
    spawned: usize,
    alive: usize,
    named: bool,
}

fn left(shard: &mut Shard, mut records: Vec<Record>) -> Left {
    let mut slices = 0;
    loop {
        let progress = shard.run();
        records.extend(shard.take_records());
        if progress == Progress::Idle {
            break;
        }
        slices += 1;
        assert!(slices < 1_000_000, "the shard does not come to rest");
    }
    shard.check().expect("consistent");
    let mut spawned = 0;
    let mut ends = Vec::new();
    for record in &records {
        match record {
            Record::Spawned { .. } => spawned += 1,
            Record::Exited { pid, exit, remains } => {
                let how = match exit {
                    Exit::Raised {
                        class: Class::Exit,
                        reason,
                    } => How::Exit(
                        remains
                            .arena()
                            .export(*reason, shard.atoms())
                            .expect("a term"),
                    ),
                    Exit::Signal(reason) => How::Signal(reason.term().expect("a term")),
                    Exit::TurnLimit => How::TurnLimit,
                    _ => How::Other,
                };
                ends.push((*pid, how));
            }
            _ => {}
        }
    }
    Left {
        ends,
        spawned,
        alive: shard.actors(),
        named: shard.whereis("busy").is_some(),
    }
}

/// The observer and the busy actor of a new shard. A third actor is
/// there for the busy one to name; it never ends.
fn busy(config: Config) -> (Shard, Id, Id) {
    let mut shard = sim::shard(config);
    let observer = sim::spawn(&mut shard, "first", &[]).expect("spawns");
    let third = sim::spawn(&mut shard, "sink", &[]).expect("spawns");
    let arguments = [Term::Pid(observer), Term::Pid(third)];
    let actor = sim::spawn(&mut shard, "busy", &arguments).expect("spawns");
    (shard, observer, actor)
}

/// What the observer was told when the busy actor ended with `reason`.
fn told(actor: Id, reason: &str) -> Term {
    Term::tuple(vec![atom("EXIT"), Term::Pid(actor), atom(reason)]).expect("a tuple")
}

#[test]
fn a_turn_that_is_killed_leaves_no_trace_wherever_it_is_killed() {
    // How long the second turn of the busy actor takes, undisturbed: it
    // has committed when the name is given.
    let (mut shard, ..) = busy(step_by_step());
    let mut slices = 0;
    while shard.whereis("busy").is_none() {
        assert_eq!(shard.run(), Progress::More);
        slices += 1;
    }
    assert!(slices > 200, "{slices}");
    let records = shard.take_records();
    let undisturbed = left(&mut shard, records);
    // It did what it did: its three children are there, and its message
    // was the first thing the observer got.
    assert_eq!((undisturbed.spawned, undisturbed.alive), (6, 4));
    assert!(undisturbed.named);
    assert_eq!(undisturbed.ends[0].1, How::Exit(atom("hello")));

    let mut in_first_turn = 0;
    let mut in_second_turn = 0;
    for kill_after in 0..slices {
        let (mut shard, observer, actor) = busy(step_by_step());
        for _ in 0..kill_after {
            shard.run();
        }
        let records = shard.take_records();
        assert!(shard.kill(actor));
        let left = left(&mut shard, records);
        // Only the three actors that were spawned from outside ever were,
        // and the third, which is alive, has no name.
        assert_eq!((left.spawned, left.named), (3, false), "{kill_after}");
        let killed = (actor, How::Signal(atom("killed")));
        if left.alive == 2 {
            // The link was not there yet: the observer knows nothing.
            assert_eq!(left.ends, [killed], "{kill_after}");
            assert_eq!(shard.mailbox(observer), Some(0));
            assert_eq!(in_second_turn, 0, "{kill_after}");
            in_first_turn += 1;
        } else {
            // The link of the first turn is there, and nothing of the
            // second: not its message, its signal, or its unlink.
            let observed = (observer, How::Exit(told(actor, "killed")));
            assert_eq!(left.ends, [killed, observed], "{kill_after}");
            assert_eq!(left.alive, 1);
            in_second_turn += 1;
        }
    }
    assert!(
        in_first_turn > 0 && in_second_turn > 150,
        "{in_second_turn}"
    );
}

#[test]
fn a_turn_that_is_aborted_leaves_no_trace_wherever_it_is_aborted() {
    let mut aborted = 0;
    let mut committed = 0;
    // The ceiling is for every actor: below this the observer does not
    // get through its own turns.
    for ceiling in 40..700 {
        let (mut shard, observer, actor) = busy(Config {
            max_turn_reductions: ceiling,
            ..Config::default()
        });
        let left = left(&mut shard, Vec::new());
        if left.spawned == 6 {
            // The ceiling was high enough for the second turn.
            assert_eq!((left.alive, left.named), (4, true), "{ceiling}");
            committed += 1;
            continue;
        }
        assert_eq!(committed, 0, "{ceiling}");
        assert_eq!((left.spawned, left.named), (3, false), "{ceiling}");
        let limit = (actor, How::TurnLimit);
        if left.alive == 2 {
            // The first turn did not commit.
            assert_eq!(left.ends, [limit], "{ceiling}");
            assert_eq!(shard.mailbox(observer), Some(0));
        } else {
            let observed = (observer, How::Exit(told(actor, "turn_limit")));
            assert_eq!(left.ends, [limit, observed], "{ceiling}");
            aborted += 1;
        }
    }
    assert!(aborted > 100 && committed > 0, "{aborted} {committed}");
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..common::config() })]

    /// A program whose result does not depend on the order in which its
    /// actors run gives that result however the slices are cut and
    /// wherever a collection is asked for.
    #[test]
    fn slices_and_collections_do_not_change_a_result(
        actor_slice in 1u64..300,
        shard_slice in 1u64..3_000,
        count in 1i64..30,
        collect in vec(any::<bool>(), 1..12),
    ) {
        let programs = [
            ("sum", Term::Integer((1..=count).map(|n| n * n).sum())),
            (
                "keeper",
                Term::tuple(vec![atom("restarts"), Term::Integer(count)]).expect("a tuple"),
            ),
            (
                "pingpong",
                Term::tuple(vec![atom("pong"), Term::Integer(0)]).expect("a tuple"),
            ),
        ];
        for (function, expected) in programs {
            let mut shard = sim::shard(Config { actor_slice, shard_slice, ..Config::default() });
            let root = sim::spawn(&mut shard, function, &[Term::Integer(count)]).expect("spawns");
            let mut records = Vec::new();
            let mut step = 0;
            loop {
                if collect[step % collect.len()] {
                    // Whoever is there: the root and what it spawned.
                    for serial in 1..=4 {
                        shard.request_collection(Id::new(sim::SHARD, serial).expect("a serial"));
                    }
                }
                step += 1;
                let progress = shard.run();
                records.extend(shard.take_records());
                prop_assert_eq!(shard.check(), Ok(()));
                if progress == Progress::Idle {
                    break;
                }
                prop_assert!(step < 1_000_000, "{} does not end", function);
            }
            let reason = records.iter().find_map(|record| match record {
                Record::Exited {
                    pid,
                    exit: Exit::Raised { class: Class::Exit, reason },
                    remains,
                } if *pid == root => remains.arena().export(*reason, shard.atoms()),
                _ => None,
            });
            prop_assert_eq!(reason, Some(expected), "{}", function);
        }
    }
}

#[test]
fn a_kill_from_outside_cannot_be_trapped_and_tells_killed() {
    let mut shard = sim::shard(Config::default());
    let trapping = sim::spawn(&mut shard, "first", &[]).expect("spawns");
    let linked = sim::spawn(&mut shard, "linker", &[Term::Pid(trapping)]).expect("spawns");
    let other = sim::spawn(&mut shard, "first", &[]).expect("spawns");
    assert_eq!(shard.run(), Progress::Idle);
    let records = shard.take_records();
    assert!(shard.kill(linked));
    // The first actor traps exits: the kill ends it all the same.
    assert!(shard.kill(other));
    let left = left(&mut shard, records);
    assert_eq!(
        left.ends,
        [
            (linked, How::Signal(atom("killed"))),
            (other, How::Signal(atom("killed"))),
            // Its partner is told `killed`, and not `kill`.
            (trapping, How::Exit(told(linked, "killed"))),
        ]
    );
    assert_eq!(left.alive, 0);
    // Nobody is there any more, and another shard's actors are not here.
    assert!(!shard.kill(other));
    assert!(!shard.kill(Id::new(sim::SHARD + 1, 1).expect("a serial")));
    assert!(!shard.request_collection(other));
}

/// Writes seeds for the `shard_run` fuzz target: `RAVM_WRITE_SEEDS=<directory>
/// cargo test -p ravm-core --test simulation -- --ignored`. A seed is four
/// bytes that choose the configuration, the number of events, the events
/// (two bytes each), and a module file: the world of the simulation, and
/// the actors of the semantic suite. Each is there a second time under a
/// log that loses shards and lets the store fail, and a third time under
/// one that asks its actors to go to another release.
#[test]
#[ignore = "writes files; run it to refresh the fuzz seeds"]
#[cfg(not(target_family = "wasm"))]
fn write_fuzz_seeds() {
    use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
    use ravm_format::rasm::assemble;

    let directory = std::env::var("RAVM_WRITE_SEEDS").expect("RAVM_WRITE_SEEDS names a directory");
    let sources = [
        ("world", sim::WORLD),
        ("actors", include_str!("suite/actors.rasm")),
    ];
    for (name, source) in sources {
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
        // Spawn a function, send its actor a message, give the shard a
        // batch of another shard, answer what it has for that one, run:
        // for the first functions of the module, with different
        // arguments.
        let whole = (0u8..20).flat_map(|n| [0, n, 1, n, 6, n, 7, n, 8, 7]);
        // The same, with a shard lost before every second run of slices,
        // and a store that fails some writes into the others: 12 and 24
        // more than the 8 of a run.
        let lost =
            (0u8..20).flat_map(|n| [0, n, 1, n, 6, n, 7, n, if n % 2 == 0 { 20 } else { 32 }, n]);
        // And functions started with the resources of the shard granted
        // (bit 5), volatile and durable (bit 6), whose requests the host
        // says it makes (9) and answers (10).
        let asking = || (0u8..24).flat_map(|n| [0, 32 | n, 0, 96 | n, 8, 7, 9, n, 10, n, 8, 7]);
        let whole: Vec<u8> = whole.chain(asking()).collect();
        let lost: Vec<u8> = lost.chain(asking()).collect();
        // And durable actors that are asked to go to a second release
        // (11), with messages before and after, and a shard lost after
        // every second of them.
        let upgrading: Vec<u8> = (0u8..24)
            .flat_map(|n| {
                let run = if n % 2 == 0 { 20 } else { 8 };
                [0, 64 | n, 1, n, 11, n, 1, n, run, 7]
            })
            .collect();
        for (name, events) in [
            (name.to_string(), whole),
            (format!("{name}-lives"), lost),
            (format!("{name}-upgrades"), upgrading),
        ] {
            let mut seed = vec![
                31,
                6,
                5,
                0,
                u8::try_from(events.len() / 2).expect("few events"),
            ];
            seed.extend_from_slice(&events);
            seed.extend_from_slice(module.as_bytes());
            std::fs::write(format!("{directory}/{name}.seed"), seed).expect("writes");
        }
    }
}

#[test]
fn a_store_changes_nothing_and_holds_every_durable_actor() {
    let mut tables = std::collections::BTreeSet::new();
    let (mut compared, mut commits) = (0, 0);
    // How often an actor was dropped from memory, and how often one was
    // loaded because it was needed (contract 06 §8).
    let (mut dropped, mut loaded) = (0, 0);
    for seed in 0..SEEDS {
        let log = sim::generate_durable(seed);
        // Over a store, which the replay compares with the shard after
        // every event and every slice (`Shard::check_stored`).
        let mut stored = sim::Replay::new(log.config);
        let store = stored.store.clone().expect("a store");
        for event in &log.events {
            stored.apply(event);
            tables.extend(store.tables());
        }
        let rested = stored.settle();
        // Without one: the same commit sequence, and the same
        // continuation of every durable actor that is left.
        let mut bare = sim::Replay::bare(sim::shard(log.config));
        for event in &log.events {
            bare.apply(event);
        }
        assert_eq!(bare.settle(), rested, "seed {seed}");
        assert!(stored.sequence == bare.sequence, "seed {seed} differs");
        for pid in stored.alive().collect::<Vec<_>>() {
            let state = stored.shard.continuation(pid);
            assert_eq!(state, bare.shard.continuation(pid), "seed {seed}, {pid:?}");
            compared += usize::from(state.is_some());
        }
        // A run that came to rest left no transaction open.
        assert!(!rested || !store.is_open(), "seed {seed}");
        commits += store.commits();
        let moved = stored.shard.moved();
        dropped += moved.0;
        loaded += moved.1;
    }
    assert!(compared > 0 && commits > 0, "{compared} {commits}");
    assert!(dropped > 200 && loaded > 200, "{dropped} {loaded}");
    // The logs reach every table a shard writes.
    assert!(
        tables.iter().map(String::as_str).eq([
            "actor",
            "atom",
            "capability",
            "due",
            "host_call",
            "mailbox",
            "meta",
            "name",
            "relation",
            "state",
            "volatile"
        ]),
        "{tables:?}"
    );
}

#[test]
fn a_failed_write_leaves_the_store_as_its_last_transaction() {
    let mut stopped = 0;
    for seed in 0..12 {
        let log = sim::generate_durable(seed);
        // How many writes the replay makes, after those of the activation.
        let activation = sim::Replay::new(log.config)
            .store
            .expect("a store")
            .writes();
        let writes = sim::run(&log).store.expect("a store").writes() - activation;
        // The write that fails: some of all there are, the first and the
        // last among them.
        let step = usize::try_from((writes / 16).max(1)).expect("small");
        for fails in (0..writes).step_by(step).chain(writes.checked_sub(1)) {
            let mut replay = sim::Replay::new(log.config);
            let store = replay.store.clone().expect("a store");
            store.fail_after(fails);
            // A copy at every commit, also one in the middle of a slice.
            store.keep_committed();
            // One slice at a time, so that every transaction is seen.
            let slices: Vec<sim::Event> = log
                .events
                .iter()
                .flat_map(|event| match event {
                    sim::Event::Run(slices) => vec![sim::Event::Run(1); *slices as usize],
                    other => vec![other.clone()],
                })
                .collect();
            let inputs = slices.len();
            // And then to rest, as a replay goes: a slice, or the time of
            // the next timeout when nothing is runnable.
            let rest = std::iter::repeat_n(sim::Event::Run(1), 20_000);
            for (step, event) in slices.into_iter().chain(rest).enumerate() {
                replay.apply(&event);
                if replay.shard.stopped().is_some() {
                    break;
                }
                // Past the log, time goes on to the next timeout, until
                // there is none.
                if step >= inputs && !replay.shard.is_runnable() {
                    let Some(time) = replay.shard.next_timer() else {
                        break;
                    };
                    replay.shard.advance(time);
                }
            }
            if replay.shard.stopped().is_none() {
                // What was left of the log did not write that much.
                continue;
            }
            stopped += 1;
            assert_eq!(replay.shard.run(), Progress::Stopped);
            drop(replay);
            let committed = store.committed().expect("kept");
            store.lose();
            assert!(
                store.rows() == committed,
                "seed {seed}, write {fails}: the store is not as it was"
            );
        }
    }
    assert!(stopped > 50, "{stopped}");
}

#[test]
fn a_shard_activated_again_at_any_point_repeats_no_serial() {
    for seed in 0..2 {
        // The logs without durable actors: the actors of a life are not
        // built again yet, and a store that holds any is refused.
        let log = sim::generate(seed);
        let events: Vec<sim::Event> = log
            .events
            .iter()
            .flat_map(|event| match event {
                sim::Event::Run(slices) => vec![sim::Event::Run(1); *slices as usize],
                other => vec![other.clone()],
            })
            .collect();
        for cut in 0..=events.len() {
            // One life up to the cut, also in the middle of a commit.
            let mut first = sim::Replay::new(log.config);
            let store = first.store.clone().expect("a store");
            for event in &events[..cut] {
                first.apply(event);
            }
            let issued = first.shard.next_serials();
            let before = first.spawned.clone();
            assert_eq!(first.shard.incarnation(), 1);
            drop(first);
            store.lose();
            let clock = store
                .get("meta", b"clock")
                .expect("reads")
                .and_then(|row| ravm_core::store::rows::numbers::<3>(&row))
                .expect("a clock");
            // And the next, which does the rest of the log.
            let shard = sim::shard_over(log.config, &store);
            assert_eq!(shard.incarnation(), 2, "seed {seed}, cut {cut}");
            let next = shard.next_serials();
            assert!(
                next.iter()
                    .zip(issued)
                    .all(|(next, issued)| *next >= issued),
                "seed {seed}, cut {cut}: {issued:?} were issued and {next:?} come next"
            );
            // The time is that of the last transaction.
            assert_eq!(shard.now(), clock[0], "seed {seed}, cut {cut}");
            let mut second = sim::Replay::over(shard, store);
            for event in &events[cut..] {
                second.apply(event);
            }
            second.settle();
            assert!(
                second.spawned.is_disjoint(&before),
                "seed {seed}, cut {cut}: a Pid of the first life was given again"
            );
        }
    }
}

/// The rows of actors: all but the shard's own.
fn actor_rows(store: &ravm_core::store::MemoryStore) -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let mut rows = store.rows();
    rows.retain(|(table, _, _)| table != "meta" && table != "atom");
    rows
}

#[test]
fn a_shard_built_again_at_any_point_is_what_its_store_holds() {
    let (mut lost, mut ended, mut mailed) = (0, 0, 0);
    for seed in 0..16 {
        let log = sim::generate_durable(seed);
        let events: Vec<sim::Event> = log
            .events
            .iter()
            .flat_map(|event| match event {
                sim::Event::Run(slices) => vec![sim::Event::Run(1); *slices as usize],
                other => vec![other.clone()],
            })
            .collect();
        // Some of the points of the run, the first and the last among
        // them.
        let step = (events.len() / 24).max(1);
        for cut in (0..events.len()).step_by(step).chain([events.len()]) {
            let mut first = sim::Replay::new(log.config);
            let store = first.store.clone().expect("a store");
            for event in &events[..cut] {
                first.apply(event);
            }
            drop(first);
            // The memory is lost, and with it the open transaction.
            store.lose();
            let committed = actor_rows(&store);
            let volatile = committed
                .iter()
                .filter(|(table, _, _)| table == "volatile")
                .count();
            mailed += committed
                .iter()
                .filter(|(table, _, _)| table == "mailbox")
                .count();
            // Two lives from the same rows.
            let twin = store.copy();
            let mut lives = [store, twin].map(|store| {
                let shard = sim::shard_over(log.config, &store);
                assert_eq!(shard.incarnation(), 2);
                sim::Replay::recovering(shard, store)
            });
            for life in &mut lives {
                // The recovery, piece by piece: after each the store is
                // compared with the shard, row for row.
                let mut slices = 0;
                while life.shard.is_recovering() {
                    life.apply(&sim::Event::Run(1));
                    slices += 1;
                    assert!(slices < 100_000, "seed {seed}, cut {cut}: no end");
                }
                assert!(life.shard.persist());
                // No actor has run. Without lost actors nothing was
                // written: every actor is as its last commit left it.
                let store = life.store.clone().expect("a store");
                if volatile == 0 {
                    assert!(
                        actor_rows(&store) == committed,
                        "seed {seed}, cut {cut}: the rows are not as they were"
                    );
                }
                assert!(
                    !actor_rows(&store)
                        .iter()
                        .any(|(table, _, _)| table == "volatile"),
                    "seed {seed}, cut {cut}: a lost actor has rows"
                );
                lost += life.exits.len();
                // And the rest of the log.
                for event in &events[cut..] {
                    life.apply(event);
                }
                life.settle();
                ended += life.exits.len();
            }
            let [one, other] = &lives;
            assert!(
                one.sequence == other.sequence,
                "seed {seed}, cut {cut}: two recoveries differ"
            );
            assert!(
                one.store.as_ref().map(actor_rows) == other.store.as_ref().map(actor_rows),
                "seed {seed}, cut {cut}: two recoveries leave other rows"
            );
        }
    }
    // The runs had what a recovery is about.
    assert!(
        lost >= 10 && ended > lost && mailed > 20,
        "{lost} {ended} {mailed}"
    );
}
