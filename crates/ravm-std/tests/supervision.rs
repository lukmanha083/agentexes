//! The fault-injection suite over supervision trees: the exit criterion
//! of M4 (specification §15). What is injected and what must hold after
//! it is at the head of `common/tree.rs`. Here are the runs of the seeds,
//! one fault at a time with whom it must start again, and an actor killed
//! at every point of a tree's start, restart and shutdown.

#[path = "common/tree.rs"]
mod tree;

use std::collections::{BTreeMap, BTreeSet};

use ravm_core::shard::Config;
use ravm_format::term::{Id, Term};
use tree::sim::digest;
use tree::{Child, Kind, RESTARTS, Run, STRATEGIES, Spec};

/// Seeds a test run tries. CI tries more, natively and in Wasm
/// (`examples/supervise.rs`).
const SEEDS: u64 = 400;

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

/// Every strategy and restart type in `spec` and below, as pairs.
fn kinds(spec: &Spec, seen: &mut BTreeSet<(&'static str, &'static str)>) {
    for child in &spec.children {
        seen.insert((spec.strategy, child.restart));
        if let Kind::Supervisor(inner) = &child.kind {
            kinds(inner, seen);
        }
    }
}

#[test]
fn a_tree_is_as_it_was_specified_after_every_fault() {
    let mut seen = BTreeSet::new();
    let (mut lived, mut gave_up, mut shut_down, mut checked) = (0, 0, 0, 0);
    for seed in 0..SEEDS {
        // A broken rule panics in here, and the seed is in the message.
        let outcome = std::panic::catch_unwind(|| tree::run(seed))
            .unwrap_or_else(|_| panic!("seed {seed} breaks a rule"));
        checked += outcome.checked;
        if outcome.checked > 0 {
            kinds(&outcome.spec, &mut seen);
        }
        let reason = outcome.over.as_ref().and_then(|how| match how {
            Term::Tuple(pair) => pair.elements().get(1).cloned(),
            _ => None,
        });
        match reason {
            None if outcome.over.is_none() => lived += 1,
            // With an intensity of 0 a supervisor gives up at the first
            // restart, also one that does not count them.
            Some(reason) if reason == atom("too_many_restarts") => {
                gave_up += u64::from(outcome.spec.intensity > 0);
            }
            Some(reason) if reason == atom("shutdown") => shut_down += 1,
            _ => {}
        }
    }
    // The seeds reach what the suite is for.
    for strategy in STRATEGIES {
        for restart in RESTARTS {
            assert!(
                seen.contains(&(strategy, restart)),
                "no tree with a {restart} child under {strategy} was checked"
            );
        }
    }
    assert!(lived > SEEDS / 10, "only {lived} trees lived to the end");
    assert!(gave_up > 0, "no supervisor that allows a restart gave up");
    assert!(shut_down > 0, "no tree was shut down");
    assert!(checked > SEEDS, "only {checked} trees were found whole");
}

#[test]
fn a_tree_with_durable_children_that_is_lost_leaves_nothing() {
    let (mut gone, mut durable, mut stored, mut checked, mut lived) = (0, 0, 0, 0, 0);
    for seed in 0..SEEDS {
        let outcome = std::panic::catch_unwind(|| tree::run_lives(seed))
            .unwrap_or_else(|_| panic!("seed {seed} breaks a rule"));
        gone += outcome.gone;
        durable += outcome.durable;
        stored += outcome.stored;
        checked += outcome.checked;
        lived += u64::from(outcome.over.is_none());
        if seed < 20 {
            let again = tree::run_lives(seed);
            assert!(outcome.sequence == again.sequence, "seed {seed} differs");
        }
    }
    // The seeds reach what this is for: trees with durable children,
    // lost with their shard, started again and found whole.
    assert!(gone > SEEDS / 2, "only {gone} trees were lost");
    assert!(durable > SEEDS, "only {durable} durable children");
    assert!(
        stored > SEEDS,
        "only {stored} durable actors in the stores of the lost shards"
    );
    assert!(checked > SEEDS, "only {checked} trees were found whole");
    assert!(lived > SEEDS / 10, "only {lived} trees lived to the end");
}

#[test]
fn a_seed_gives_the_same_commit_sequence_each_time() {
    for seed in 0..20 {
        let (first, second) = (tree::run(seed), tree::run(seed));
        assert_eq!(
            digest(&first.sequence),
            digest(&second.sequence),
            "seed {seed}"
        );
        assert_eq!(first.sequence, second.sequence, "seed {seed}");
    }
}

/// A tree with every restart type and a supervisor under the supervisor.
fn every_kind(strategy: &'static str) -> Spec {
    let child = |id: &str, restart, kind| Child {
        id: id.into(),
        restart,
        kind,
    };
    let inner = Spec {
        strategy,
        intensity: 3,
        period: 1_000,
        children: vec![
            child("x", "permanent", Kind::Plain),
            child("y", "transient", Kind::Trap),
        ],
    };
    Spec {
        strategy,
        intensity: 3,
        period: 1_000,
        children: vec![
            child("a", "permanent", Kind::Trap),
            child("b", "transient", Kind::Plain),
            child("t", "temporary", Kind::Trap),
            child("inner", "permanent", Kind::Supervisor(inner)),
            child("c", "permanent", Kind::Plain),
        ],
    }
}

/// What the tree is doing when an actor is killed.
#[derive(Clone, Copy, Debug)]
enum Life {
    Starting,
    Restarting,
    Stopping,
}

/// A tree of every kind that has run `point` shard slices of a part of
/// its life.
fn at_point(strategy: &'static str, life: Life, point: u32) -> Run {
    let config = Config {
        actor_slice: 150,
        shard_slice: 150,
        ..Config::default()
    };
    let mut run = Run::start(every_kind(strategy), config);
    match life {
        Life::Starting => {}
        Life::Restarting => {
            run.check();
            // The first child: the strategy takes the most with it.
            let first = run.pids["a"];
            run.send(first, atom("crash"));
        }
        Life::Stopping => {
            run.check();
            run.stop();
        }
    }
    run.step(point);
    run
}

/// Kills each actor there is after every number of shard slices of a
/// part of the tree's life, in a run of its own each, and checks the
/// tree: so every actor is killed at every point of it. Returns how many
/// points there were.
fn killed_at_every_point(strategy: &'static str, life: Life) -> u32 {
    for point in 0.. {
        let run = at_point(strategy, life, point);
        // Past the end of what the tree was doing: every point is done.
        let past = !run.replay.shard.is_runnable();
        for victim in run.alive() {
            let mut run = at_point(strategy, life, point);
            run.kill(victim);
            run.check();
        }
        if past {
            return point;
        }
    }
    unreachable!("a tree comes to rest")
}

/// What is done to one child.
#[derive(Clone, Copy, Debug)]
enum Fault {
    /// Killed from outside.
    Kill,
    /// Told to raise an error.
    Crash,
    /// Told to stop with `normal`.
    Normal,
    /// Told to stop with `shutdown`.
    Shutdown,
}

/// What becomes of a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// It has the actor it had.
    Same,
    /// It has another actor.
    New,
    /// It has none: it rests, or has left the list.
    Away,
}

/// Gives every child of `spec` and below the fate `fate`.
fn all(spec: &Spec, fate: Fate, fates: &mut BTreeMap<String, Fate>) {
    for child in &spec.children {
        fates.insert(child.id.clone(), fate);
        if let Kind::Supervisor(inner) = &child.kind {
            all(inner, fate, fates);
        }
    }
}

/// What `library-conventions.md` §5.3 says becomes of the children of a
/// whole tree when `fault` is done to the child `target`: those it does
/// not name keep their actors. Returns whether `target` is in the tree.
fn foretell(spec: &Spec, target: &str, fault: Fault, fates: &mut BTreeMap<String, Fate>) -> bool {
    let Some(at) = spec.children.iter().position(|child| child.id == target) else {
        return spec.children.iter().any(|child| match &child.kind {
            Kind::Supervisor(inner) => foretell(inner, target, fault, fates),
            _ => false,
        });
    };
    let child = &spec.children[at];
    // A supervisor drops the messages of these servers.
    if matches!(child.kind, Kind::Supervisor(_)) && !matches!(fault, Fault::Kill) {
        return true;
    }
    let failed = matches!(fault, Fault::Kill | Fault::Crash);
    let again = child.restart == "permanent" || (child.restart == "transient" && failed);
    let group = match spec.strategy {
        _ if !again => at..at + 1,
        "one_for_one" => at..at + 1,
        "one_for_all" => 0..spec.children.len(),
        _ => at..spec.children.len(),
    };
    for member in &spec.children[group] {
        // Of those taken along, a temporary child leaves.
        let fate = if again && (member.id == target || member.restart != "temporary") {
            Fate::New
        } else {
            Fate::Away
        };
        fates.insert(member.id.clone(), fate);
        // A supervisor that is started starts all its children.
        if let Kind::Supervisor(inner) = &member.kind {
            all(inner, fate, fates);
        }
    }
    true
}

#[test]
fn one_fault_starts_again_whom_the_strategy_and_the_restart_type_say() {
    for strategy in STRATEGIES {
        for target in ["a", "b", "t", "inner", "c", "x", "y"] {
            for fault in [Fault::Kill, Fault::Crash, Fault::Normal, Fault::Shutdown] {
                let what = format!("{fault:?} of {target} under {strategy}");
                let spec = every_kind(strategy);
                let mut fates = BTreeMap::new();
                all(&spec, Fate::Same, &mut fates);
                assert!(foretell(&spec, target, fault, &mut fates), "{what}");
                let mut run = Run::start(spec, Config::default());
                run.check();
                let before: BTreeMap<String, Id> = run.pids.clone();
                let victim = before[target];
                let stop = |reason| Term::tuple(vec![atom("stop"), atom(reason)]).expect("a tuple");
                match fault {
                    Fault::Kill => run.kill(victim),
                    Fault::Crash => run.send(victim, atom("crash")),
                    Fault::Normal => run.send(victim, stop("normal")),
                    Fault::Shutdown => run.send(victim, stop("shutdown")),
                }
                run.check();
                assert!(run.over.is_none(), "{what}: the tree is gone");
                for (id, fate) in &fates {
                    let (was, is) = (before[id], run.pids.get(id).copied());
                    let came = match is {
                        Some(pid) if pid == was => Fate::Same,
                        Some(_) => Fate::New,
                        None => Fate::Away,
                    };
                    assert_eq!(came, *fate, "{what}: the child {id}");
                }
            }
        }
    }
}

#[test]
fn an_actor_is_killed_at_every_point_of_a_start() {
    for strategy in STRATEGIES {
        assert!(killed_at_every_point(strategy, Life::Starting) > 20);
    }
}

#[test]
fn an_actor_is_killed_at_every_point_of_a_restart() {
    for strategy in STRATEGIES {
        assert!(killed_at_every_point(strategy, Life::Restarting) > 5);
    }
}

#[test]
fn an_actor_is_killed_at_every_point_of_a_shutdown() {
    for strategy in STRATEGIES {
        assert!(killed_at_every_point(strategy, Life::Stopping) > 5);
    }
}
