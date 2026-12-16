//! The examples of `examples/actors/` do what they say, and what the
//! milestone asks of the scheduler: an actor that never yields does not
//! keep another from running (specification §9.2, §15).

mod common;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::Class;
use ravm_core::shard::{Config, Exit, HIGH_RUN, Priority, Progress, Record, Shard};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

const PING_PONG: &str = include_str!("../examples/actors/ping_pong.rasm");
const FAN_OUT: &str = include_str!("../examples/actors/fan_out.rasm");

/// For the test of fairness.
const BUSY: &str = "module busy abi 1
; Never ends its turn.
func spin/0 export locals 0 stack 1
on:
    JUMP @on
end
; Ends with the message that comes.
func once/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end
";

fn shard(config: Config) -> Shard {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    for source in [PING_PONG, FAN_OUT, BUSY] {
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES)
            .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind));
        let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
        release.add(loaded).expect("a new name");
    }
    Shard::new(SHARD, config, atoms, release)
}

fn spawn(shard: &mut Shard, module: &str, function: &str, arguments: &[Term]) -> Id {
    let module = shard.atoms().lookup(module).expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard
        .spawn(module, function, arguments, Priority::Normal)
        .expect("spawns")
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

/// How every actor ended, in order: its Pid, and the reason it raised
/// `exit` with, or `None` if it returned. Any other end fails the test.
fn run(shard: &mut Shard) -> Vec<(Id, Option<Term>)> {
    let mut ends = Vec::new();
    let mut slices = 0;
    loop {
        let progress = shard.run();
        for record in shard.take_records() {
            let Record::Exited { pid, exit, remains } = record else {
                continue;
            };
            let reason = match exit {
                Exit::Normal => None,
                Exit::Raised {
                    class: Class::Exit,
                    reason,
                } => Some(
                    remains
                        .arena()
                        .export(reason, shard.atoms())
                        .expect("a term"),
                ),
                other => panic!("{pid:?} ended with {other:?}"),
            };
            ends.push((pid, reason));
        }
        shard.check().expect("consistent");
        if progress == Progress::Idle {
            return ends;
        }
        slices += 1;
        assert!(slices < 1_000_000, "the shard does not come to rest");
    }
}

/// Slices of the usual size, and slices that cut everything.
fn configs() -> [Config; 3] {
    [
        Config::default(),
        Config {
            actor_slice: 1,
            ..Config::default()
        },
        Config {
            actor_slice: 37,
            shard_slice: 100,
            ..Config::default()
        },
    ]
}

#[test]
fn ping_pong_answers_every_call() {
    for config in configs() {
        let mut shard = shard(config);
        let ping = spawn(&mut shard, "ping_pong", "ping", &[Term::Integer(250)]);
        let ends = run(&mut shard);
        let rounds = Term::tuple(vec![atom("rounds"), Term::Integer(250)]).expect("a tuple");
        // The ping ends with its count; the pong it started was told to
        // stop, and returned. Nobody is left.
        let [(first, reason), (_, None)] = &ends[..] else {
            panic!("{ends:?}");
        };
        assert_eq!((*first, reason.as_ref()), (ping, Some(&rounds)));
        assert_eq!(shard.actors(), 0);
    }
}

#[test]
fn fan_out_gathers_what_every_worker_sends() {
    for config in configs() {
        let mut shard = shard(config);
        let count = 120;
        let parent = spawn(&mut shard, "fan_out", "fan_out", &[Term::Integer(count)]);
        let ends = run(&mut shard);
        let sum = (1..=count).map(|n| n * n).sum();
        let expected = Term::tuple(vec![atom("sum"), Term::Integer(sum)]).expect("a tuple");
        // Every worker returned, and then the parent had the sum.
        assert_eq!(ends.len(), usize::try_from(count).expect("a count") + 1);
        assert!(
            ends[..ends.len() - 1]
                .iter()
                .all(|(_, reason)| reason.is_none())
        );
        assert_eq!(ends.last(), Some(&(parent, Some(expected))));
        assert_eq!(shard.actors(), 0);
    }
}

#[test]
fn a_stray_worker_that_fails_does_not_touch_the_fan_out() {
    // A worker given something that is not a number fails in `MUL`; the
    // parent is linked with it. Spawned from outside, as the parent does.
    let mut shard = shard(Config::default());
    let parent = spawn(&mut shard, "fan_out", "fan_out", &[Term::Integer(3)]);
    let arguments = [Term::Pid(parent), atom("three")];
    let stray = spawn(&mut shard, "fan_out", "square", &arguments);
    let mut ended = Vec::new();
    while shard.run() == Progress::More {}
    for record in shard.take_records() {
        if let Record::Exited { pid, exit, .. } = record {
            ended.push((pid, exit));
        }
    }
    // The stray worker is not linked: it fails alone, and the parent, which
    // got its three results, ends as it should.
    assert!(matches!(
        ended.iter().find(|(pid, _)| *pid == stray),
        Some((
            _,
            Exit::Raised {
                class: Class::Error,
                ..
            }
        ))
    ));
    assert!(matches!(
        ended.iter().find(|(pid, _)| *pid == parent),
        Some((
            _,
            Exit::Raised {
                class: Class::Exit,
                ..
            }
        ))
    ));
}

#[test]
fn a_linked_worker_that_is_killed_takes_the_fan_out_with_it() {
    // A call of the shard gives one actor slice.
    let mut shard = shard(Config {
        shard_slice: 1,
        ..Config::default()
    });
    let parent = spawn(&mut shard, "fan_out", "fan_out", &[Term::Integer(3)]);
    // In its first the parent spawns its workers and waits. They exist,
    // and have not run.
    shard.trace_slices(true);
    let mut workers = Vec::new();
    while workers.is_empty() {
        shard.run();
        for record in shard.take_records() {
            if let Record::Spawned { pid, .. } = record
                && pid != parent
            {
                workers.push(pid);
            }
        }
    }
    assert_eq!(workers.len(), 3);
    assert!(shard.kill(workers[1]));
    while shard.run() == Progress::More {}
    let parents = shard
        .take_records()
        .into_iter()
        .filter_map(|record| match record {
            Record::Exited { pid, exit, .. } if pid == parent => Some(exit),
            _ => None,
        })
        .collect::<Vec<_>>();
    // The parent did not end by itself: the link told it. Its other
    // workers, linked with it, are gone as well, whether they had sent
    // their result or not.
    assert!(matches!(parents[..], [Exit::Signal(_)]), "{parents:?}");
    assert_eq!(shard.actors(), 0);
    shard.check().expect("consistent");
}

#[test]
fn an_actor_with_a_message_waits_one_slice_for_each_that_never_yields() {
    for spinners in [1usize, 7, 40] {
        let config = Config::default();
        let mut shard = shard(config);
        let waiting = spawn(&mut shard, "busy", "once", &[]);
        assert_eq!(shard.run(), Progress::Idle);
        for _ in 0..spinners {
            spawn(&mut shard, "busy", "spin", &[]);
        }
        // Every spinner is in the middle of a turn it never ends.
        assert_eq!(shard.run(), Progress::More);
        shard.take_records();
        shard.trace_slices(true);
        shard.send(waiting, &atom("now")).expect("is sent");
        let mut others = 0;
        let mut ran = false;
        'wait: for _ in 0..1_000 {
            shard.run();
            for record in shard.take_records() {
                match record {
                    Record::Slice { pid, .. } if pid == waiting => {
                        ran = true;
                        break 'wait;
                    }
                    Record::Slice {
                        reductions, beyond, ..
                    } => others += reductions + beyond,
                    _ => {}
                }
            }
        }
        assert!(ran, "{spinners} spinners keep the other from running");
        // It is behind each of them once in its queue, and no more.
        let most = config.actor_slice * spinners as u64;
        assert!(
            others <= most,
            "{others} reductions before it ran, {spinners} spinners"
        );
    }
}

#[test]
fn a_normal_actor_runs_between_high_ones_that_never_yield() {
    let config = Config::default();
    let mut shard = shard(config);
    let waiting = spawn(&mut shard, "busy", "once", &[]);
    assert_eq!(shard.run(), Progress::Idle);
    let module = shard.atoms().lookup("busy").expect("module atom");
    let spin = shard.atoms().lookup("spin").expect("function atom");
    for _ in 0..20 {
        shard
            .spawn(module, spin, &[], Priority::High)
            .expect("spawns");
    }
    assert_eq!(shard.run(), Progress::More);
    shard.take_records();
    shard.trace_slices(true);
    shard.send(waiting, &atom("now")).expect("is sent");
    let mut others = 0;
    let mut ran = false;
    'wait: for _ in 0..1_000 {
        shard.run();
        for record in shard.take_records() {
            match record {
                Record::Slice { pid, .. } if pid == waiting => {
                    ran = true;
                    break 'wait;
                }
                Record::Slice {
                    reductions, beyond, ..
                } => others += reductions + beyond,
                _ => {}
            }
        }
    }
    assert!(ran, "high actors keep a normal one from running");
    // However many they are, at most `HIGH_RUN` of their slices come first.
    assert!(
        others <= config.actor_slice * u64::from(HIGH_RUN),
        "{others}"
    );
}
