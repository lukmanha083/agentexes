//! `SPAWN_LINK`, `SPAWN_MONITOR` (contract 05 §5) and the registry of
//! names: `REGISTER`, `UNREGISTER`, `WHEREIS` (§6).

mod common;

use common::vm::*;
use ravm_core::interp::{Class, Process};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

const SOURCE: &str = r"
module n abi 1
const #{}

; Waits for a message and ends with it.
func idle/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; The same, trapping exits.
func trap/0 export locals 0 stack 1
    ATOM true
    SET_TRAP_EXIT
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Ends with the reason boom.
func fail/0 export locals 0 stack 1
    ATOM boom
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

; Spawns n:Function/0 with a link and ends with {Child, Message} when a
; message comes.
func spawn_link/1 export locals 2 stack 4
    ATOM n
    LOAD_LOCAL 0
    NIL
    CONST 0
    SPAWN_LINK
    STORE_LOCAL 1
    ATOM infinity
    RECEIVE @none
    LOAD_LOCAL 1
    SWAP
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; The same, trapping exits.
func trap_spawn_link/1 export locals 2 stack 4
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    TAIL_CALL spawn_link/1
end

; Spawns n:idle/0 with a link and ends with Reason in the same turn.
func spawn_link_exit/1 export locals 1 stack 4
    ATOM n
    ATOM idle
    NIL
    CONST 0
    SPAWN_LINK
    POP
    LOAD_LOCAL 0
    RAISE exit
end

; Spawns n:idle/0 with a link, then fails: the turn aborts.
func spawn_link_fail/0 export locals 0 stack 4
    ATOM n
    ATOM idle
    NIL
    CONST 0
    SPAWN_LINK
    RAISE error
end

; Spawns n:Function/0 with a monitor and ends with {{Child, Ref}, Message}
; when a message comes.
func spawn_monitor/1 export locals 2 stack 4
    ATOM n
    LOAD_LOCAL 0
    NIL
    CONST 0
    SPAWN_MONITOR
    STORE_LOCAL 1
    ATOM infinity
    RECEIVE @none
    LOAD_LOCAL 1
    SWAP
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Sends itself `noise`, spawns n:Function/0 with a monitor and takes the
; message with the monitor's reference.
func spawn_monitor_ref/1 export locals 1 stack 4
    SELF
    ATOM noise
    SEND
    ATOM n
    LOAD_LOCAL 0
    NIL
    CONST 0
    SPAWN_MONITOR
    GET_ELEMENT 1
    ATOM infinity
    RECEIVE_REF @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Spawns n:idle/0 with a monitor twice, and returns.
func spawn_monitor_twice/0 export locals 0 stack 4
    ATOM n
    ATOM idle
    NIL
    CONST 0
    SPAWN_MONITOR
    POP
    ATOM n
    ATOM idle
    NIL
    CONST 0
    SPAWN_MONITOR
    POP
    NIL
    RETURN
end

; The spawns with the operands given.
func op_spawn_link/4 export locals 4 stack 4
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    SPAWN_LINK
    RETURN
end

func op_spawn_monitor/4 export locals 4 stack 4
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    SPAWN_MONITOR
    RETURN
end

; Gives itself Name and ends with the message that comes.
func named/1 export locals 1 stack 2
    LOAD_LOCAL 0
    SELF
    REGISTER
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Sends Message to Name and returns.
func send/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    NIL
    RETURN
end

; Ends with what WHEREIS gives for Name.
func whereis/1 export locals 1 stack 1
    LOAD_LOCAL 0
    WHEREIS
    RAISE exit
end

; Gives itself Name, looks, takes the name away, looks again, sends itself
; a message by the name in between, and ends with {First, Second}.
func view/1 export locals 2 stack 3
    LOAD_LOCAL 0
    SELF
    REGISTER
    LOAD_LOCAL 0
    ATOM hello
    SEND
    LOAD_LOCAL 0
    WHEREIS
    LOAD_LOCAL 0
    UNREGISTER
    LOAD_LOCAL 0
    WHEREIS
    MAKE_TUPLE 2
    RAISE exit
end

; Gives itself Name, takes it away, gives itself Other, and waits.
func rename/2 export locals 2 stack 2
    LOAD_LOCAL 0
    SELF
    REGISTER
    LOAD_LOCAL 0
    UNREGISTER
    LOAD_LOCAL 1
    SELF
    REGISTER
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Spawns n:idle/0, gives it Name, sends it `first` by that name, and returns.
func name_child/1 export locals 1 stack 5
    LOAD_LOCAL 0
    ATOM n
    ATOM idle
    NIL
    CONST 0
    SPAWN
    REGISTER
    LOAD_LOCAL 0
    ATOM first
    SEND
    NIL
    RETURN
end

; Gives Pid the name Name, then fails: the turn aborts.
func register_fail/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    REGISTER
    ATOM oops
    RAISE error
end

; Gives Pid the name Name, works for a while, then waits.
func register_slowly/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    REGISTER
    INT 3000
    CALL count/1
    POP
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Links with Partner, then the same for itself as the actor.
func linked_register_slowly/2 export locals 2 stack 2
    LOAD_LOCAL 1
    LINK
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 0
    SELF
    TAIL_CALL register_slowly/2
end

; Takes Name away, works for a while, then returns.
func unregister_slowly/1 export locals 1 stack 2
    LOAD_LOCAL 0
    UNREGISTER
    INT 3000
    CALL count/1
    RETURN
end

; Takes Name away, works for a while, gives Pid the name Other, and
; returns.
func unregister_then_register/3 export locals 3 stack 2
    LOAD_LOCAL 0
    UNREGISTER
    INT 3000
    CALL count/1
    POP
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    REGISTER
    NIL
    RETURN
end

; Takes Name away, gives Pid the name Other, and returns.
func move_name/3 export locals 3 stack 2
    LOAD_LOCAL 0
    UNREGISTER
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    REGISTER
    NIL
    RETURN
end

; Kills Pid, gives it Name, and returns.
func kill_then_register/2 export locals 2 stack 2
    LOAD_LOCAL 1
    ATOM kill
    EXIT_SIGNAL
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    REGISTER
    NIL
    RETURN
end

; Gives itself Name and ends with Reason in the same turn.
func register_exit/2 export locals 2 stack 2
    LOAD_LOCAL 0
    SELF
    REGISTER
    LOAD_LOCAL 1
    RAISE exit
end

; The instructions with the operands given.
func op_register/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    REGISTER
    NIL
    RETURN
end

func op_unregister/1 export locals 1 stack 1
    LOAD_LOCAL 0
    UNREGISTER
    NIL
    RETURN
end

func op_whereis/1 export locals 1 stack 1
    LOAD_LOCAL 0
    WHEREIS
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

/// A shard whose slices are short, so that a turn that works for a while
/// is still under way after some of them.
fn slow_shard() -> Shard {
    shard_with(Config {
        shard_slice: 500,
        ..Config::default()
    })
}

fn spawn(shard: &mut Shard, function: &str, arguments: &[Term]) -> Id {
    let module = shard.atoms().lookup("n").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard
        .spawn(module, function, arguments, Priority::Normal)
        .expect("spawns")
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

/// Runs `slices` shard slices, in which nobody may end.
fn work(shard: &mut Shard, slices: usize) {
    for _ in 0..slices {
        assert_eq!(shard.run(), Progress::More);
    }
    let records = shard.take_records();
    assert!(exits(&records).is_empty(), "{records:?}");
}

/// How an actor ended.
#[derive(Debug, Clone, PartialEq)]
enum End {
    Normal,
    /// It raised `exit` with this reason.
    Exit(Term),
    /// It raised `error` with this reason.
    Error(Term),
    /// An exit signal with this reason ended it.
    Signal(Term),
    Other(Exit),
}

fn end(shard: &Shard, exit: &Exit, remains: &Process) -> End {
    let term = |word| remains.arena().export(word, shard.atoms()).expect("a term");
    match exit {
        Exit::Normal => End::Normal,
        Exit::Raised {
            class: Class::Exit,
            reason,
        } => End::Exit(term(*reason)),
        Exit::Raised {
            class: Class::Error,
            reason,
        } => End::Error(term(*reason)),
        Exit::Signal(reason) => End::Signal(reason.term().expect("a reason")),
        other => End::Other(other.clone()),
    }
}

fn end_of(shard: &Shard, records: &[Record], pid: Id) -> End {
    records
        .iter()
        .find_map(|record| match record {
            Record::Exited {
                pid: exited,
                exit,
                remains,
            } if *exited == pid => Some(end(shard, exit, remains)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{pid:?} did not exit"))
}

/// The actors that ended, in the order in which they did.
fn exits(records: &[Record]) -> Vec<Id> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Exited { pid, .. } => Some(*pid),
            _ => None,
        })
        .collect()
}

/// The actors that `parent` spawned, in order.
fn children(records: &[Record], parent: Id) -> Vec<Id> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Spawned {
                pid,
                parent: Some(from),
                ..
            } if *from == parent => Some(*pid),
            _ => None,
        })
        .collect()
}

fn pid(id: Id) -> Term {
    Term::Pid(id)
}

fn error(reason: &str) -> End {
    End::Error(atom(reason))
}

/// A Pid of this shard that names no actor.
fn nobody() -> Id {
    Id::new(SHARD, 900_000).expect("serial")
}

/// The two elements of the tuple an actor ended with.
fn pair(end: &End) -> (Term, Term) {
    let End::Exit(Term::Tuple(pair)) = end else {
        panic!("{end:?}");
    };
    let [first, second] = pair.elements() else {
        panic!("{end:?}");
    };
    (first.clone(), second.clone())
}

fn options() -> Term {
    Term::Map(ravm_format::term::Map::new(Vec::new()).expect("a map"))
}

// §5: a child that is linked or monitored from the moment it exists.

#[test]
fn spawn_link_links_the_child_with_its_spawner() {
    let mut shard = shard();
    let plain = spawn(&mut shard, "spawn_link", &[atom("fail")]);
    let trapping = spawn(&mut shard, "trap_spawn_link", &[atom("fail")]);
    let records = settle(&mut shard);
    // The child's exit ends the spawner, or is told to one that traps.
    assert_eq!(end_of(&shard, &records, plain), End::Signal(atom("boom")));
    let [child] = children(&records, trapping)[..] else {
        panic!("{records:?}");
    };
    let end = end_of(&shard, &records, trapping);
    assert_eq!(
        pair(&end),
        (
            pid(child),
            tuple(vec![atom("EXIT"), pid(child), atom("boom")])
        )
    );
}

#[test]
fn a_child_is_linked_before_its_spawner_can_be_gone() {
    // The spawner ends in the turn of the spawn: the child is told.
    let mut shard = shard();
    let spawner = spawn(&mut shard, "spawn_link_exit", &[atom("bye")]);
    let records = settle(&mut shard);
    let [child] = children(&records, spawner)[..] else {
        panic!("{records:?}");
    };
    assert_eq!(end_of(&shard, &records, spawner), End::Exit(atom("bye")));
    assert_eq!(end_of(&shard, &records, child), End::Signal(atom("bye")));
    assert_eq!(shard.actors(), 0);
}

#[test]
fn a_spawn_link_in_a_turn_that_is_aborted_spawns_nothing() {
    let mut shard = shard();
    let spawner = spawn(&mut shard, "spawn_link_fail", &[]);
    let records = settle(&mut shard);
    assert!(children(&records, spawner).is_empty(), "{records:?}");
    assert_eq!(exits(&records), [spawner]);
    assert_eq!(shard.actors(), 0);
}

#[test]
fn spawn_monitor_gives_the_child_and_the_reference_of_its_monitor() {
    let mut shard = shard();
    let spawner = spawn(&mut shard, "spawn_monitor", &[atom("fail")]);
    let records = settle(&mut shard);
    let [child] = children(&records, spawner)[..] else {
        panic!("{records:?}");
    };
    let (given, message) = pair(&end_of(&shard, &records, spawner));
    let Term::Tuple(given) = &given else {
        panic!("not a pair");
    };
    let [of, reference] = given.elements() else {
        panic!("not a pair");
    };
    assert_eq!(*of, pid(child));
    assert!(matches!(reference, Term::Reference(_)), "{reference:?}");
    assert_eq!(
        message,
        tuple(vec![
            atom("DOWN"),
            reference.clone(),
            pid(child),
            atom("boom")
        ])
    );
}

#[test]
fn the_down_of_a_spawn_monitor_is_found_by_its_reference() {
    let mut shard = shard();
    let spawner = spawn(&mut shard, "spawn_monitor_ref", &[atom("fail")]);
    let records = settle(&mut shard);
    let end = end_of(&shard, &records, spawner);
    let End::Exit(Term::Tuple(message)) = &end else {
        panic!("{end:?}");
    };
    assert_eq!(message.elements()[0], atom("DOWN"));
    assert_eq!(message.elements()[3], atom("boom"));
}

#[test]
fn a_spawn_monitor_is_one_of_the_monitors_an_actor_may_hold() {
    for (limit, expected, born) in [(2, End::Normal, 2), (1, error("system_limit"), 0)] {
        let mut shard = shard_with(Config {
            max_monitors: limit,
            ..Config::default()
        });
        let spawner = spawn(&mut shard, "spawn_monitor_twice", &[]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, spawner), expected, "{limit}");
        assert_eq!(children(&records, spawner).len(), born, "{limit}");
    }
}

#[test]
fn the_spawns_with_a_bond_check_their_operands_like_spawn() {
    for function in ["op_spawn_link", "op_spawn_monitor"] {
        let good = [atom("n"), atom("idle"), list(vec![]), options()];
        let cases = [
            (0, int(1), "badarg"),
            (1, int(1), "badarg"),
            (2, atom("x"), "badarg"),
            (3, atom("x"), "badarg"),
            (0, atom("nowhere"), "undef"),
            (1, atom("nothing"), "undef"),
            (2, list(vec![int(1)]), "undef"),
        ];
        for (index, operand, reason) in cases {
            let mut shard = shard();
            let mut operands = good.clone();
            operands[index] = operand;
            let spawner = spawn(&mut shard, function, &operands);
            let records = settle(&mut shard);
            assert_eq!(
                end_of(&shard, &records, spawner),
                error(reason),
                "{function} {index}"
            );
            assert!(children(&records, spawner).is_empty());
        }
    }
}

#[test]
fn spawn_link_and_spawn_monitor_count_against_the_actors_of_the_shard() {
    for function in ["op_spawn_link", "op_spawn_monitor"] {
        let mut shard = shard_with(Config {
            max_actors: 1,
            ..Config::default()
        });
        let operands = [atom("n"), atom("idle"), list(vec![]), options()];
        let spawner = spawn(&mut shard, function, &operands);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, spawner), error("system_limit"));
    }
}

// §6: names.

#[test]
fn a_name_reaches_its_actor_until_the_actor_ends() {
    let mut shard = shard();
    let named = spawn(&mut shard, "named", &[atom("door")]);
    settle(&mut shard);
    assert_eq!(shard.whereis("door"), Some(named));
    let looks = spawn(&mut shard, "whereis", &[atom("door")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, looks), End::Exit(pid(named)));

    spawn(&mut shard, "send", &[atom("door"), atom("knock")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, named), End::Exit(atom("knock")));
    // The name went with the actor.
    assert_eq!(shard.whereis("door"), None);
    let looks = spawn(&mut shard, "whereis", &[atom("door")]);
    let sends = spawn(&mut shard, "send", &[atom("door"), atom("knock")]);
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, looks),
        End::Exit(atom("undefined"))
    );
    assert_eq!(end_of(&shard, &records, sends), error("badarg"));
}

#[test]
fn an_actor_sees_the_names_its_turn_has_changed() {
    let mut shard = shard();
    let actor = spawn(&mut shard, "view", &[atom("door")]);
    let records = settle(&mut shard);
    // It found itself by the name, could send to it, and then no more.
    assert_eq!(
        pair(&end_of(&shard, &records, actor)),
        (pid(actor), atom("undefined"))
    );
    assert_eq!(shard.whereis("door"), None);
}

#[test]
fn nobody_else_sees_a_name_before_the_commit() {
    let mut shard = slow_shard();
    let target = spawn(&mut shard, "idle", &[]);
    let actor = spawn(&mut shard, "register_slowly", &[atom("door"), pid(target)]);
    work(&mut shard, 4);
    assert_eq!(shard.whereis("door"), None);
    let looks = spawn(&mut shard, "whereis", &[atom("door")]);
    let mut records = Vec::new();
    // It looks while the turn that gives the name is still under way.
    for _ in 0..3 {
        shard.run();
        records.extend(shard.take_records());
    }
    assert_eq!(shard.whereis("door"), None);
    records.extend(settle(&mut shard));
    assert_eq!(
        end_of(&shard, &records, looks),
        End::Exit(atom("undefined"))
    );
    assert_eq!(shard.whereis("door"), Some(target));
    assert!(!exits(&records).contains(&actor));
}

#[test]
fn a_name_given_in_a_turn_that_is_aborted_is_not_given() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    spawn(&mut shard, "register_fail", &[atom("door"), pid(target)]);
    settle(&mut shard);
    assert_eq!(shard.whereis("door"), None);
    assert!(shard.register("door", target));
}

#[test]
fn an_actor_has_one_name_and_a_name_one_actor() {
    let mut shard = shard();
    let first = spawn(&mut shard, "idle", &[]);
    let second = spawn(&mut shard, "idle", &[]);
    assert!(shard.register("door", first));
    for (name, target) in [("door", second), ("window", first)] {
        let actor = spawn(&mut shard, "op_register", &[atom(name), pid(target)]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, actor), error("badarg"), "{name}");
        // From outside it is the same.
        assert!(!shard.register(name, target));
    }
    assert_eq!(shard.whereis("door"), Some(first));
    assert_eq!(shard.whereis("window"), None);
}

#[test]
fn a_name_that_was_taken_away_can_be_given_again_in_the_same_turn() {
    let mut shard = shard();
    let actor = spawn(&mut shard, "rename", &[atom("door"), atom("window")]);
    settle(&mut shard);
    assert_eq!(shard.whereis("door"), None);
    assert_eq!(shard.whereis("window"), Some(actor));
}

#[test]
fn a_child_can_be_named_in_the_turn_that_spawns_it() {
    let mut shard = shard();
    let spawner = spawn(&mut shard, "name_child", &[atom("door")]);
    let records = settle(&mut shard);
    let [child] = children(&records, spawner)[..] else {
        panic!("{records:?}");
    };
    assert_eq!(end_of(&shard, &records, spawner), End::Normal);
    // The name could be used at once, and the child had the message.
    assert_eq!(end_of(&shard, &records, child), End::Exit(atom("first")));
}

#[test]
fn any_actor_may_name_and_unname_another() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let gives = spawn(&mut shard, "op_register", &[atom("door"), pid(target)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, gives), End::Normal);
    assert_eq!(shard.whereis("door"), Some(target));
    let takes = spawn(&mut shard, "op_unregister", &[atom("door")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, takes), End::Normal);
    assert_eq!(shard.whereis("door"), None);
}

#[test]
fn the_instructions_for_names_check_their_operands() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let elsewhere = Id::new(SHARD + 1, target.serial.get()).expect("serial");
    let cases: [(&str, Vec<Term>); 9] = [
        ("op_register", vec![int(1), pid(target)]),
        ("op_register", vec![atom("undefined"), pid(target)]),
        ("op_register", vec![atom("door"), atom("target")]),
        ("op_register", vec![atom("door"), pid(nobody())]),
        ("op_register", vec![atom("door"), pid(elsewhere)]),
        ("op_unregister", vec![int(1)]),
        ("op_unregister", vec![atom("door")]),
        ("op_unregister", vec![atom("undefined")]),
        ("op_whereis", vec![int(1)]),
    ];
    for (function, operands) in cases {
        let actor = spawn(&mut shard, function, &operands);
        let records = settle(&mut shard);
        assert_eq!(
            end_of(&shard, &records, actor),
            error("badarg"),
            "{function} {operands:?}"
        );
    }
    assert_eq!(shard.whereis("door"), None);
    assert_eq!(shard.whereis("undefined"), None);
    assert!(!shard.register("undefined", target));
}

#[test]
fn a_name_that_was_taken_meanwhile_is_a_name_conflict() {
    let mut shard = slow_shard();
    let watcher = spawn(&mut shard, "trap", &[]);
    let other = spawn(&mut shard, "idle", &[]);
    let actor = spawn(
        &mut shard,
        "linked_register_slowly",
        &[atom("door"), pid(watcher)],
    );
    work(&mut shard, 6);
    // The instruction has run; somebody else gets the name first.
    assert!(shard.register("door", other));
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, actor),
        End::Other(Exit::NameConflict)
    );
    assert_eq!(shard.whereis("door"), Some(other));
    // Those who are told get the reason `name_conflict`.
    assert_eq!(
        end_of(&shard, &records, watcher),
        End::Exit(tuple(vec![atom("EXIT"), pid(actor), atom("name_conflict")]))
    );
}

#[test]
fn an_actor_that_got_a_name_or_ended_meanwhile_is_a_name_conflict() {
    // The actor to name gets another name first.
    let mut shard = slow_shard();
    let target = spawn(&mut shard, "idle", &[]);
    let actor = spawn(&mut shard, "register_slowly", &[atom("door"), pid(target)]);
    work(&mut shard, 4);
    assert!(shard.register("window", target));
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, actor),
        End::Other(Exit::NameConflict)
    );
    assert_eq!(shard.whereis("door"), None);
    assert_eq!(shard.whereis("window"), Some(target));

    // The actor to name ends first.
    let mut shard = slow_shard();
    let target = spawn(&mut shard, "idle", &[]);
    let actor = spawn(&mut shard, "register_slowly", &[atom("door"), pid(target)]);
    work(&mut shard, 4);
    shard.send(target, &atom("go")).expect("is sent");
    let records = settle(&mut shard);
    assert_eq!(exits(&records), [target, actor]);
    assert_eq!(
        end_of(&shard, &records, actor),
        End::Other(Exit::NameConflict)
    );
    assert_eq!(shard.whereis("door"), None);
}

#[test]
fn a_name_that_is_gone_at_the_commit_is_taken_away_all_the_same() {
    let mut shard = slow_shard();
    let target = spawn(&mut shard, "idle", &[]);
    assert!(shard.register("door", target));
    let actor = spawn(&mut shard, "unregister_slowly", &[atom("door")]);
    work(&mut shard, 4);
    // The name's actor ends, and another gets the name.
    shard.send(target, &atom("go")).expect("is sent");
    let mut records = Vec::new();
    while !exits(&records).contains(&target) {
        assert_eq!(shard.run(), Progress::More);
        records.extend(shard.take_records());
    }
    let other = spawn(&mut shard, "idle", &[]);
    assert!(shard.register("door", other));
    records.extend(settle(&mut shard));
    assert_eq!(end_of(&shard, &records, actor), End::Normal);
    // What is removed is the name, whoever has it then.
    assert_eq!(shard.whereis("door"), None);
    assert!(shard.register("door", other));
}

#[test]
fn the_view_shows_what_others_did_to_an_actor_whose_name_the_turn_took() {
    let mut shard = slow_shard();
    let target = spawn(&mut shard, "idle", &[]);
    assert!(shard.register("door", target));
    let actor = spawn(
        &mut shard,
        "unregister_then_register",
        &[atom("door"), atom("gate"), pid(target)],
    );
    work(&mut shard, 4);
    // The turn sees the target without its name. Meanwhile another actor
    // takes that name away too and gives the target a new one.
    let other = spawn(
        &mut shard,
        "move_name",
        &[atom("door"), atom("window"), pid(target)],
    );
    let mut records = Vec::new();
    while shard.whereis("window").is_none() {
        assert_eq!(shard.run(), Progress::More);
        records.extend(shard.take_records());
    }
    assert!(!exits(&records).contains(&actor));
    records.extend(settle(&mut shard));
    assert_eq!(end_of(&shard, &records, other), End::Normal);
    // The instruction sees the new name: an error the actor could handle,
    // and not a conflict at the commit.
    assert_eq!(end_of(&shard, &records, actor), error("badarg"));
    assert_eq!(shard.whereis("window"), Some(target));
    assert_eq!(shard.whereis("gate"), None);
}

#[test]
fn a_name_for_an_actor_the_same_turn_has_killed_is_not_given() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    settle(&mut shard);
    let actor = spawn(
        &mut shard,
        "kill_then_register",
        &[atom("door"), pid(target)],
    );
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, actor), End::Normal);
    assert_eq!(
        end_of(&shard, &records, target),
        End::Signal(atom("killed"))
    );
    assert_eq!(shard.whereis("door"), None);
}

#[test]
fn a_name_given_in_a_last_turn_goes_with_the_actor() {
    let mut shard = shard();
    let actor = spawn(&mut shard, "register_exit", &[atom("door"), atom("bye")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, actor), End::Exit(atom("bye")));
    assert_eq!(shard.whereis("door"), None);
}
