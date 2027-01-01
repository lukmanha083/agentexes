//! The shard: its actors, its scheduler and the actor instructions it runs
//! (`SELF`, `MAKE_REF`, `YIELD`, `SPAWN`).

mod common;

use common::vm::*;
use ravm_core::interp::{Class, Process};
use ravm_core::shard::{
    Busy, Config, Exit, HIGH_RUN, Priority, Progress, Record, Shard, SpawnError,
};
use ravm_format::instr::Opcode;
use ravm_format::term::{Id, Term};

const SOURCE: &str = r"
module a abi 1
const #{}
const #{priority => high, durable => true}
const #{colour => red}
const #{priority => max}

; Ends with its own Pid as the reason.
func me/0 export locals 0 stack 1
    SELF
    RAISE exit
end

; Ends with its argument as the reason.
func echo/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RAISE exit
end

; Counts down from N, then returns.
func count/1 export locals 1 stack 2
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    ATOM ok
    RETURN
end

; Calls a function with a large frame N times, not as a tail call.
func calls/1 export locals 1 stack 2
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    CALL wide/0
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    ATOM ok
    RETURN
end
func wide/0 locals 60 stack 4
    ATOM ok
    RETURN
end

; Never yields and never ends.
func forever/0 export locals 0 stack 0
loop:
    JUMP @loop
end

; Yields and never ends.
func yield_forever/0 export locals 0 stack 0
loop:
    YIELD
    JUMP @loop
end

; Yields three times.
func yielder/0 export locals 0 stack 1
    YIELD
    YIELD
    YIELD
    ATOM ok
    RETURN
end

; Two references, as the reason.
func refs/0 export locals 0 stack 2
    MAKE_REF
    MAKE_REF
    MAKE_TUPLE 2
    RAISE exit
end

; Spawns a:me/0 and ends with the child's Pid as the reason.
func spawn_me/0 export locals 0 stack 4
    ATOM a
    ATOM me
    NIL
    CONST 0
    SPAWN
    RAISE exit
end

; Spawns a:echo/1 on {1, [x]} with options, and returns.
func spawn_echo/0 export locals 0 stack 6
    ATOM a
    ATOM echo
    INT 1
    ATOM x
    NIL
    CONS
    MAKE_TUPLE 2
    NIL
    CONS
    CONST 1
    SPAWN
    POP
    ATOM ok
    RETURN
end

; Spawns a:me/0, then fails: the turn aborts.
func spawn_then_fail/0 export locals 0 stack 4
    ATOM a
    ATOM me
    NIL
    CONST 0
    SPAWN
    RAISE error
end

; Spawns a:me/0, works for a while, then returns.
func spawn_then_count/0 export locals 0 stack 4
    ATOM a
    ATOM me
    NIL
    CONST 0
    SPAWN
    POP
    INT 3000
    CALL count/1
    RETURN
end

; Spawns a:me/0 twice, then returns.
func spawn_two/0 export locals 0 stack 4
    ATOM a
    ATOM me
    NIL
    CONST 0
    SPAWN
    POP
    ATOM a
    ATOM me
    NIL
    CONST 0
    SPAWN
    POP
    ATOM ok
    RETURN
end

func spawn_bad_module/0 export locals 0 stack 4
    INT 1
    ATOM me
    NIL
    CONST 0
    SPAWN
    RETURN
end
func spawn_improper_args/0 export locals 0 stack 4
    ATOM a
    ATOM me
    ATOM nope
    CONST 0
    SPAWN
    RETURN
end
func spawn_unknown_option/0 export locals 0 stack 4
    ATOM a
    ATOM me
    NIL
    CONST 2
    SPAWN
    RETURN
end
func spawn_max_priority/0 export locals 0 stack 4
    ATOM a
    ATOM me
    NIL
    CONST 3
    SPAWN
    RETURN
end
func spawn_options_not_a_map/0 export locals 0 stack 4
    ATOM a
    ATOM me
    NIL
    NIL
    SPAWN
    RETURN
end
func spawn_unknown_module/0 export locals 0 stack 4
    ATOM nowhere
    ATOM me
    NIL
    CONST 0
    SPAWN
    RETURN
end
func spawn_wrong_arity/0 export locals 0 stack 4
    ATOM a
    ATOM echo
    NIL
    CONST 0
    SPAWN
    RETURN
end
func spawn_unexported/0 export locals 0 stack 4
    ATOM a
    ATOM hidden
    NIL
    CONST 0
    SPAWN
    RETURN
end
; Spawns a function that does not exist on the given arguments.
func spawn_list/1 export locals 1 stack 4
    ATOM a
    ATOM nothing
    LOAD_LOCAL 0
    CONST 0
    SPAWN
    RETURN
end
func hidden/0 locals 0 stack 1
    ATOM ok
    RETURN
end
";

fn shard_with(config: Config) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
    Shard::new(SHARD, config, atoms, release)
}

fn shard() -> Shard {
    shard_with(Config::default())
}

fn spawn(shard: &mut Shard, function: &str, arguments: &[Term], priority: Priority) -> Id {
    let module = shard.atoms().lookup("a").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard
        .spawn(module, function, arguments, priority)
        .expect("spawns")
}

/// Runs shard slices until nothing is runnable, at most `slices` of them.
fn settle(shard: &mut Shard, slices: usize) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..slices {
        let progress = shard.run();
        records.extend(shard.take_records());
        if progress == Progress::Idle {
            return records;
        }
    }
    panic!("still runnable after {slices} shard slices");
}

/// How an actor ended, with its exit reason as a term.
#[derive(Debug, Clone, PartialEq)]
enum End {
    Normal,
    Raised(Class, Term),
    TurnLimit,
    Unsupported(Opcode),
    Other(String),
}

fn ends(shard: &Shard, records: &[Record]) -> Vec<(Id, End)> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Exited { pid, exit, remains } => {
                Some((*pid, end(shard, exit.clone(), remains)))
            }
            _ => None,
        })
        .collect()
}

fn end(shard: &Shard, exit: Exit, remains: &Process) -> End {
    match exit {
        Exit::Normal => End::Normal,
        Exit::Raised { class, reason } => End::Raised(
            class,
            remains
                .arena()
                .export(reason, shard.atoms())
                .expect("a term"),
        ),
        Exit::TurnLimit => End::TurnLimit,
        Exit::Unsupported(opcode) => End::Unsupported(opcode),
        other => End::Other(format!("{other:?}")),
    }
}

fn end_of(shard: &Shard, records: &[Record], pid: Id) -> End {
    ends(shard, records)
        .into_iter()
        .find_map(|(exited, end)| (exited == pid).then_some(end))
        .unwrap_or_else(|| panic!("{pid:?} did not exit"))
}

/// The actors that other actors spawned.
fn spawned(records: &[Record]) -> Vec<(Id, Id, Priority, bool)> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Spawned {
                pid,
                parent: Some(parent),
                priority,
                durable,
            } => Some((*pid, *parent, *priority, *durable)),
            _ => None,
        })
        .collect()
}

fn slices(records: &[Record]) -> Vec<(Id, u64)> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Slice {
                pid, reductions, ..
            } => Some((*pid, *reductions)),
            _ => None,
        })
        .collect()
}

fn exit_reason(term: Term) -> End {
    End::Raised(Class::Exit, term)
}

fn error_reason(reason: &str) -> End {
    End::Raised(Class::Error, atom(reason))
}

#[test]
fn self_is_the_actors_pid() {
    let mut shard = shard();
    let pid = spawn(&mut shard, "me", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    assert_eq!(end_of(&shard, &records, pid), exit_reason(Term::Pid(pid)));
    assert_eq!(shard.actors(), 0);
}

#[test]
fn spawned_actors_get_new_pids() {
    let mut shard = shard();
    let a = spawn(&mut shard, "me", &[], Priority::Normal);
    let b = spawn(&mut shard, "me", &[], Priority::Normal);
    assert_ne!(a, b);
    assert_eq!((a.shard, b.shard), (SHARD, SHARD));
    assert_eq!(shard.actors(), 2);
}

#[test]
fn make_ref_gives_a_new_reference_each_time() {
    let mut shard = shard();
    let a = spawn(&mut shard, "refs", &[], Priority::Normal);
    let b = spawn(&mut shard, "refs", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    let mut seen = Vec::new();
    for pid in [a, b] {
        let End::Raised(Class::Exit, Term::Tuple(ref refs)) = end_of(&shard, &records, pid) else {
            panic!("not a pair");
        };
        for reference in refs.elements() {
            let Term::Reference(id) = reference else {
                panic!("not a reference: {reference:?}");
            };
            assert_eq!(id.shard, SHARD);
            seen.push(id.serial.get());
        }
    }
    let mut unique = seen.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), seen.len(), "{seen:?}");
}

#[test]
fn spawn_starts_a_child_when_the_turn_commits() {
    let mut shard = shard();
    let parent = spawn(&mut shard, "spawn_me", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    let End::Raised(Class::Exit, Term::Pid(child)) = end_of(&shard, &records, parent) else {
        panic!("the parent did not end with a Pid");
    };
    assert_eq!(
        spawned(&records),
        [(child, parent, Priority::Normal, false)]
    );
    // The child knows itself by the Pid its parent was given.
    assert_eq!(
        end_of(&shard, &records, child),
        exit_reason(Term::Pid(child))
    );
    // The parent's exit comes first: the child exists from the commit on.
    let order: Vec<_> = records
        .iter()
        .filter_map(|record| match record {
            Record::Spawned { pid, .. } => Some(("spawned", *pid)),
            Record::Exited { pid, .. } => Some(("exited", *pid)),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        [
            ("spawned", parent),
            ("exited", parent),
            ("spawned", child),
            ("exited", child)
        ]
    );
}

#[test]
fn spawn_copies_the_arguments_and_takes_the_options() {
    let mut shard = shard();
    let parent = spawn(&mut shard, "spawn_echo", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    assert_eq!(end_of(&shard, &records, parent), End::Normal);
    let [(child, from, Priority::High, true)] = spawned(&records)[..] else {
        panic!("{:?}", spawned(&records));
    };
    assert_eq!(from, parent);
    assert_eq!(
        end_of(&shard, &records, child),
        exit_reason(tuple(vec![int(1), list(vec![atom("x")])]))
    );
}

#[test]
fn a_spawn_cut_in_the_middle_gives_the_same_child() {
    // One reduction at a time: the copy of the arguments is cut and taken
    // up again, with other actors running in between.
    let mut shard = shard_with(Config {
        actor_slice: 1,
        ..Config::default()
    });
    let parent = spawn(&mut shard, "spawn_echo", &[], Priority::Normal);
    let other = spawn(&mut shard, "spawn_echo", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    assert_eq!(end_of(&shard, &records, parent), End::Normal);
    assert_eq!(end_of(&shard, &records, other), End::Normal);
    let children = spawned(&records);
    assert_eq!(children.len(), 2);
    for (child, _, priority, durable) in children {
        assert_eq!((priority, durable), (Priority::High, true));
        assert_eq!(
            end_of(&shard, &records, child),
            exit_reason(tuple(vec![int(1), list(vec![atom("x")])]))
        );
    }
}

#[test]
fn a_turn_that_fails_spawns_nothing() {
    let mut shard = shard();
    let parent = spawn(&mut shard, "spawn_then_fail", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    assert_eq!(spawned(&records).len(), 0);
    assert_eq!(ends(&shard, &records).len(), 1);
    assert!(matches!(
        end_of(&shard, &records, parent),
        End::Raised(Class::Error, _)
    ));
    // The Pid the failed spawn took is not given again.
    let next = spawn(&mut shard, "me", &[], Priority::Normal);
    assert!(next.serial.get() > parent.serial.get() + 1, "{next:?}");
}

#[test]
fn spawn_checks_its_operands() {
    for (function, reason) in [
        ("spawn_bad_module", "badarg"),
        ("spawn_improper_args", "badarg"),
        ("spawn_unknown_option", "badarg"),
        ("spawn_max_priority", "badarg"),
        ("spawn_options_not_a_map", "badarg"),
        ("spawn_unknown_module", "undef"),
        ("spawn_wrong_arity", "undef"),
        ("spawn_unexported", "undef"),
    ] {
        let mut shard = shard();
        let pid = spawn(&mut shard, function, &[], Priority::Normal);
        let records = settle(&mut shard, 1);
        assert_eq!(
            end_of(&shard, &records, pid),
            error_reason(reason),
            "{function}"
        );
        assert_eq!(spawned(&records).len(), 0, "{function}");
    }
}

#[test]
fn spawn_charges_the_walk_of_its_arguments_whatever_it_finds() {
    // What an actor spends that spawns on a list of `length` elements, and
    // the error it ends with.
    let spent = |length: usize| {
        let mut shard = shard();
        shard.trace_slices(true);
        let arguments = [list(vec![int(0); length])];
        let pid = spawn(&mut shard, "spawn_list", &arguments, Priority::Normal);
        let records = settle(&mut shard, 1);
        let [(_, reductions)] = slices(&records)[..] else {
            panic!("more than one slice");
        };
        (reductions, end_of(&shard, &records, pid))
    };
    let (none, end) = spent(0);
    assert_eq!(end, error_reason("undef"));
    // 255 cells are 15 reductions, at 1 per 16.
    assert_eq!(spent(255), (none + 15, error_reason("undef")));
    // A longer list is refused, and what was walked of it is paid for.
    assert_eq!(spent(256), (none + 15, error_reason("badarg")));
    assert_eq!(spent(1_000), (none + 15, error_reason("badarg")));
}

#[test]
fn spawn_counts_the_children_of_the_turn_against_the_limit() {
    let mut shard = shard_with(Config {
        max_actors: 2,
        ..Config::default()
    });
    let parent = spawn(&mut shard, "spawn_two", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    assert_eq!(
        end_of(&shard, &records, parent),
        error_reason("system_limit")
    );
    assert_eq!(spawned(&records).len(), 0);
    // What the aborted turn held is free again.
    spawn(&mut shard, "me", &[], Priority::Normal);
    spawn(&mut shard, "me", &[], Priority::Normal);
    let module = shard.atoms().lookup("a").expect("atom");
    let me = shard.atoms().lookup("me").expect("atom");
    assert_eq!(
        shard.spawn(module, me, &[], Priority::Normal),
        Err(SpawnError::SystemLimit)
    );
}

#[test]
fn spawn_from_outside_checks_the_function() {
    let mut shard = shard();
    let module = shard.atoms().lookup("a").expect("atom");
    let echo = shard.atoms().lookup("echo").expect("atom");
    let hidden = shard.atoms().lookup("hidden").expect("atom");
    assert_eq!(
        shard.spawn(module, echo, &[], Priority::Normal),
        Err(SpawnError::Undefined)
    );
    assert_eq!(
        shard.spawn(module, hidden, &[], Priority::Normal),
        Err(SpawnError::Undefined)
    );
    assert_eq!(
        shard.spawn(echo, echo, &[int(1)], Priority::Normal),
        Err(SpawnError::Undefined)
    );
    let many = vec![int(0); 256];
    assert_eq!(
        shard.spawn(module, echo, &many, Priority::Normal),
        Err(SpawnError::BadArg)
    );
    assert_eq!(shard.actors(), 0);
}

#[test]
fn yield_ends_the_slice() {
    let mut shard = shard();
    shard.trace_slices(true);
    let a = spawn(&mut shard, "yielder", &[], Priority::Normal);
    let b = spawn(&mut shard, "yielder", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    let order: Vec<Id> = slices(&records).into_iter().map(|(pid, _)| pid).collect();
    assert_eq!(order, [a, b, a, b, a, b, a, b]);
    assert_eq!(end_of(&shard, &records, a), End::Normal);
    assert_eq!(end_of(&shard, &records, b), End::Normal);
}

#[test]
fn actors_take_turns_and_all_finish() {
    let mut shard = shard();
    shard.trace_slices(true);
    let pids: Vec<Id> = (0..4)
        .map(|_| spawn(&mut shard, "count", &[int(3_000)], Priority::Normal))
        .collect();
    let records = settle(&mut shard, 10);
    for pid in &pids {
        assert_eq!(end_of(&shard, &records, *pid), End::Normal);
    }
    // Each needs several actor slices, and they are given round-robin.
    let order: Vec<Id> = slices(&records).into_iter().map(|(pid, _)| pid).collect();
    assert!(order.len() > 2 * pids.len());
    assert_eq!(order[..pids.len()], pids[..]);
    assert_eq!(order[pids.len()..2 * pids.len()], pids[..]);
    for (_, reductions) in slices(&records) {
        assert!(reductions <= Config::default().actor_slice);
    }
}

#[test]
fn an_actor_that_never_yields_does_not_stop_the_others() {
    let mut shard = shard();
    let stuck = spawn(&mut shard, "forever", &[], Priority::Normal);
    let counter = spawn(&mut shard, "count", &[int(20_000)], Priority::Normal);
    let mut records = Vec::new();
    for _ in 0..10 {
        assert_eq!(shard.run(), Progress::More);
        records.extend(shard.take_records());
    }
    assert_eq!(end_of(&shard, &records, counter), End::Normal);
    assert!(ends(&shard, &records).iter().all(|(pid, _)| *pid != stuck));
    assert_eq!(shard.actors(), 1);
}

#[test]
fn a_shard_says_how_many_are_runnable_and_since_when_without_a_slice() {
    let mut shard = shard();
    let none = Busy {
        runnable: 0,
        since: None,
        requests: 0,
    };
    assert_eq!(shard.busy(), none);
    shard.advance(10);
    spawn(&mut shard, "forever", &[], Priority::Normal);
    shard.advance(30);
    spawn(&mut shard, "forever", &[], Priority::Normal);
    let counter = spawn(&mut shard, "count", &[int(20_000)], Priority::Normal);
    // Runnable since they were made, the first of them longest.
    assert_eq!(
        shard.busy(),
        Busy {
            runnable: 3,
            since: Some(10),
            requests: 0
        }
    );
    // It is said, not changed, by the asking.
    assert_eq!(shard.busy(), shard.busy());
    // An actor that had a slice is runnable since then: the time the
    // shard was told last.
    shard.advance(70);
    let mut records = Vec::new();
    for _ in 0..10 {
        assert_eq!(shard.run(), Progress::More);
        records.extend(shard.take_records());
    }
    assert_eq!(end_of(&shard, &records, counter), End::Normal);
    assert_eq!(
        shard.busy(),
        Busy {
            runnable: 2,
            since: Some(70),
            requests: 0
        }
    );
    // One that waits is not runnable.
    let mut shard = self::shard();
    spawn(&mut shard, "count", &[int(3)], Priority::Normal);
    settle(&mut shard, 10);
    assert_eq!(shard.busy(), none);
}

#[test]
fn a_shard_slice_ends_when_its_reductions_are_spent() {
    let config = Config {
        actor_slice: 100,
        shard_slice: 1_000,
        ..Config::default()
    };
    let mut shard = shard_with(config);
    shard.trace_slices(true);
    spawn(&mut shard, "forever", &[], Priority::Normal);
    spawn(&mut shard, "forever", &[], Priority::Normal);
    assert_eq!(shard.run(), Progress::More);
    let spent: u64 = slices(&shard.take_records()).iter().map(|(_, r)| r).sum();
    assert_eq!(spent, config.shard_slice);
}

#[test]
fn high_goes_first_but_normal_is_not_starved() {
    let config = Config {
        actor_slice: 100,
        ..Config::default()
    };
    let mut shard = shard_with(config);
    shard.trace_slices(true);
    let high = spawn(&mut shard, "forever", &[], Priority::High);
    let normal = spawn(&mut shard, "forever", &[], Priority::Normal);
    shard.run();
    let order: Vec<Id> = slices(&shard.take_records())
        .into_iter()
        .map(|(pid, _)| pid)
        .collect();
    // Eight to `high`, then one to `normal`. The number is written out:
    // changing it changes every schedule, so it must not pass unnoticed.
    assert_eq!(HIGH_RUN, 8);
    let mut expected = vec![high; 8];
    expected.push(normal);
    assert!(order.len() >= 2 * expected.len());
    for (index, pid) in order.iter().enumerate() {
        assert_eq!(*pid, expected[index % expected.len()], "slice {index}");
    }
}

#[test]
fn a_shard_slice_of_nothing_still_runs_an_actor() {
    let mut shard = shard_with(Config {
        shard_slice: 0,
        ..Config::default()
    });
    let pid = spawn(&mut shard, "me", &[], Priority::Normal);
    let records = settle(&mut shard, 10);
    assert_eq!(end_of(&shard, &records, pid), exit_reason(Term::Pid(pid)));
}

#[test]
fn max_goes_before_everything() {
    let mut shard = shard();
    shard.trace_slices(true);
    let normal = spawn(&mut shard, "yielder", &[], Priority::Normal);
    let high = spawn(&mut shard, "yielder", &[], Priority::High);
    let max = spawn(&mut shard, "yielder", &[], Priority::Max);
    let records = settle(&mut shard, 1);
    let order: Vec<Id> = slices(&records).into_iter().map(|(pid, _)| pid).collect();
    let mut expected = vec![max; 4];
    expected.extend([high; 4]);
    expected.extend([normal; 4]);
    assert_eq!(order, expected);
}

#[test]
fn nothing_a_turn_does_is_seen_before_it_commits() {
    let mut shard = shard_with(Config {
        shard_slice: 500,
        ..Config::default()
    });
    let parent = spawn(&mut shard, "spawn_then_count", &[], Priority::Normal);
    shard.take_records();
    // The spawn is the first thing the parent does, and it works for many
    // shard slices after it. Until it ends there is no child.
    let mut waited = 0;
    let records = loop {
        shard.run();
        let records = shard.take_records();
        if !records.is_empty() {
            break records;
        }
        assert_eq!(shard.actors(), 1);
        waited += 1;
    };
    assert!(waited > 10, "{waited}");
    assert!(
        matches!(records[..], [Record::Exited { pid, .. }, Record::Spawned { parent: Some(from), .. }, ..] if pid == parent && from == parent),
        "{records:?}"
    );
}

#[test]
fn a_turn_stopped_at_any_reduction_leaves_only_the_exit() {
    let config = |ceiling: u64| Config {
        actor_slice: 7,
        max_actors: 3,
        max_turn_reductions: ceiling,
        ..Config::default()
    };
    let outcome = |ceiling: u64| {
        let mut shard = shard_with(config(ceiling));
        let parent = spawn(&mut shard, "spawn_two", &[], Priority::Normal);
        let records = settle(&mut shard, 1);
        (end_of(&shard, &records, parent), spawned(&records).len())
    };
    // What the turn needs: the least ceiling under which it commits.
    let needed = (1..1_000)
        .find(|ceiling| outcome(*ceiling).0 == End::Normal)
        .expect("the turn is short");
    assert!(needed > 10, "{needed}");

    for ceiling in 1..needed {
        let mut shard = shard_with(config(ceiling));
        let parent = spawn(&mut shard, "spawn_two", &[], Priority::Normal);
        let records = settle(&mut shard, 1);
        assert_eq!(
            end_of(&shard, &records, parent),
            End::TurnLimit,
            "{ceiling}"
        );
        // No child, and nothing else happened.
        assert_eq!(spawned(&records).len(), 0, "{ceiling}");
        assert_eq!(ends(&shard, &records).len(), 1, "{ceiling}");
        assert_eq!(shard.actors(), 0, "{ceiling}");
        // Every place in the shard is free again, and no Pid comes back.
        let after: Vec<Id> = (0..3)
            .map(|_| spawn(&mut shard, "forever", &[], Priority::Normal))
            .collect();
        assert!(
            after.iter().all(|pid| pid.serial > parent.serial),
            "{ceiling}"
        );
    }

    // With what it needs or more, the turn commits, whatever the slices.
    for ceiling in [needed, needed + 1, needed + 100, u64::MAX] {
        assert_eq!(outcome(ceiling), (End::Normal, 2), "{ceiling}");
    }
}

#[test]
fn the_ceiling_of_a_turn_does_not_depend_on_its_slices() {
    // The least ceiling under which a turn commits is the same however
    // the turn is cut into slices, though its calls cost more than one
    // reduction and so go over a short slice. (This turn has no operation
    // that is cut and taken up again: such a one pays for each time.)
    let needed = |actor_slice: u64| {
        (1..100_000u64)
            .find(|ceiling| {
                let mut shard = shard_with(Config {
                    actor_slice,
                    max_turn_reductions: *ceiling,
                    ..Config::default()
                });
                let pid = spawn(&mut shard, "calls", &[int(40)], Priority::Normal);
                let records = settle(&mut shard, 10);
                end_of(&shard, &records, pid) == End::Normal
            })
            .expect("the turn is short")
    };
    let whole = needed(1_000_000);
    for actor_slice in [1, 2, 3, 7, 50] {
        assert_eq!(needed(actor_slice), whole, "slices of {actor_slice}");
    }
    // It is what the turn spends: a turn that has spent exactly its
    // ceiling when it ends has ended in time.
    let mut shard = shard();
    shard.trace_slices(true);
    let pid = spawn(&mut shard, "calls", &[int(40)], Priority::Normal);
    let records = settle(&mut shard, 10);
    assert_eq!(end_of(&shard, &records, pid), End::Normal);
    let spent: u64 = records
        .iter()
        .map(|record| match record {
            Record::Slice {
                reductions, beyond, ..
            } => reductions + beyond,
            _ => 0,
        })
        .sum();
    assert_eq!(whole, spent);
}

#[test]
fn a_turn_that_never_ends_is_stopped_at_the_ceiling() {
    let mut shard = shard_with(Config {
        actor_slice: 300,
        max_turn_reductions: 10_000,
        ..Config::default()
    });
    shard.trace_slices(true);
    let stuck = spawn(&mut shard, "forever", &[], Priority::Normal);
    // Yielding does not end a turn, so it does not escape the ceiling.
    let polite = spawn(&mut shard, "yield_forever", &[], Priority::Normal);
    let records = settle(&mut shard, 1);
    assert_eq!(end_of(&shard, &records, stuck), End::TurnLimit);
    assert_eq!(end_of(&shard, &records, polite), End::TurnLimit);
    for pid in [stuck, polite] {
        let spent: u64 = slices(&records)
            .iter()
            .filter_map(|(actor, reductions)| (*actor == pid).then_some(reductions))
            .sum();
        assert_eq!(spent, 10_000, "{pid:?}");
    }
}

#[test]
fn what_an_actor_was_given_can_be_collected_in_its_first_turn() {
    // No turn mark lies above the arguments of a spawn.
    let mut shard = shard();
    let argument = tuple(vec![int(1), int(2), int(3)]);
    let pid = spawn(
        &mut shard,
        "echo",
        core::slice::from_ref(&argument),
        Priority::Normal,
    );
    let records = settle(&mut shard, 1);
    let Some(Record::Exited { remains, .. }) = records
        .iter()
        .find(|record| matches!(record, Record::Exited { .. }))
    else {
        panic!("no exit");
    };
    assert_eq!(remains.floor(), 0);
    assert_eq!(end_of(&shard, &records, pid), exit_reason(argument));
}

/// Everything a run of the shard shows, by Pid.
fn history(config: Config) -> Vec<String> {
    let mut shard = shard_with(config);
    shard.trace_slices(true);
    spawn(&mut shard, "spawn_two", &[], Priority::High);
    spawn(&mut shard, "count", &[int(5_000)], Priority::Normal);
    spawn(&mut shard, "forever", &[], Priority::Normal);
    spawn(&mut shard, "yielder", &[], Priority::High);
    spawn(&mut shard, "refs", &[], Priority::Normal);
    spawn(&mut shard, "spawn_echo", &[], Priority::Normal);
    let mut history = Vec::new();
    for _ in 0..8 {
        shard.run();
        for record in shard.take_records() {
            history.push(match &record {
                Record::Exited { pid, exit, remains } => {
                    format!("{pid:?} {:?}", end(&shard, exit.clone(), remains))
                }
                other => format!("{other:?}"),
            });
        }
    }
    history
}

#[test]
fn the_same_input_gives_the_same_schedule() {
    let config = Config {
        actor_slice: 300,
        shard_slice: 2_000,
        ..Config::default()
    };
    let first = history(config);
    assert!(first.len() > 20, "{first:?}");
    assert_eq!(first, history(config));
}

#[test]
fn a_process_run_alone_has_no_actor_instructions() {
    let vm = vm(&[SOURCE]);
    for (function, opcode) in [
        ("me", Opcode::SelfPid),
        ("refs", Opcode::MakeRef),
        ("yielder", Opcode::Yield),
        ("spawn_me", Opcode::Spawn),
    ] {
        let (res, _) = vm.sliced("a", function, &[], ROOM, 1_000);
        assert_eq!(res, Res::Unsupported(opcode), "{function}");
    }
}
