//! Exits, exit signals, links, monitors and `trap_exit` (contract 05 §4).

mod common;

use common::vm::*;
use ravm_core::interp::{Class, Process};
use ravm_core::shard::{
    Config, Exit, Priority, Progress, Record, SIGNAL_REDUCTIONS, SendError, Shard, TOLD_REDUCTIONS,
};
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

const SOURCE: &str = r"
module s abi 1
const #{}

; Monitors Pid twice and sends To the integers 1 and 2, in one turn;
; then it is as idle/0.
func busy/2 export locals 2 stack 2
    LOAD_LOCAL 0
    MONITOR
    POP
    LOAD_LOCAL 0
    MONITOR
    POP
    LOAD_LOCAL 1
    INT 1
    SEND
    LOAD_LOCAL 1
    INT 2
    SEND
    TAIL_CALL idle/0
end

; Monitors Pid, spawns an actor that waits, and returns.
func heir/1 export locals 1 stack 4
    LOAD_LOCAL 0
    MONITOR
    POP
    ATOM s
    ATOM idle
    NIL
    CONST 0
    SPAWN
    RETURN
end

; Monitors five actors and returns.
func monitors/5 export locals 5 stack 1
    LOAD_LOCAL 0
    MONITOR
    POP
    LOAD_LOCAL 1
    MONITOR
    POP
    LOAD_LOCAL 2
    MONITOR
    POP
    LOAD_LOCAL 3
    MONITOR
    POP
    LOAD_LOCAL 4
    MONITOR
    POP
    NIL
    RETURN
end

; Ends with the first message it gets as the reason.
func idle/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Waits for a message for a long time.
func timed/0 export locals 0 stack 1
    INT 100000
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Sends Pid the exit signal Reason twice.
func signal_twice/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    EXIT_SIGNAL
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    EXIT_SIGNAL
    NIL
    RETURN
end

; Traps exits, and ends with the first message it gets.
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

; Traps exits, takes one message, and ends with it when a second comes.
func trap_hold/0 export locals 1 stack 1
    ATOM true
    SET_TRAP_EXIT
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 0
    ATOM infinity
    RECEIVE @none
    POP
    LOAD_LOCAL 0
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Traps exits, and ends with {Second, First} of its first two messages.
func trap_two/0 export locals 1 stack 2
    ATOM true
    SET_TRAP_EXIT
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 0
    ATOM infinity
    RECEIVE @none
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; One instruction on its arguments, and a return.
func op_link/1 export locals 1 stack 1
    LOAD_LOCAL 0
    LINK
    NIL
    RETURN
end

func op_unlink/1 export locals 1 stack 1
    LOAD_LOCAL 0
    UNLINK
    NIL
    RETURN
end

func op_monitor/1 export locals 1 stack 1
    LOAD_LOCAL 0
    MONITOR
    RETURN
end

func op_demonitor/1 export locals 1 stack 1
    LOAD_LOCAL 0
    DEMONITOR
    NIL
    RETURN
end

func op_trap/1 export locals 1 stack 1
    LOAD_LOCAL 0
    SET_TRAP_EXIT
    NIL
    RETURN
end

func op_signal/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    EXIT_SIGNAL
    NIL
    RETURN
end

; Links with Pid and waits for a message.
func link_wait/1 export locals 1 stack 1
    LOAD_LOCAL 0
    LINK
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; The same, trapping exits.
func trap_link_wait/1 export locals 1 stack 1
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    LINK
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Links with Pid twice and ends with Reason, all in its last turn.
func link_exit/2 export locals 2 stack 1
    LOAD_LOCAL 0
    LINK
    LOAD_LOCAL 0
    LINK
    LOAD_LOCAL 1
    RAISE exit
end

; Links with Pid and returns.
func link_return/1 export locals 1 stack 1
    LOAD_LOCAL 0
    LINK
    NIL
    RETURN
end

; Links with Pid in a turn that fails with the error Reason.
func link_error/2 export locals 2 stack 1
    LOAD_LOCAL 0
    LINK
    LOAD_LOCAL 1
    RAISE error
end

; Links with Pid, commits, and fails with the error Reason.
func linked_error/2 export locals 2 stack 1
    LOAD_LOCAL 0
    LINK
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 1
    RAISE error
end

; Links with Pid, commits, and throws Value.
func linked_throw/2 export locals 2 stack 1
    LOAD_LOCAL 0
    LINK
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 1
    RAISE throw
end

; Links with Pid, commits, and never ends its next turn.
func linked_spin/1 export locals 1 stack 1
    LOAD_LOCAL 0
    LINK
    INT 0
    RECEIVE @on
    POP
on:
    JUMP @on
end

; Links with Pid, commits, unlinks, and waits.
func link_unlink_wait/1 export locals 1 stack 1
    LOAD_LOCAL 0
    LINK
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 0
    UNLINK
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Links with itself, commits, and ends with `ok`.
func link_self/0 export locals 0 stack 1
    SELF
    LINK
    INT 0
    RECEIVE @on
    POP
on:
    ATOM ok
    RAISE exit
end

; Sends itself the exit signal Reason, commits, and ends with `survived`.
func signal_self/1 export locals 1 stack 2
    SELF
    LOAD_LOCAL 0
    EXIT_SIGNAL
    INT 0
    RECEIVE @on
    RAISE exit
on:
    ATOM survived
    RAISE exit
end

; Tells Collector `sent`, sends itself the exit signal Reason and tells
; Collector `after`, in one turn; then ends with `survived`.
func signal_self_between/2 export locals 2 stack 2
    LOAD_LOCAL 1
    ATOM sent
    SEND
    SELF
    LOAD_LOCAL 0
    EXIT_SIGNAL
    LOAD_LOCAL 1
    ATOM after
    SEND
    INT 0
    RECEIVE @on
    RAISE exit
on:
    ATOM survived
    RAISE exit
end

; Begins to trap exits and sends itself the exit signal Reason in one turn.
func trap_signal_self/1 export locals 1 stack 2
    ATOM true
    SET_TRAP_EXIT
    SELF
    LOAD_LOCAL 0
    EXIT_SIGNAL
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Sends itself the exit signal Reason in its last turn.
func signal_self_last/1 export locals 1 stack 2
    SELF
    LOAD_LOCAL 0
    EXIT_SIGNAL
    ATOM done
    RAISE exit
end

; Sends Pid the exit signal Reason and then the message `after`.
func signal_then_send/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    EXIT_SIGNAL
    LOAD_LOCAL 0
    ATOM after
    SEND
    NIL
    RETURN
end

; Links with Pid and commits; then, in one turn, sends Pid the exit signal
; `boom` and tells Collector `sent`; then waits.
func kill_partner/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LINK
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 0
    ATOM boom
    EXIT_SIGNAL
    LOAD_LOCAL 1
    ATOM sent
    SEND
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Never ends its first turn.
func spin/0 export locals 0 stack 1
on:
    JUMP @on
end

; Tells Collector `early`, then never ends that turn.
func send_spin/1 export locals 1 stack 2
    LOAD_LOCAL 0
    ATOM early
    SEND
on:
    JUMP @on
end

; Begins to trap exits, then never ends that turn.
func trap_spin/0 export locals 0 stack 1
    ATOM true
    SET_TRAP_EXIT
on:
    JUMP @on
end

; Traps exits and commits; then stops trapping and never ends that turn.
func untrap_spin/0 export locals 0 stack 1
    ATOM true
    SET_TRAP_EXIT
    INT 0
    RECEIVE @on
    POP
on:
    ATOM false
    SET_TRAP_EXIT
spin:
    JUMP @spin
end

; Monitors Pid and ends with {Ref, Message} for its first message.
func monitor/1 export locals 2 stack 2
    LOAD_LOCAL 0
    MONITOR
    STORE_LOCAL 1
    LOAD_LOCAL 1
    ATOM infinity
    RECEIVE @none
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Monitors Pid, takes one message, and ends with {Ref, Message} when a
; second comes.
func monitor_hold/1 export locals 3 stack 2
    LOAD_LOCAL 0
    MONITOR
    STORE_LOCAL 1
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 2
    ATOM infinity
    RECEIVE @none
    POP
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Monitors Pid twice and ends with {Ref1, Ref2, Message1, Message2}.
func monitor_twice/1 export locals 5 stack 4
    LOAD_LOCAL 0
    MONITOR
    STORE_LOCAL 1
    LOAD_LOCAL 0
    MONITOR
    STORE_LOCAL 2
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 3
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 4
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    LOAD_LOCAL 4
    MAKE_TUPLE 4
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Monitors Pid N times in one turn, then N times more in a second.
func monitor_many/2 export locals 3 stack 2
    INT 0
    STORE_LOCAL 2
again:
    LOAD_LOCAL 1
    STORE_LOCAL 2
loop:
    LOAD_LOCAL 2
    INT 0
    EQ
    JUMP_IF_TRUE @turn
    LOAD_LOCAL 0
    MONITOR
    POP
    LOAD_LOCAL 2
    INT 1
    SUB
    STORE_LOCAL 2
    JUMP @loop
turn:
    INT 0
    RECEIVE @second
    RAISE exit
second:
    LOAD_LOCAL 1
    STORE_LOCAL 2
last:
    LOAD_LOCAL 2
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    MONITOR
    POP
    LOAD_LOCAL 2
    INT 1
    SUB
    STORE_LOCAL 2
    JUMP @last
done:
    NIL
    RETURN
end

; Monitors Pid, sends itself a message, and returns.
func monitor_send_self/1 export locals 1 stack 2
    LOAD_LOCAL 0
    MONITOR
    POP
    SELF
    ATOM later
    SEND
    NIL
    RETURN
end

; Monitors Pid and takes the message with the monitor's reference.
func monitor_ref/1 export locals 2 stack 2
    LOAD_LOCAL 0
    MONITOR
    ATOM infinity
    RECEIVE_REF @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Monitors Pid, commits, removes the monitor, and waits.
func demonitor/1 export locals 2 stack 2
    LOAD_LOCAL 0
    MONITOR
    STORE_LOCAL 1
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 1
    DEMONITOR
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Monitors Pid, waits for the message with Go, removes the monitor, and
; ends with what is in its mailbox then.
func demonitor_late/2 export locals 3 stack 2
    LOAD_LOCAL 0
    MONITOR
    STORE_LOCAL 2
    LOAD_LOCAL 1
    ATOM infinity
    RECEIVE_REF @none
    POP
    LOAD_LOCAL 2
    DEMONITOR
    INT 0
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Traps exits; then, in one turn, sends Pid the exit signal Reason and
; links with Pid; and ends with the first message it gets.
func signal_then_link/2 export locals 2 stack 2
    ATOM true
    SET_TRAP_EXIT
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    EXIT_SIGNAL
    LOAD_LOCAL 0
    LINK
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Traps exits, links with Pid, and ends with the first message it gets
; within 50 milliseconds, or with `none`.
func trap_link_timed/1 export locals 1 stack 1
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    LINK
    INT 50
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; In one turn, sends Pid the exit signal `boom` and To the message `after`.
func signal_then_tell/2 export locals 2 stack 2
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 0
    ATOM boom
    EXIT_SIGNAL
    LOAD_LOCAL 1
    ATOM after
    SEND
    NIL
    RETURN
end

; In one turn, sends Pid the exit signal `boom`, monitors Nobody and sends
; itself `after`; and ends with the second message it then gets.
func signal_monitor_tell_self/2 export locals 2 stack 2
    INT 0
    RECEIVE @on
    POP
on:
    LOAD_LOCAL 0
    ATOM boom
    EXIT_SIGNAL
    LOAD_LOCAL 1
    MONITOR
    POP
    SELF
    ATOM after
    SEND
    ATOM infinity
    RECEIVE @none
    POP
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Links with Parent, spawns the next of N more like itself, and waits.
func chain/2 export locals 2 stack 5
    LOAD_LOCAL 0
    LINK
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @wait
    ATOM s
    ATOM chain
    SELF
    LOAD_LOCAL 1
    INT 1
    SUB
    NIL
    CONS
    CONS
    CONST 0
    SPAWN
    POP
wait:
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end
";

fn shard_with(config: Config) -> Shard {
    let Vm { atoms, release } = vm(&[SOURCE]);
    Shard::new(SHARD, config, atoms, release)
}

fn shard() -> Shard {
    shard_with(Config::default())
}

fn spawn(shard: &mut Shard, function: &str, arguments: &[Term]) -> Id {
    let module = shard.atoms().lookup("s").expect("module atom");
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

/// Runs shard slices until `pid` has ended.
fn run_until(shard: &mut Shard, pid: Id) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..1_000_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        if ended(shard, &records, pid).is_some() {
            return records;
        }
        assert_eq!(progress, Progress::More, "{pid:?} does not end");
    }
    panic!("still running");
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

/// How `pid` ended, if it has.
fn ended(shard: &Shard, records: &[Record], pid: Id) -> Option<End> {
    records.iter().find_map(|record| match record {
        Record::Exited {
            pid: exited,
            exit,
            remains,
        } if *exited == pid => Some(end(shard, exit, remains)),
        _ => None,
    })
}

fn end_of(shard: &Shard, records: &[Record], pid: Id) -> End {
    ended(shard, records, pid).unwrap_or_else(|| panic!("{pid:?} did not exit"))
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

/// A Pid of this shard that names no actor.
fn nobody() -> Id {
    Id::new(SHARD, 900_000).expect("serial")
}

/// The reference and the message of an actor that ended with the pair.
fn pair(end: End) -> (Term, Term) {
    let End::Exit(Term::Tuple(pair)) = &end else {
        panic!("{end:?}");
    };
    let [reference, message] = pair.elements() else {
        panic!("{end:?}");
    };
    (reference.clone(), message.clone())
}

/// The elements of the tuple an actor ended with.
fn elements(end: End) -> Vec<Term> {
    let End::Exit(Term::Tuple(tuple)) = &end else {
        panic!("{end:?}");
    };
    tuple.elements().to_vec()
}

fn down(reference: Term, target: Id, reason: Term) -> Term {
    tuple(vec![atom("DOWN"), reference, pid(target), reason])
}

// §4.1 and §4.2: what an exit does to the actors linked with it.

#[test]
fn a_linked_actor_ends_with_its_partner_unless_it_traps_exits() {
    let mut shard = shard();
    let plain = spawn(&mut shard, "idle", &[]);
    let trapping = spawn(&mut shard, "trap", &[]);
    settle(&mut shard);
    let first = spawn(&mut shard, "link_exit", &[pid(plain), atom("boom")]);
    let second = spawn(&mut shard, "link_exit", &[pid(trapping), atom("boom")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, first), End::Exit(atom("boom")));
    assert_eq!(end_of(&shard, &records, plain), signalled("boom"));
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(exit_message(second, atom("boom")))
    );
    assert_eq!(shard.actors(), 0);
}

#[test]
fn a_normal_exit_ends_no_partner_and_is_told_to_one_that_traps() {
    let mut shard = shard();
    let plain = spawn(&mut shard, "idle", &[]);
    let trapping = spawn(&mut shard, "trap", &[]);
    settle(&mut shard);
    spawn(&mut shard, "link_return", &[pid(plain)]);
    let second = spawn(&mut shard, "link_return", &[pid(trapping)]);
    let third = spawn(&mut shard, "link_exit", &[pid(plain), atom("normal")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, third), End::Exit(atom("normal")));
    assert_eq!(ended(&shard, &records, plain), None);
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(exit_message(second, atom("normal")))
    );
    assert_eq!(shard.actors(), 1);
}

#[test]
fn over_a_link_kill_is_a_reason_like_another() {
    let mut shard = shard();
    let plain = spawn(&mut shard, "idle", &[]);
    let trapping = spawn(&mut shard, "trap", &[]);
    settle(&mut shard);
    spawn(&mut shard, "link_exit", &[pid(plain), atom("kill")]);
    let second = spawn(&mut shard, "link_exit", &[pid(trapping), atom("kill")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, plain), signalled("kill"));
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(exit_message(second, atom("kill")))
    );
}

#[test]
fn the_reason_is_any_term() {
    let reason = tuple(vec![
        atom("shutdown"),
        list(vec![int(1), binary(b"why")]),
        float(1.5),
    ]);
    let mut shard = shard();
    let plain = spawn(&mut shard, "idle", &[]);
    let trapping = spawn(&mut shard, "trap", &[]);
    settle(&mut shard);
    spawn(&mut shard, "link_exit", &[pid(plain), reason.clone()]);
    let second = spawn(&mut shard, "link_exit", &[pid(trapping), reason.clone()]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, plain), End::Signal(reason.clone()));
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(exit_message(second, reason))
    );
}

#[test]
fn links_are_told_of_an_exit_whose_last_turn_was_aborted() {
    // §1.3 and §1.4: the reasons of exits that nothing catches.
    for (function, argument, expected) in [
        ("linked_error", atom("bad"), atom("bad")),
        ("linked_throw", int(7), tuple(vec![atom("nocatch"), int(7)])),
        ("linked_spin", atom("unused"), atom("turn_limit")),
    ] {
        let mut shard = shard_with(Config {
            max_turn_reductions: 5_000,
            ..Config::default()
        });
        let trapping = spawn(&mut shard, "trap", &[]);
        settle(&mut shard);
        let arguments = if function == "linked_spin" {
            vec![pid(trapping)]
        } else {
            vec![pid(trapping), argument]
        };
        let failing = spawn(&mut shard, function, &arguments);
        let records = settle(&mut shard);
        assert_eq!(
            end_of(&shard, &records, trapping),
            End::Exit(exit_message(failing, expected)),
            "{function}"
        );
    }
}

#[test]
fn a_link_made_in_a_turn_that_is_aborted_does_not_exist() {
    let mut shard = shard();
    let plain = spawn(&mut shard, "idle", &[]);
    settle(&mut shard);
    let failing = spawn(&mut shard, "link_error", &[pid(plain), atom("bad")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, failing), End::Error(atom("bad")));
    assert_eq!(ended(&shard, &records, plain), None);
    assert_eq!(shard.actors(), 1);
}

#[test]
fn each_monitor_an_exit_undoes_is_a_piece_of_its_own() {
    // An actor that monitors five others ends. Nobody is told of it: the
    // five are only made to forget the monitors, each for what a piece
    // costs. A shard slice of one reduction does one of them.
    let mut shard = shard_with(Config {
        shard_slice: 1,
        ..Config::default()
    });
    let targets: Vec<Term> = (0..5)
        .map(|_| pid(spawn(&mut shard, "idle", &[])))
        .collect();
    settle(&mut shard);
    let ending = spawn(&mut shard, "monitors", &targets);
    let (records, unsettled) = settle_in_pieces(&mut shard);
    assert_eq!(end_of(&shard, &records, ending), End::Normal);
    assert!(unsettled >= 5, "{unsettled}");
}

#[test]
fn what_happened_before_a_last_turn_is_told_while_it_commits() {
    let mut shard = shard_with(Config {
        shard_slice: 1,
        ..Config::default()
    });
    // An actor ends, and nobody takes the record of it.
    let first = spawn(&mut shard, "idle", &[]);
    settle(&mut shard);
    shard.send(first, &int(1)).expect("sent");
    while shard.run() != Progress::Idle {}
    // The last turn of another is stopped in its commit, which a shard
    // slice of one reduction does at the first monitor on nobody.
    let nobody: Vec<Term> = (0..5).map(|_| pid(nobody())).collect();
    let last = spawn(&mut shard, "monitors", &nobody);
    while shard.is_settled() {
        assert_eq!(shard.run(), Progress::More);
    }
    // What stands before its exit is given, and nothing of the exit.
    let records = shard.take_records();
    assert_eq!(ended(&shard, &records, first), Some(End::Exit(int(1))));
    assert_eq!(ended(&shard, &records, last), None);
    assert!(shard.take_records().is_empty());
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, last), End::Normal);
}

#[test]
fn a_child_that_a_commit_has_still_to_make_is_counted_with_it() {
    // The commit is stopped at its monitor on nobody, with the child of
    // its spawn still to make: the shard agrees with itself there, and
    // holds no more when the child is there.
    let mut shard = shard_with(Config {
        shard_slice: 1,
        ..Config::default()
    });
    let heir = spawn(&mut shard, "heir", &[pid(nobody())]);
    while shard.is_settled() {
        assert_eq!(shard.run(), Progress::More);
    }
    assert_eq!(shard.actors(), 1);
    assert_eq!(shard.check(), Ok(()));
    let held = shard.memory();
    let (records, _) = settle_in_pieces(&mut shard);
    assert_eq!(end_of(&shard, &records, heir), End::Normal);
    assert_eq!(shard.actors(), 1);
    assert!(shard.memory() < held, "{held:?} {:?}", shard.memory());
}

#[test]
fn a_message_from_outside_fits_beside_what_a_commit_still_puts_there() {
    // A turn that monitors nobody twice and sends another actor two
    // messages. A shard slice of one reduction stops its commit after
    // the first monitor: the `'DOWN'` of that one is the next signal,
    // and the second monitor and the two messages are still to come.
    let stopped = |messages: usize, bytes: usize| {
        let mut shard = shard_with(Config {
            shard_slice: 1,
            max_mailbox_messages: messages,
            max_mailbox_bytes: bytes,
            ..Config::default()
        });
        let taker = spawn(&mut shard, "idle", &[]);
        let other = spawn(&mut shard, "idle", &[]);
        settle(&mut shard);
        let busy = spawn(&mut shard, "busy", &[pid(nobody()), pid(taker)]);
        while shard.is_settled() {
            assert_eq!(shard.run(), Progress::More);
        }
        assert_eq!(
            (shard.mailbox(busy), shard.mailbox(taker)),
            (Some(0), Some(0))
        );
        (shard, busy, taker, other)
    };
    let full = Err(SendError::MailboxFull);
    let bytes = Config::default().max_mailbox_bytes;
    // The two messages have their places in the mailbox they go to, and
    // the two `'DOWN'`s theirs in the mailbox of the actor that commits.
    for which in [0, 1] {
        let (mut shard, busy, taker, other) = stopped(3, bytes);
        let to = [busy, taker][which];
        assert_eq!(shard.send(to, &int(9)), Ok(()));
        assert_eq!(shard.send(to, &int(9)), full);
        assert_eq!(shard.send(other, &int(9)), Ok(()));
        let records = settle(&mut shard);
        // What came from outside was there first.
        assert_eq!(end_of(&shard, &records, to), End::Exit(int(9)));
        let (mut shard, busy, taker, other) = stopped(2, bytes);
        let to = [busy, taker][which];
        assert_eq!(shard.send(to, &int(9)), full);
        assert_eq!(shard.send(other, &int(9)), Ok(()));
        assert_eq!(shard.send(other, &int(9)), Ok(()));
        assert_eq!(shard.send(other, &int(9)), full);
    }
    // No other mailbox has less room for them: one takes a message that
    // fills it to the byte.
    let size = |message: &Term| {
        ravm_format::rtf::encode_document(message, ravm_format::rtf::Context::Storage, usize::MAX)
            .expect("a document")
            .len()
            - 1
    };
    let large = binary(&[7; 900]);
    let (mut shard, _, _, other) = stopped(3, size(&large));
    assert_eq!(shard.send(other, &large), Ok(()));
}

#[test]
fn a_reason_is_too_large_by_what_it_encodes_to_however_it_was_made() {
    // `{nocatch, Thrown}`, as the reason of an exit and made of what
    // was thrown.
    let thrown = binary(&[7; 100]);
    let reason = tuple(vec![atom("nocatch"), thrown.clone()]);
    // The least `max_message_bytes` under which the one that is linked
    // is told the reason itself.
    let least = |function: &str, value: &Term| {
        (1..400usize)
            .find(|limit| {
                let mut shard = shard_with(Config {
                    max_message_bytes: *limit,
                    ..Config::default()
                });
                let trapping = spawn(&mut shard, "trap", &[]);
                settle(&mut shard);
                let ending = spawn(&mut shard, function, &[pid(trapping), value.clone()]);
                let records = settle(&mut shard);
                end_of(&shard, &records, trapping)
                    == End::Exit(exit_message(ending, reason.clone()))
            })
            .expect("it fits")
    };
    let size =
        ravm_format::rtf::encode_document(&reason, ravm_format::rtf::Context::Storage, usize::MAX)
            .expect("a document")
            .len()
            - 1;
    assert_eq!(least("link_exit", &reason), size);
    assert_eq!(least("linked_throw", &thrown), size);
}

#[test]
fn a_reason_that_is_too_large_is_replaced_for_those_who_are_told() {
    let mut shard = shard_with(Config {
        max_message_bytes: 64,
        ..Config::default()
    });
    let trapping = spawn(&mut shard, "trap", &[]);
    let plain = spawn(&mut shard, "idle", &[]);
    let watcher = spawn(&mut shard, "monitor", &[pid(plain)]);
    settle(&mut shard);
    let large = binary(&[7; 200]);
    let first = spawn(&mut shard, "link_exit", &[pid(trapping), large.clone()]);
    spawn(&mut shard, "link_exit", &[pid(plain), large.clone()]);
    let records = settle(&mut shard);
    // The actor itself ended with the reason it gave.
    assert_eq!(end_of(&shard, &records, first), End::Exit(large));
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(exit_message(first, atom("too_large")))
    );
    // Whether the signal ends its receiver is decided on what replaced it,
    // and that is the reason the receiver ends with.
    assert_eq!(end_of(&shard, &records, plain), signalled("too_large"));
    let (reference, message) = pair(end_of(&shard, &records, watcher));
    assert_eq!(message, down(reference, plain, atom("too_large")));
}

#[test]
fn an_exit_goes_through_a_chain_of_links_of_any_length() {
    let mut shard = shard_with(Config {
        max_actors: 30_000,
        ..Config::default()
    });
    let root = spawn(&mut shard, "idle", &[]);
    spawn(&mut shard, "chain", &[pid(root), int(20_000)]);
    settle(&mut shard);
    assert_eq!(shard.actors(), 20_002);
    assert_eq!(shard.send(root, &atom("boom")), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, root), End::Exit(atom("boom")));
    assert_eq!(shard.actors(), 0);
    // One after another, each with the reason of the one before.
    let exits = exits(&records);
    assert_eq!(exits.len(), 20_002);
    assert_eq!(end_of(&shard, &records, exits[20_001]), signalled("boom"));
}

// §4.3: EXIT_SIGNAL.

#[test]
fn an_exit_signal_ends_its_target_or_becomes_a_message() {
    for (reason, plain_end, trapping_end) in [
        ("normal", None, Some("normal")),
        ("boom", Some("boom"), Some("boom")),
        ("kill", Some("killed"), None),
    ] {
        let mut shard = shard();
        let plain = spawn(&mut shard, "idle", &[]);
        let trapping = spawn(&mut shard, "trap", &[]);
        settle(&mut shard);
        let first = spawn(&mut shard, "op_signal", &[pid(plain), atom(reason)]);
        let second = spawn(&mut shard, "op_signal", &[pid(trapping), atom(reason)]);
        let records = settle(&mut shard);
        // The sender does not exit by it.
        assert_eq!(end_of(&shard, &records, first), End::Normal);
        assert_eq!(
            ended(&shard, &records, plain),
            plain_end.map(signalled),
            "{reason}"
        );
        let expected = match trapping_end {
            Some(reason) => End::Exit(exit_message(second, atom(reason))),
            // `kill` cannot be trapped.
            None => signalled("killed"),
        };
        assert_eq!(end_of(&shard, &records, trapping), expected, "{reason}");
    }
}

#[test]
fn a_kill_does_not_go_on_as_a_kill() {
    // The actor linked with the one that is killed sees `killed`, which it
    // can trap.
    let mut shard = shard();
    let trapping = spawn(&mut shard, "trap", &[]);
    let victim = spawn(&mut shard, "trap_link_wait", &[pid(trapping)]);
    settle(&mut shard);
    spawn(&mut shard, "op_signal", &[pid(victim), atom("kill")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, victim), signalled("killed"));
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(exit_message(victim, atom("killed")))
    );
}

#[test]
fn an_exit_signal_to_nobody_does_nothing_and_checks_its_operands() {
    let mut shard = shard_with(Config {
        max_message_bytes: 64,
        ..Config::default()
    });
    let plain = spawn(&mut shard, "idle", &[]);
    settle(&mut shard);
    let to_nobody = spawn(&mut shard, "op_signal", &[pid(nobody()), atom("boom")]);
    let to_a_name = spawn(&mut shard, "op_signal", &[atom("idle"), atom("boom")]);
    let to_a_number = spawn(&mut shard, "op_signal", &[int(1), atom("boom")]);
    let too_large = spawn(&mut shard, "op_signal", &[pid(plain), binary(&[0; 200])]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, to_nobody), End::Normal);
    let error = |reason| End::Error(atom(reason));
    assert_eq!(end_of(&shard, &records, to_a_name), error("badarg"));
    assert_eq!(end_of(&shard, &records, to_a_number), error("badarg"));
    assert_eq!(end_of(&shard, &records, too_large), error("system_limit"));
    assert_eq!(ended(&shard, &records, plain), None);
}

#[test]
fn the_reason_of_an_exit_signal_counts_for_what_a_turn_may_send() {
    // The atom `boom` encodes to six bytes.
    for (limit, expected) in [(12, End::Normal), (11, End::Error(atom("system_limit")))] {
        let mut shard = shard_with(Config {
            max_turn_message_bytes: limit,
            ..Config::default()
        });
        let sender = spawn(&mut shard, "signal_twice", &[pid(nobody()), atom("boom")]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, sender), expected, "{limit}");
    }
}

#[test]
fn an_exit_signal_takes_its_place_among_the_effects_of_its_turn() {
    // The signal became a message before the message sent after it: the
    // collector ends with {Second, First}.
    let mut shard = shard();
    let trapping = spawn(&mut shard, "trap_two", &[]);
    settle(&mut shard);
    let sender = spawn(
        &mut shard,
        "signal_then_send",
        &[pid(trapping), atom("boom")],
    );
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(tuple(vec![
            atom("after"),
            exit_message(sender, atom("boom"))
        ]))
    );
    // A target the signal ends is gone before the message.
    let mut shard = self::shard();
    let plain = spawn(&mut shard, "idle", &[]);
    settle(&mut shard);
    spawn(&mut shard, "signal_then_send", &[pid(plain), atom("boom")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, plain), signalled("boom"));
}

// §4.4: links.

#[test]
fn a_link_with_nobody_is_an_exit_signal_with_noproc() {
    let mut shard = shard();
    let plain = spawn(&mut shard, "link_wait", &[pid(nobody())]);
    let trapping = spawn(&mut shard, "trap_link_wait", &[pid(nobody())]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, plain), signalled("noproc"));
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(exit_message(nobody(), atom("noproc")))
    );
}

#[test]
fn there_is_one_link_between_two_actors() {
    // Linked twice, the partner is told once.
    let mut shard = shard();
    let trapping = spawn(&mut shard, "trap_hold", &[]);
    settle(&mut shard);
    let exiting = spawn(&mut shard, "link_exit", &[pid(trapping), atom("boom")]);
    settle(&mut shard);
    assert_eq!(shard.mailbox(trapping), Some(0));
    assert_eq!(shard.send(trapping, &atom("go")), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, trapping),
        End::Exit(exit_message(exiting, atom("boom")))
    );
}

#[test]
fn a_link_joins_both_actors() {
    // The one that was linked to ends; the one that linked is told.
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let linker = spawn(&mut shard, "link_wait", &[pid(target)]);
    settle(&mut shard);
    assert_eq!(shard.send(target, &atom("boom")), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, target), End::Exit(atom("boom")));
    assert_eq!(end_of(&shard, &records, linker), signalled("boom"));
}

#[test]
fn a_link_that_is_removed_tells_nobody() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let unlinked = spawn(&mut shard, "link_unlink_wait", &[pid(target)]);
    settle(&mut shard);
    assert_eq!(shard.send(target, &atom("boom")), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, target), End::Exit(atom("boom")));
    assert_eq!(ended(&shard, &records, unlinked), None);
    // And the other way round: the one that unlinked ends first.
    let target = spawn(&mut shard, "idle", &[]);
    let unlinked = spawn(&mut shard, "link_unlink_wait", &[pid(target)]);
    settle(&mut shard);
    assert_eq!(shard.send(unlinked, &atom("bye")), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, unlinked), End::Exit(atom("bye")));
    assert_eq!(ended(&shard, &records, target), None);
    assert_eq!(shard.actors(), 2);
}

#[test]
fn link_and_unlink_with_oneself_or_without_a_link_do_nothing() {
    let mut shard = shard();
    let own = spawn(&mut shard, "link_self", &[]);
    let plain = spawn(&mut shard, "idle", &[]);
    let unlinks = spawn(&mut shard, "op_unlink", &[pid(plain)]);
    let unlinks_nobody = spawn(&mut shard, "op_unlink", &[pid(nobody())]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, own), End::Exit(atom("ok")));
    assert_eq!(end_of(&shard, &records, unlinks), End::Normal);
    assert_eq!(end_of(&shard, &records, unlinks_nobody), End::Normal);
    assert_eq!(ended(&shard, &records, plain), None);
}

#[test]
fn the_instructions_check_their_operands() {
    let mut shard = shard();
    for (function, argument) in [
        ("op_link", int(1)),
        ("op_link", atom("idle")),
        ("op_unlink", Term::Nil),
        ("op_monitor", Term::Reference(nobody())),
        ("op_demonitor", pid(nobody())),
        ("op_demonitor", int(3)),
        ("op_trap", atom("yes")),
        ("op_trap", int(1)),
    ] {
        let actor = spawn(&mut shard, function, core::slice::from_ref(&argument));
        let records = settle(&mut shard);
        assert_eq!(
            end_of(&shard, &records, actor),
            End::Error(atom("badarg")),
            "{function} {argument:?}"
        );
    }
    // A reference that is no monitor of the actor's is not an error.
    let actor = spawn(&mut shard, "op_demonitor", &[Term::Reference(nobody())]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, actor), End::Normal);
}

// §4.5: monitors.

#[test]
fn a_monitor_gets_one_down_with_the_reason() {
    for (reason, expected) in [("boom", "boom"), ("normal", "normal")] {
        let mut shard = shard();
        let target = spawn(&mut shard, "idle", &[]);
        let watcher = spawn(&mut shard, "monitor_hold", &[pid(target)]);
        settle(&mut shard);
        assert_eq!(shard.send(target, &atom(reason)), Ok(()));
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, target), End::Exit(atom(reason)));
        // The watcher lives on: a monitor ends nobody. It has taken its
        // one message.
        assert_eq!(shard.mailbox(watcher), Some(0));
        assert_eq!(shard.send(watcher, &atom("go")), Ok(()));
        let records = settle(&mut shard);
        let (reference, message) = pair(end_of(&shard, &records, watcher));
        assert!(matches!(reference, Term::Reference(_)));
        assert_eq!(message, down(reference, target, atom(expected)));
    }
}

#[test]
fn several_monitors_on_one_actor_each_get_their_down() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let watcher = spawn(&mut shard, "monitor_twice", &[pid(target)]);
    settle(&mut shard);
    spawn(&mut shard, "op_signal", &[pid(target), atom("boom")]);
    let records = settle(&mut shard);
    let all = elements(end_of(&shard, &records, watcher));
    let [first, second, one, other] = all.as_slice() else {
        panic!("not four");
    };
    assert_ne!(first, second);
    // In the order in which the monitors were made.
    assert_eq!(*one, down(first.clone(), target, atom("boom")));
    assert_eq!(*other, down(second.clone(), target, atom("boom")));
}

#[test]
fn a_monitor_on_nobody_gets_its_down_at_once() {
    let mut shard = shard();
    let watcher = spawn(&mut shard, "monitor", &[pid(nobody())]);
    let records = settle(&mut shard);
    let (reference, message) = pair(end_of(&shard, &records, watcher));
    assert_eq!(message, down(reference, nobody(), atom("noproc")));
}

#[test]
fn an_actor_holds_only_so_many_monitors() {
    // Those of earlier turns count with those of the turn.
    for (limit, expected) in [(6, End::Normal), (5, End::Error(atom("system_limit")))] {
        let mut shard = shard_with(Config {
            max_monitors: limit,
            ..Config::default()
        });
        let target = spawn(&mut shard, "idle", &[]);
        let watcher = spawn(&mut shard, "monitor_many", &[pid(target), int(3)]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, watcher), expected, "{limit}");
    }
}

#[test]
fn the_down_of_a_monitor_on_nobody_counts_for_what_the_turn_sends_itself() {
    for (limit, expected) in [(2, End::Normal), (1, End::Other(Exit::MailboxFull))] {
        let mut shard = shard_with(Config {
            max_mailbox_messages: limit,
            ..Config::default()
        });
        let target = spawn(&mut shard, "idle", &[]);
        let alive = spawn(&mut shard, "monitor_send_self", &[pid(target)]);
        let actor = spawn(&mut shard, "monitor_send_self", &[pid(nobody())]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, actor), expected, "{limit}");
        // A monitor on an actor that is alive puts nothing there.
        assert_eq!(end_of(&shard, &records, alive), End::Normal);
    }
}

#[test]
fn a_down_is_found_by_its_reference() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let watcher = spawn(&mut shard, "monitor_ref", &[pid(target)]);
    settle(&mut shard);
    assert_eq!(shard.send(watcher, &atom("other")), Ok(()));
    assert_eq!(shard.send(target, &atom("boom")), Ok(()));
    let records = settle(&mut shard);
    let message = elements(end_of(&shard, &records, watcher));
    assert_eq!(message[2..], [pid(target), atom("boom")]);
    assert_eq!(message[0], atom("DOWN"));
}

#[test]
fn a_monitor_that_is_removed_gets_nothing() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let watcher = spawn(&mut shard, "demonitor", &[pid(target)]);
    settle(&mut shard);
    assert_eq!(shard.send(target, &atom("boom")), Ok(()));
    settle(&mut shard);
    assert_eq!(shard.mailbox(watcher), Some(0));
    assert_eq!(shard.send(watcher, &atom("go")), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, watcher), End::Exit(atom("go")));
}

#[test]
fn removing_a_monitor_leaves_a_down_that_has_arrived() {
    let go = Term::Reference(Id::new(9, 5).expect("serial"));
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let watcher = spawn(&mut shard, "demonitor_late", &[pid(target), go.clone()]);
    settle(&mut shard);
    assert_eq!(shard.send(target, &atom("boom")), Ok(()));
    settle(&mut shard);
    assert_eq!(shard.mailbox(watcher), Some(1));
    assert_eq!(shard.send(watcher, &tuple(vec![atom("go"), go])), Ok(()));
    let records = settle(&mut shard);
    let message = elements(end_of(&shard, &records, watcher));
    assert_eq!(message[0], atom("DOWN"));
}

#[test]
fn the_monitors_an_actor_held_end_with_it() {
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let watcher = spawn(&mut shard, "monitor", &[pid(target)]);
    settle(&mut shard);
    // The watcher ends first, by a message; then its target.
    assert_eq!(shard.send(watcher, &atom("stop")), Ok(()));
    settle(&mut shard);
    assert_eq!(shard.send(target, &atom("boom")), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, target), End::Exit(atom("boom")));
    assert_eq!(shard.actors(), 0);
}

#[test]
fn a_monitor_made_in_a_last_turn_tells_nobody() {
    // `op_monitor` returns at once: its monitor ends with it.
    let mut shard = shard();
    let target = spawn(&mut shard, "idle", &[]);
    let watcher = spawn(&mut shard, "op_monitor", &[pid(target)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, watcher), End::Normal);
    assert_eq!(shard.send(target, &atom("boom")), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, target), End::Exit(atom("boom")));
}

// §4.6: trap_exit.

#[test]
fn a_signal_is_handled_with_the_trap_exit_of_the_last_commit() {
    let config = Config {
        shard_slice: 500,
        ..Config::default()
    };
    // It began to trap exits in a turn that has not committed: it does not.
    let mut shard = shard_with(config);
    let target = spawn(&mut shard, "trap_spin", &[]);
    assert_eq!(shard.run(), Progress::More);
    spawn(&mut shard, "op_signal", &[pid(target), atom("boom")]);
    let records = run_until(&mut shard, target);
    assert_eq!(end_of(&shard, &records, target), signalled("boom"));
    // It stopped in a turn that has not committed: it still traps.
    let mut shard = shard_with(config);
    let target = spawn(&mut shard, "untrap_spin", &[]);
    assert_eq!(shard.run(), Progress::More);
    let sender = spawn(&mut shard, "op_signal", &[pid(target), atom("boom")]);
    let records = run_until(&mut shard, sender);
    assert_eq!(ended(&shard, &records, target), None);
    assert_eq!(shard.mailbox(target), Some(1));
}

#[test]
fn a_signal_that_becomes_a_message_is_never_refused_and_counts() {
    // Contract 05 §3.5: the mailbox takes one message.
    let mut shard = shard_with(Config {
        shard_slice: 500,
        max_mailbox_messages: 1,
        ..Config::default()
    });
    let target = spawn(&mut shard, "untrap_spin", &[]);
    assert_eq!(shard.run(), Progress::More);
    for _ in 0..3 {
        let sender = spawn(&mut shard, "op_signal", &[pid(target), atom("boom")]);
        run_until(&mut shard, sender);
    }
    assert_eq!(shard.mailbox(target), Some(3));
    assert_eq!(shard.send(target, &int(1)), Err(SendError::MailboxFull));
}

// §4.7: signals and actors in the middle of a turn.

#[test]
fn a_signal_that_ends_an_actor_aborts_the_turn_it_is_in() {
    let mut shard = shard_with(Config {
        shard_slice: 500,
        ..Config::default()
    });
    let collector = spawn(&mut shard, "idle", &[]);
    let target = spawn(&mut shard, "send_spin", &[pid(collector)]);
    assert_eq!(shard.run(), Progress::More);
    spawn(&mut shard, "op_signal", &[pid(target), atom("boom")]);
    let mut records = run_until(&mut shard, target);
    assert_eq!(end_of(&shard, &records, target), signalled("boom"));
    // What the turn sent was never sent, and nothing runs any more.
    records.extend(settle(&mut shard));
    assert_eq!(ended(&shard, &records, collector), None);
    assert_eq!(shard.mailbox(collector), Some(0));
    assert_eq!(shard.actors(), 1);
}

#[test]
fn a_signal_that_ends_a_waiting_actor_cancels_its_timeout() {
    let mut shard = shard();
    let target = spawn(&mut shard, "timed", &[]);
    settle(&mut shard);
    assert_eq!(shard.next_timer(), Some(100_000));
    spawn(&mut shard, "op_signal", &[pid(target), atom("boom")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, target), signalled("boom"));
    assert_eq!(shard.next_timer(), None);
    assert!(!shard.is_runnable());
}

// §4.8: signals an actor's own commit sends to itself.

#[test]
fn an_actors_own_signal_is_handled_after_its_commit() {
    let mut shard = shard();
    // The turn that sent it stands, with all it did.
    let collector = spawn(&mut shard, "trap_two", &[]);
    settle(&mut shard);
    let actor = spawn(
        &mut shard,
        "signal_self_between",
        &[atom("boom"), pid(collector)],
    );
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, actor), signalled("boom"));
    assert_eq!(
        end_of(&shard, &records, collector),
        End::Exit(tuple(vec![atom("after"), atom("sent")]))
    );
    for (reason, expected) in [
        ("normal", End::Exit(atom("survived"))),
        ("boom", signalled("boom")),
        ("kill", signalled("killed")),
    ] {
        let actor = spawn(&mut shard, "signal_self", &[atom(reason)]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, actor), expected, "{reason}");
    }
}

#[test]
fn an_actors_own_signal_sees_the_trap_exit_its_turn_set() {
    let mut shard = shard();
    let actor = spawn(&mut shard, "trap_signal_self", &[atom("boom")]);
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, actor),
        End::Exit(exit_message(actor, atom("boom")))
    );
    let actor = spawn(&mut shard, "trap_signal_self", &[atom("kill")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, actor), signalled("killed"));
}

#[test]
fn a_signal_to_oneself_in_a_last_turn_does_nothing() {
    let mut shard = shard();
    let actor = spawn(&mut shard, "signal_self_last", &[atom("boom")]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, actor), End::Exit(atom("done")));
}

#[test]
fn a_turn_is_not_undone_by_what_its_own_effects_lead_to() {
    // The actor ends its partner; the partner's exit comes back over the
    // link, after the commit: what the turn sent was sent.
    let mut shard = shard();
    let collector = spawn(&mut shard, "idle", &[]);
    let partner = spawn(&mut shard, "idle", &[]);
    settle(&mut shard);
    let actor = spawn(&mut shard, "kill_partner", &[pid(partner), pid(collector)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, partner), signalled("boom"));
    assert_eq!(end_of(&shard, &records, actor), signalled("boom"));
    assert_eq!(end_of(&shard, &records, collector), End::Exit(atom("sent")));
}

#[test]
fn the_same_signals_give_the_same_run() {
    fn run() -> Vec<String> {
        let mut shard = shard();
        let trapping = spawn(&mut shard, "trap_two", &[]);
        let plain = spawn(&mut shard, "link_wait", &[pid(trapping)]);
        let watcher = spawn(&mut shard, "monitor", &[pid(plain)]);
        settle(&mut shard);
        spawn(&mut shard, "op_signal", &[pid(plain), atom("boom")]);
        spawn(&mut shard, "op_signal", &[pid(trapping), atom("more")]);
        let records = settle(&mut shard);
        let mut log: Vec<String> = records
            .iter()
            .filter_map(|record| match record {
                Record::Exited { pid, exit, remains } => {
                    Some(format!("{pid:?} {:?}", end(&shard, exit, remains)))
                }
                _ => None,
            })
            .collect();
        log.push(format!("{:?} {:?}", watcher, shard.actors()));
        log
    }
    let first = run();
    assert_eq!(first.len(), 6);
    assert_eq!(first, run());
}

// §4.10: an exit and what follows from it, done in pieces.

/// A root with `linked` actors that end with it, `trapping` that are told
/// and `watching` that monitor it.
fn group(shard: &mut Shard, linked: usize, trapping: usize, watching: usize) -> Id {
    let root = spawn(shard, "idle", &[]);
    for _ in 0..linked {
        spawn(shard, "link_wait", &[pid(root)]);
    }
    for _ in 0..trapping {
        spawn(shard, "trap_link_wait", &[pid(root)]);
    }
    for _ in 0..watching {
        spawn(shard, "monitor", &[pid(root)]);
    }
    root
}

/// Runs shard slices until nothing is runnable, and looks at the shard
/// after each. Returns the records and how many slices began unsettled.
fn settle_in_pieces(shard: &mut Shard) -> (Vec<Record>, usize) {
    let mut records = Vec::new();
    let mut unsettled = 0;
    for _ in 0..10_000_000 {
        unsettled += usize::from(!shard.is_settled());
        let progress = shard.run();
        records.extend(shard.take_records());
        if let Err(what) = shard.check() {
            panic!("between two slices: {what}");
        }
        if progress == Progress::Idle {
            assert!(shard.is_settled());
            return (records, unsettled);
        }
    }
    panic!("still runnable");
}

#[test]
fn an_exit_that_many_are_told_of_takes_as_many_slices_as_it_costs() {
    const SLICE: u64 = 160;
    let mut shard = shard_with(Config {
        shard_slice: SLICE,
        ..Config::default()
    });
    let root = group(&mut shard, 300, 20, 20);
    settle(&mut shard);
    assert_eq!(shard.actors(), 341);
    // The root is gone at once; the others are told by the slices that
    // follow.
    assert!(shard.kill(root));
    assert!(!shard.is_settled());
    assert!(shard.is_runnable());
    assert_eq!(shard.actors(), 340);
    let (records, unsettled) = settle_in_pieces(&mut shard);
    assert_eq!(end_of(&shard, &records, root), signalled("killed"));
    assert_eq!(shard.actors(), 0);
    // Each of the 340 is told and gets its signal. No slice does more of
    // that than it has reductions for, give or take the piece it ends in.
    let cost = 340 * (TOLD_REDUCTIONS + SIGNAL_REDUCTIONS);
    let piece = TOLD_REDUCTIONS.max(SIGNAL_REDUCTIONS);
    assert!(
        unsettled as u64 >= cost / (SLICE + piece),
        "{unsettled} slices for {cost} reductions"
    );
}

/// Actors and how they ended.
type Ends = Vec<(Id, End)>;

/// How every actor of a world of groups ended, with the shard cut into
/// slices of `shard_slice`: those that a signal ended, in the order in
/// which it did; and the others, which ran to their ends side by side in
/// an order that depends on the slices, by their Pids.
fn cascades(shard_slice: u64) -> (Ends, Ends) {
    let mut shard = shard_with(Config {
        shard_slice,
        max_actors: 1_000,
        ..Config::default()
    });
    let first = group(&mut shard, 40, 5, 5);
    spawn(&mut shard, "chain", &[pid(first), int(30)]);
    let second = group(&mut shard, 40, 5, 5);
    let third = group(&mut shard, 40, 5, 5);
    settle(&mut shard);
    let mut records = Vec::new();
    // A last turn that commits, with two signals among its effects.
    spawn(&mut shard, "signal_twice", &[pid(first), atom("boom")]);
    records.extend(settle_in_pieces(&mut shard).0);
    // A turn that goes on to a receive, with a link to the actor its
    // signal has ended by then.
    let linker = spawn(&mut shard, "signal_then_link", &[pid(second), atom("boom")]);
    records.extend(settle_in_pieces(&mut shard).0);
    assert_eq!(
        end_of(&shard, &records, linker),
        End::Exit(exit_message(second, atom("noproc")))
    );
    // A signal from outside.
    assert!(shard.kill(third));
    records.extend(settle_in_pieces(&mut shard).0);
    assert_eq!(shard.actors(), 0);
    let (signalled, mut others): (Vec<_>, Vec<_>) = records
        .iter()
        .filter_map(|record| match record {
            Record::Exited { pid, exit, remains } => Some((*pid, end(&shard, exit, remains))),
            _ => None,
        })
        .partition(|(_, end)| matches!(end, End::Signal(_)));
    others.sort_by_key(|(pid, _)| pid.serial);
    (signalled, others)
}

#[test]
fn what_an_exit_leads_to_is_the_same_wherever_it_is_cut() {
    let whole = cascades(u64::MAX);
    assert_eq!(whole.0.len(), 3 * 41 + 31);
    assert_eq!(whole.1.len(), 3 * 10 + 2);
    for shard_slice in [1, 5, 16, 17, 100, 1_000] {
        assert!(cascades(shard_slice) == whole, "slices of {shard_slice}");
    }
}

#[test]
fn no_actor_runs_and_no_name_is_given_while_a_commit_waits_for_its_signals() {
    let mut shard = shard_with(Config {
        shard_slice: 1,
        ..Config::default()
    });
    let root = group(&mut shard, 50, 0, 0);
    let bystander = spawn(&mut shard, "idle", &[]);
    settle(&mut shard);
    let linker = spawn(&mut shard, "signal_then_link", &[pid(root), atom("boom")]);
    shard.trace_slices(true);
    let mut waited = 0;
    let mut records = Vec::new();
    for _ in 0..1_000_000 {
        let began_unsettled = !shard.is_settled();
        let progress = shard.run();
        let taken = shard.take_records();
        if began_unsettled && !shard.is_settled() {
            waited += 1;
            // The commit of the linker is under way: its link is still
            // to be made.
            assert!(!shard.register("late", bystander));
            // The bystander has a message and is runnable from the first
            // of these slices on, and is not given one.
            if waited == 1 {
                assert_eq!(shard.send(bystander, &atom("go")), Ok(()));
            }
            assert!(
                !taken
                    .iter()
                    .any(|record| matches!(record, Record::Slice { .. })),
                "an actor ran"
            );
        }
        records.extend(taken);
        if progress == Progress::Idle {
            break;
        }
    }
    assert!(waited > 50, "the commit was cut {waited} times");
    assert_eq!(end_of(&shard, &records, bystander), End::Exit(atom("go")));
    assert_eq!(
        end_of(&shard, &records, linker),
        End::Exit(exit_message(root, atom("noproc")))
    );
    assert_eq!(shard.actors(), 0);
}

/// How many shard slices of `shard_slice` reductions it takes to end a
/// root that 100 actors are linked with, and them with it.
fn slices_for_a_hundred(shard_slice: u64) -> usize {
    let mut shard = shard_with(Config {
        shard_slice,
        ..Config::default()
    });
    let root = group(&mut shard, 100, 0, 0);
    settle(&mut shard);
    assert!(shard.kill(root));
    let mut slices = 0;
    while !shard.is_settled() {
        shard.run();
        slices += 1;
        assert!(slices < 10_000, "the exit is not worked off");
    }
    assert_eq!(shard.actors(), 0);
    slices
}

#[test]
fn telling_costs_the_shard_slice_four_and_a_signal_twelve() {
    // A hundred times 4 to tell and 12 for the signal: 1600, of which the
    // last piece begins at 1588. The kill itself is done when it is sent.
    assert_eq!((TOLD_REDUCTIONS, SIGNAL_REDUCTIONS), (4, 12));
    assert_eq!(slices_for_a_hundred(1_589), 1);
    assert_eq!(slices_for_a_hundred(1_588), 2);
    assert_eq!(slices_for_a_hundred(700), 3);
}

#[test]
fn a_kill_from_outside_ends_its_target_at_once_on_a_settled_shard() {
    let mut shard = shard_with(Config {
        shard_slice: 16,
        ..Config::default()
    });
    let root = group(&mut shard, 0, 3, 0);
    settle(&mut shard);
    assert!(shard.register("root", root));
    assert!(shard.kill(root));
    // It is gone, with its name; who is linked with it is still to be
    // told.
    assert_eq!(shard.actors(), 3);
    assert_eq!(shard.whereis("root"), None);
    assert!(!shard.kill(root));
    assert_eq!(shard.send(root, &atom("late")), Err(SendError::NoActor));
    assert!(!shard.is_settled());
    assert_eq!(shard.check(), Ok(()));
    let (records, _) = settle_in_pieces(&mut shard);
    assert_eq!(end_of(&shard, &records, root), signalled("killed"));
    assert_eq!(shard.actors(), 0);
}

#[test]
fn no_timeout_fires_while_an_exit_is_under_way() {
    let mut shard = shard_with(Config {
        shard_slice: 16,
        ..Config::default()
    });
    let root = spawn(&mut shard, "idle", &[]);
    let waiting: Vec<Id> = (0..3)
        .map(|_| spawn(&mut shard, "trap_link_timed", &[pid(root)]))
        .collect();
    settle(&mut shard);
    assert!(shard.kill(root));
    // One slice tells the first of them and not the last.
    shard.run();
    assert!(!shard.is_settled());
    // Their time comes while the others are still to be told: the exit
    // came first, for all of them.
    assert_eq!(shard.advance(50), 0);
    let (records, _) = settle_in_pieces(&mut shard);
    for actor in waiting {
        assert_eq!(
            end_of(&shard, &records, actor),
            End::Exit(exit_message(root, atom("killed")))
        );
    }
    // A timeout that expired meanwhile and whose actor got nothing fires
    // when the shard is settled.
    let other = spawn(&mut shard, "idle", &[]);
    let root = group(&mut shard, 20, 0, 0);
    let alone = spawn(&mut shard, "trap_link_timed", &[pid(other)]);
    settle(&mut shard);
    assert!(shard.kill(root));
    assert_eq!(shard.advance(100), 0);
    assert_eq!(shard.next_timer(), Some(100));
    let (records, _) = settle_in_pieces(&mut shard);
    assert_eq!(end_of(&shard, &records, alone), End::Exit(atom("none")));
}

#[test]
fn a_message_that_a_waiting_commit_still_sends_keeps_its_place_in_the_mailbox() {
    // A mailbox of two, with one message in it. The commit that sends it
    // the second waits for an exit to be worked off: the place is taken,
    // and a message from outside does not fit.
    let mut shard = shard_with(Config {
        shard_slice: 1,
        max_mailbox_messages: 2,
        ..Config::default()
    });
    let root = group(&mut shard, 50, 0, 0);
    let receiver = spawn(&mut shard, "trap_two", &[]);
    settle(&mut shard);
    spawn(&mut shard, "signal_then_tell", &[pid(root), pid(receiver)]);
    let mut refused = 0;
    let mut records = Vec::new();
    for _ in 0..1_000_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        if !shard.is_settled() && shard.mailbox(receiver) == Some(0) {
            assert_eq!(shard.send(receiver, &atom("first")), Ok(()));
        } else if !shard.is_settled() {
            assert_eq!(
                shard.send(receiver, &atom("more")),
                Err(SendError::MailboxFull)
            );
            assert_eq!(shard.mailbox(receiver), Some(1));
            refused += 1;
        }
        assert_eq!(shard.check(), Ok(()));
        if progress == Progress::Idle {
            break;
        }
    }
    assert!(refused > 50, "refused {refused} times");
    assert_eq!(
        end_of(&shard, &records, receiver),
        End::Exit(tuple(vec![atom("after"), atom("first")]))
    );
}

#[test]
fn the_down_a_waiting_commit_still_gets_keeps_its_place_as_well() {
    // A mailbox of two, for the 'DOWN' of the monitor on nobody and the
    // message to itself: nothing from outside fits while the commit
    // waits, although the mailbox is empty.
    let mut shard = shard_with(Config {
        shard_slice: 1,
        max_mailbox_messages: 2,
        ..Config::default()
    });
    let root = group(&mut shard, 50, 0, 0);
    settle(&mut shard);
    let actor = spawn(
        &mut shard,
        "signal_monitor_tell_self",
        &[pid(root), pid(nobody())],
    );
    let mut refused = 0;
    let mut records = Vec::new();
    for _ in 0..1_000_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        if !shard.is_settled() {
            assert_eq!(
                shard.send(actor, &atom("more")),
                Err(SendError::MailboxFull)
            );
            refused += 1;
        }
        assert!(shard.mailbox(actor).is_none_or(|messages| messages <= 2));
        if progress == Progress::Idle {
            break;
        }
    }
    assert!(refused > 50, "refused {refused} times");
    assert_eq!(end_of(&shard, &records, actor), End::Exit(atom("after")));
}
