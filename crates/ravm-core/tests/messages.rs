//! Messages between the actors of a shard: `SEND`, `RECEIVE` and
//! `RECEIVE_REF` (contract 05 §2 and §3).

mod common;

use common::vm::*;
use ravm_core::interp::{Class, Process};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, SendError, Shard};
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

const SOURCE: &str = r"
module m abi 1
const #{}

; Receives one message and ends with it as the reason.
func take/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM timeout
    RAISE exit
end

; Takes a message if one is there, and ends with it or with `empty`.
func poll/0 export locals 0 stack 1
    INT 0
    RECEIVE @empty
    RAISE exit
empty:
    ATOM empty
    RAISE exit
end

; Receives N messages and ends with them as a list, the newest first.
func collect/1 export locals 2 stack 2
    NIL
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @done
    LOAD_LOCAL 1
    CONS
    STORE_LOCAL 1
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    LOAD_LOCAL 1
    RAISE exit
end

; Spawns m:pong/0 and plays N rounds with it, then tells it to stop.
func ping/1 export locals 2 stack 5
    ATOM m
    ATOM pong
    NIL
    CONST 0
    SPAWN
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 1
    ATOM ping
    SELF
    MAKE_TUPLE 2
    SEND
    ATOM infinity
    RECEIVE @done
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    LOAD_LOCAL 1
    ATOM stop
    SEND
    ATOM done
    RAISE exit
end

; Answers each {ping, From} with pong; at stop, ends with {stopped, Rounds}.
func pong/0 export locals 2 stack 3
    INT 0
    STORE_LOCAL 1
loop:
    ATOM infinity
    RECEIVE @out
    STORE_LOCAL 0
    LOAD_LOCAL 0
    ATOM stop
    EQ
    JUMP_IF_TRUE @out
    LOAD_LOCAL 0
    GET_ELEMENT 1
    ATOM pong
    SEND
    LOAD_LOCAL 1
    INT 1
    ADD
    STORE_LOCAL 1
    JUMP @loop
out:
    ATOM stopped
    LOAD_LOCAL 1
    MAKE_TUPLE 2
    RAISE exit
end

; Spawns N workers m:square/2 and ends with the sum of what they send.
func fan/1 export locals 3 stack 6
    INT 0
    STORE_LOCAL 1
    INT 0
    STORE_LOCAL 2
spawn:
    LOAD_LOCAL 1
    LOAD_LOCAL 0
    EQ
    JUMP_IF_TRUE @gather
    ATOM m
    ATOM square
    SELF
    LOAD_LOCAL 1
    NIL
    CONS
    CONS
    CONST 0
    SPAWN
    POP
    LOAD_LOCAL 1
    INT 1
    ADD
    STORE_LOCAL 1
    JUMP @spawn
gather:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @done
    LOAD_LOCAL 2
    ADD
    STORE_LOCAL 2
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @gather
done:
    LOAD_LOCAL 2
    RAISE exit
end

func square/2 export locals 2 stack 3
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    LOAD_LOCAL 1
    MUL
    SEND
    ATOM ok
    RETURN
end

; Sends {Tag, 0} … {Tag, N-1} to To in one turn, giving way after each.
func sender/3 export locals 4 stack 4
    INT 0
    STORE_LOCAL 3
loop:
    LOAD_LOCAL 3
    LOAD_LOCAL 2
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    LOAD_LOCAL 3
    MAKE_TUPLE 2
    SEND
    LOAD_LOCAL 3
    INT 1
    ADD
    STORE_LOCAL 3
    YIELD
    JUMP @loop
done:
    ATOM ok
    RETURN
end

; The same, each message in a turn of its own.
func sender_turns/3 export locals 4 stack 4
    INT 0
    STORE_LOCAL 3
loop:
    LOAD_LOCAL 3
    LOAD_LOCAL 2
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    LOAD_LOCAL 3
    MAKE_TUPLE 2
    SEND
    LOAD_LOCAL 3
    INT 1
    ADD
    STORE_LOCAL 3
    INT 0
    RECEIVE @loop
    POP
    JUMP @loop
done:
    ATOM ok
    RETURN
end

; Sends the integers 0 … N-1 to To in one turn.
func flood/2 export locals 3 stack 3
    INT 0
    STORE_LOCAL 2
loop:
    LOAD_LOCAL 2
    LOAD_LOCAL 1
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 2
    SEND
    LOAD_LOCAL 2
    INT 1
    ADD
    STORE_LOCAL 2
    JUMP @loop
done:
    ATOM ok
    RETURN
end

; Spawns m:take/0 and sends it the integers 0 … N-1 in the same turn.
func flood_child/1 export locals 1 stack 4
    ATOM m
    ATOM take
    NIL
    CONST 0
    SPAWN
    LOAD_LOCAL 0
    CALL flood/2
    RETURN
end

; Sends itself the integers 0 … N-1 and returns.
func flood_self/1 export locals 1 stack 2
    SELF
    LOAD_LOCAL 0
    CALL flood/2
    RETURN
end

; Asks Server with {Self, Ref}, takes the answer by the reference, then the
; two oldest other messages: ends with {Answer, First, Second}.
func asker/1 export locals 2 stack 4
    MAKE_REF
    STORE_LOCAL 1
    LOAD_LOCAL 0
    SELF
    LOAD_LOCAL 1
    MAKE_TUPLE 2
    SEND
    LOAD_LOCAL 1
    ATOM infinity
    RECEIVE_REF @n1
    ATOM infinity
    RECEIVE @n2
    ATOM infinity
    RECEIVE @n3
    MAKE_TUPLE 3
    RAISE exit
n1:
    ATOM timeout
    RAISE exit
n2:
    ATOM timeout
    RAISE exit
n3:
    ATOM timeout
    RAISE exit
end

; Takes {From, Ref}; sends From a, b and then {reply, Ref, 42}.
func replier/0 export locals 1 stack 4
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 0
    LOAD_LOCAL 0
    GET_ELEMENT 0
    ATOM a
    SEND
    LOAD_LOCAL 0
    GET_ELEMENT 0
    ATOM b
    SEND
    LOAD_LOCAL 0
    GET_ELEMENT 0
    ATOM reply
    LOAD_LOCAL 0
    GET_ELEMENT 1
    INT 42
    MAKE_TUPLE 3
    SEND
    ATOM ok
    RETURN
none:
    ATOM timeout
    RAISE exit
end

; Sends To a reference of its own, x, {data, Ref, 7} and y.
func teller/1 export locals 2 stack 4
    MAKE_REF
    STORE_LOCAL 1
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    LOAD_LOCAL 0
    ATOM x
    SEND
    LOAD_LOCAL 0
    ATOM data
    LOAD_LOCAL 1
    INT 7
    MAKE_TUPLE 3
    SEND
    LOAD_LOCAL 0
    ATOM y
    SEND
    ATOM ok
    RETURN
end

; Takes a reference, then the message with it, then two more: ends with
; {WithRef, Third, Fourth}.
func told/0 export locals 0 stack 4
    ATOM infinity
    RECEIVE @n0
    ATOM infinity
    RECEIVE_REF @n1
    ATOM infinity
    RECEIVE @n2
    ATOM infinity
    RECEIVE @n3
    MAKE_TUPLE 3
    RAISE exit
n0:
    ATOM timeout
    RAISE exit
n1:
    ATOM timeout
    RAISE exit
n2:
    ATOM timeout
    RAISE exit
n3:
    ATOM timeout
    RAISE exit
end

; Looks for a message with a new reference without waiting, then takes the
; oldest message: ends with it.
func miss/0 export locals 0 stack 2
    MAKE_REF
    INT 0
    RECEIVE_REF @none
    RAISE exit
none:
    ATOM infinity
    RECEIVE @never
    RAISE exit
never:
    ATOM timeout
    RAISE exit
end

; Takes a message and sends it to itself, twice; ends with what it took last.
func echo_self/0 export locals 0 stack 3
    ATOM infinity
    RECEIVE @none
    SELF
    SWAP
    SEND
    ATOM infinity
    RECEIVE @none
    SELF
    SWAP
    SEND
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM timeout
    RAISE exit
end

; Sends Message to Dest and returns.
func send/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    ATOM ok
    RETURN
end

; Sends, then fails: the turn aborts.
func send_then_fail/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    ATOM oops
    RAISE error
end

; Sends, then ends itself: the turn commits.
func send_then_exit/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    ATOM bye
    RAISE exit
end

; Receives with Timeout and ends with the message or `timeout`.
func wait/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RECEIVE @none
    RAISE exit
none:
    ATOM timeout
    RAISE exit
end

; `RECEIVE_REF` on Ref without waiting.
func wait_ref/1 export locals 1 stack 2
    LOAD_LOCAL 0
    INT 0
    RECEIVE_REF @none
    RAISE exit
none:
    ATOM timeout
    RAISE exit
end

; `RECEIVE_REF` on Ref with a timeout.
func wait_ref_for/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    RECEIVE_REF @none
    RAISE exit
none:
    ATOM timeout
    RAISE exit
end

; Waits for Timeout twice, and ends with `twice` if nothing came.
func wait_twice/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RECEIVE @first
    RAISE exit
first:
    LOAD_LOCAL 0
    RECEIVE @second
    RAISE exit
second:
    ATOM twice
    RAISE exit
end

; N turns that each find the mailbox empty.
func idle/1 export locals 1 stack 2
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    INT 0
    RECEIVE @loop
    POP
    JUMP @loop
done:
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

fn spawn(shard: &mut Shard, function: &str, arguments: &[Term]) -> Id {
    let module = shard.atoms().lookup("m").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard
        .spawn(module, function, arguments, Priority::Normal)
        .expect("spawns")
}

/// Runs shard slices until nothing is runnable.
fn settle(shard: &mut Shard) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..100_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        if progress == Progress::Idle {
            return records;
        }
    }
    panic!("still runnable");
}

/// How an actor ended.
#[derive(Debug, Clone, PartialEq)]
enum End {
    Normal,
    Exit(Term),
    Error(Term),
    Other(Exit),
}

fn end(shard: &Shard, exit: Exit, remains: &Process) -> End {
    let term = |word| remains.arena().export(word, shard.atoms()).expect("a term");
    match exit {
        Exit::Normal => End::Normal,
        Exit::Raised {
            class: Class::Exit,
            reason,
        } => End::Exit(term(reason)),
        Exit::Raised {
            class: Class::Error,
            reason,
        } => End::Error(term(reason)),
        other => End::Other(other),
    }
}

/// How `pid` ended, if it has.
fn ended(shard: &Shard, records: &[Record], pid: Id) -> Option<End> {
    records.iter().find_map(|record| match record {
        Record::Exited {
            pid: exited,
            exit,
            remains,
        } if *exited == pid => Some(end(shard, exit.clone(), remains)),
        _ => None,
    })
}

fn end_of(shard: &Shard, records: &[Record], pid: Id) -> End {
    ended(shard, records, pid).unwrap_or_else(|| panic!("{pid:?} did not exit"))
}

/// What `pid` spent in all its slices.
fn spent(records: &[Record], pid: Id) -> u64 {
    records
        .iter()
        .map(|record| match record {
            Record::Slice {
                pid: ran,
                reductions,
                ..
            } if *ran == pid => *reductions,
            _ => 0,
        })
        .sum()
}

fn pid(id: Id) -> Term {
    Term::Pid(id)
}

fn error(reason: &str) -> End {
    End::Error(atom(reason))
}

#[test]
fn a_message_from_outside_is_received() {
    let mut shard = shard();
    let taker = spawn(&mut shard, "take", &[]);
    assert!(settle(&mut shard).is_empty() || shard.actors() == 1);
    let message = tuple(vec![atom("hello"), int(1), binary(b"bytes")]);
    assert_eq!(shard.send(taker, &message), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, taker), End::Exit(message));
    assert_eq!(shard.actors(), 0);
}

#[test]
fn an_actor_that_waits_does_not_run() {
    let mut shard = shard();
    shard.trace_slices(true);
    let taker = spawn(&mut shard, "take", &[]);
    let records = settle(&mut shard);
    let before = spent(&records, taker);
    assert!(!shard.is_runnable());
    assert_eq!(shard.run(), Progress::Idle);
    assert!(shard.take_records().is_empty());
    assert!(before > 0);
    assert_eq!(shard.mailbox(taker), Some(0));
}

#[test]
fn ping_and_pong_play_their_rounds() {
    for slice in [1, 7, 2_000] {
        let mut shard = shard_with(Config {
            actor_slice: slice,
            ..Config::default()
        });
        let ping = spawn(&mut shard, "ping", &[int(25)]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, ping), End::Exit(atom("done")));
        let stopped = records.iter().find_map(|record| match record {
            Record::Exited { pid, exit, remains } if *pid != ping => {
                Some(end(&shard, exit.clone(), remains))
            }
            _ => None,
        });
        assert_eq!(
            stopped,
            Some(End::Exit(tuple(vec![atom("stopped"), int(25)]))),
            "slice {slice}"
        );
        assert_eq!(shard.actors(), 0);
    }
}

#[test]
fn a_fan_out_gathers_every_answer() {
    for slice in [3, 2_000] {
        let mut shard = shard_with(Config {
            actor_slice: slice,
            ..Config::default()
        });
        let fan = spawn(&mut shard, "fan", &[int(40)]);
        let records = settle(&mut shard);
        let squares: i64 = (0..40).map(|n| n * n).sum();
        assert_eq!(end_of(&shard, &records, fan), End::Exit(int(squares)));
        assert_eq!(shard.actors(), 0);
    }
}

/// The messages of a `collect` reason, oldest first, as (tag, number).
fn collected(end: End) -> Vec<(Term, i64)> {
    let End::Exit(Term::List(list)) = &end else {
        panic!("{end:?}");
    };
    let mut messages: Vec<(Term, i64)> = list
        .elements()
        .iter()
        .map(|message| match message {
            Term::Tuple(tuple) => match tuple.elements() {
                [tag, Term::Integer(number)] => (tag.clone(), *number),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        })
        .collect();
    messages.reverse();
    messages
}

#[test]
fn messages_between_two_actors_keep_their_order() {
    for function in ["sender", "sender_turns"] {
        for slice in [2, 2_000] {
            let mut shard = shard_with(Config {
                actor_slice: slice,
                ..Config::default()
            });
            let collector = spawn(&mut shard, "collect", &[int(60)]);
            for tag in ["a", "b", "c"] {
                spawn(&mut shard, function, &[pid(collector), atom(tag), int(20)]);
            }
            let records = settle(&mut shard);
            let messages = collected(end_of(&shard, &records, collector));
            assert_eq!(messages.len(), 60);
            for tag in ["a", "b", "c"] {
                let from: Vec<i64> = messages
                    .iter()
                    .filter(|(sender, _)| *sender == atom(tag))
                    .map(|(_, number)| *number)
                    .collect();
                assert_eq!(from, (0..20).collect::<Vec<_>>(), "{function} {tag}");
            }
            // In turns of their own the senders' messages interleave.
            let first_twenty: Vec<&Term> = messages[..20].iter().map(|(tag, _)| tag).collect();
            let mixed = first_twenty.iter().any(|tag| **tag != atom("a"));
            assert_eq!(mixed, function == "sender_turns", "{function}");
        }
    }
}

#[test]
fn receive_ref_takes_its_message_and_leaves_the_others_in_order() {
    for slice in [1, 2_000] {
        let mut shard = shard_with(Config {
            actor_slice: slice,
            ..Config::default()
        });
        let replier = spawn(&mut shard, "replier", &[]);
        let asker = spawn(&mut shard, "asker", &[pid(replier)]);
        let records = settle(&mut shard);
        let end = end_of(&shard, &records, asker);
        let End::Exit(Term::Tuple(result)) = &end else {
            panic!("the asker did not end with a tuple");
        };
        let [Term::Tuple(answer), first, second] = result.elements() else {
            panic!("not three elements");
        };
        assert!(matches!(
            answer.elements(),
            [tag, Term::Reference(_), Term::Integer(42)] if *tag == atom("reply")
        ));
        assert_eq!((first, second), (&atom("a"), &atom("b")));
    }
}

#[test]
fn receive_ref_finds_a_reference_another_actor_made() {
    let mut shard = shard();
    let told = spawn(&mut shard, "told", &[]);
    spawn(&mut shard, "teller", &[pid(told)]);
    let records = settle(&mut shard);
    let end = end_of(&shard, &records, told);
    let End::Exit(Term::Tuple(result)) = &end else {
        panic!("it did not end with a tuple");
    };
    let [Term::Tuple(with_ref), third, fourth] = result.elements() else {
        panic!("not three elements");
    };
    assert!(matches!(
        with_ref.elements(),
        [tag, Term::Reference(_), Term::Integer(7)] if *tag == atom("data")
    ));
    assert_eq!((third, fourth), (&atom("x"), &atom("y")));
}

#[test]
fn receive_ref_does_not_look_at_what_arrived_before_the_reference() {
    // What a `miss` spends with `junk` messages waiting: it makes a
    // reference, finds no message with it, and takes the oldest message.
    let spent_with = |junk: i64| {
        let mut shard = shard();
        shard.trace_slices(true);
        let miss = spawn(&mut shard, "miss", &[]);
        for n in 0..junk {
            // Tuples with a reference where `RECEIVE_REF` looks, but not
            // the one that is looked for.
            let other = Term::Reference(Id::new(7, 1 + n.unsigned_abs()).expect("serial"));
            let message = tuple(vec![int(n), other]);
            assert_eq!(shard.send(miss, &message), Ok(()));
        }
        let records = settle(&mut shard);
        let end = end_of(&shard, &records, miss);
        let End::Exit(Term::Tuple(first)) = &end else {
            panic!("it did not take a tuple");
        };
        assert_eq!(first.elements()[0], int(0));
        spent(&records, miss)
    };
    assert_eq!(spent_with(1), spent_with(4_000));
}

#[test]
fn receive_ref_looks_at_the_whole_mailbox_for_a_reference_from_elsewhere() {
    // A reference of another shard: nothing says when it was made.
    let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
    let spent_with = |junk: i64| {
        let mut shard = shard_with(Config {
            actor_slice: 20,
            ..Config::default()
        });
        shard.trace_slices(true);
        let waiter = spawn(&mut shard, "wait_ref", core::slice::from_ref(&foreign));
        for n in 0..junk {
            assert_eq!(shard.send(waiter, &int(n)), Ok(()));
        }
        let wanted = tuple(vec![atom("it"), foreign.clone()]);
        assert_eq!(shard.send(waiter, &wanted), Ok(()));
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, waiter), End::Exit(wanted));
        spent(&records, waiter)
    };
    // One reduction for 16 messages looked at, in slices of 20.
    let (few, many) = (spent_with(0), spent_with(3_200));
    assert!((200..300).contains(&(many - few)), "{few} {many}");
}

#[test]
fn a_search_costs_a_reduction_for_sixteen_messages_and_one_each_time_it_is_taken_up() {
    // A reference of another shard: every message is looked at.
    let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
    // What the actor spent with `junk` messages in front of the one it
    // takes, in slices of 20 reductions, with what went over a slice.
    let spent_with = |junk: i64| {
        let mut shard = shard_with(Config {
            actor_slice: 20,
            ..Config::default()
        });
        shard.trace_slices(true);
        let waiter = spawn(&mut shard, "wait_ref", core::slice::from_ref(&foreign));
        for n in 0..junk {
            assert_eq!(shard.send(waiter, &int(n)), Ok(()));
        }
        let wanted = tuple(vec![atom("it"), foreign.clone()]);
        assert_eq!(shard.send(waiter, &wanted), Ok(()));
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, waiter), End::Exit(wanted));
        records
            .iter()
            .map(|record| match record {
                Record::Slice {
                    reductions, beyond, ..
                } => reductions + beyond,
                _ => 0,
            })
            .sum::<u64>()
    };
    // The sixteenth message looked at is the first to cost.
    let alone = spent_with(0);
    assert_eq!(spent_with(14), alone);
    assert_eq!(spent_with(15), alone + 1);
    // A slice of 20 pays one to take the search up and looks at 320
    // messages for the rest, which it goes over by that one: ten such
    // slices pass 3,200 messages.
    assert_eq!(spent_with(3_200), alone + 10 * 21);
}

#[test]
fn a_search_begins_at_the_first_message_unless_the_shard_made_the_reference_later() {
    // A reference of another shard, with a serial that this shard has
    // issued since the messages arrived: nothing says when it was made.
    let mut shard = shard();
    let makers: Vec<Id> = (0..8).map(|_| spawn(&mut shard, "miss", &[])).collect();
    let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
    let waiter = spawn(&mut shard, "wait_ref", core::slice::from_ref(&foreign));
    let wanted = tuple(vec![atom("it"), foreign]);
    assert_eq!(shard.send(waiter, &int(1)), Ok(()));
    assert_eq!(shard.send(waiter, &wanted), Ok(()));
    // The eight run first, and each makes a reference.
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), End::Exit(wanted));
    assert!(makers.iter().all(|maker| shard.mailbox(*maker) == Some(0)));
    // A reference that names this shard with the serial its next one
    // gets, or a later one, came from outside too. Whatever that serial
    // is here, it is one of these.
    for serial in 1..40 {
        let mut shard = shard_with(Config::default());
        let unmade = Term::Reference(Id::new(SHARD, serial).expect("serial"));
        let waiter = spawn(&mut shard, "wait_ref", core::slice::from_ref(&unmade));
        let wanted = tuple(vec![atom("it"), unmade]);
        assert_eq!(shard.send(waiter, &wanted), Ok(()));
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, waiter), End::Exit(wanted));
    }
}

#[test]
fn taking_from_the_middle_is_charged_by_what_moves() {
    // A message taken at position 64 moves the shorter side: 63 messages
    // of 128, and 64 of 129, which is the first to cost a reduction.
    let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
    let spent_with = |after: i64| {
        let mut shard = shard();
        shard.trace_slices(true);
        let waiter = spawn(&mut shard, "wait_ref", core::slice::from_ref(&foreign));
        let wanted = tuple(vec![atom("it"), foreign.clone()]);
        for n in 0..64 + after {
            if n == 64 {
                assert_eq!(shard.send(waiter, &wanted), Ok(()));
            }
            assert_eq!(shard.send(waiter, &int(n)), Ok(()));
        }
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, waiter), End::Exit(wanted));
        spent(&records, waiter)
    };
    assert_eq!(spent_with(64), spent_with(63) + 1);
    assert_eq!(spent_with(200), spent_with(64));
}

#[test]
fn a_receive_without_waiting_goes_to_its_target_when_nothing_is_there() {
    let mut shard = shard();
    let empty = spawn(&mut shard, "poll", &[]);
    let full = spawn(&mut shard, "poll", &[]);
    assert_eq!(shard.send(full, &int(5)), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, empty), End::Exit(atom("empty")));
    assert_eq!(end_of(&shard, &records, full), End::Exit(int(5)));
}

#[test]
fn receive_checks_its_operands() {
    let reference = Term::Reference(Id::new(SHARD, 1).expect("serial"));
    for (function, argument, reason) in [
        ("wait", int(-1), Some("badarg")),
        ("wait", int(1 << 32), Some("badarg")),
        ("wait", atom("soon"), Some("badarg")),
        ("wait", float(1.0), Some("badarg")),
        ("wait", int(0), None),
        ("wait_ref", int(3), Some("badarg")),
        ("wait_ref", atom("infinity"), Some("badarg")),
        ("wait_ref", reference, None),
    ] {
        let mut shard = shard();
        let actor = spawn(&mut shard, function, core::slice::from_ref(&argument));
        let records = settle(&mut shard);
        let expected = reason.map_or(End::Exit(atom("timeout")), error);
        assert_eq!(
            end_of(&shard, &records, actor),
            expected,
            "{function} {argument:?}"
        );
    }
}

#[test]
fn a_full_mailbox_ends_the_sender_and_takes_nothing() {
    let config = Config {
        max_mailbox_messages: 3,
        ..Config::default()
    };
    // Three fit.
    let mut shard = shard_with(config);
    let collector = spawn(&mut shard, "collect", &[int(3)]);
    let sender = spawn(&mut shard, "flood", &[pid(collector), int(3)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, sender), End::Normal);
    assert_eq!(
        end_of(&shard, &records, collector),
        End::Exit(list(vec![int(2), int(1), int(0)]))
    );
    // Four do not, and then none arrives.
    let mut shard = shard_with(config);
    let collector = spawn(&mut shard, "collect", &[int(3)]);
    let sender = spawn(&mut shard, "flood", &[pid(collector), int(4)]);
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, sender),
        End::Other(Exit::MailboxFull)
    );
    assert_eq!(ended(&shard, &records, collector), None);
    assert_eq!(shard.mailbox(collector), Some(0));
}

#[test]
fn a_mailbox_is_limited_in_bytes_too() {
    // An integer below 64 encodes to two bytes.
    let mut shard = shard_with(Config {
        max_mailbox_bytes: 5,
        ..Config::default()
    });
    let collector = spawn(&mut shard, "collect", &[int(2)]);
    let fits = spawn(&mut shard, "flood", &[pid(collector), int(2)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, fits), End::Normal);
    assert_eq!(
        end_of(&shard, &records, collector),
        End::Exit(list(vec![int(1), int(0)]))
    );
    let mut shard = shard_with(Config {
        max_mailbox_bytes: 5,
        ..Config::default()
    });
    let taker = spawn(&mut shard, "take", &[]);
    let too_much = spawn(&mut shard, "flood", &[pid(taker), int(3)]);
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, too_much),
        End::Other(Exit::MailboxFull)
    );
    // From outside the message is dropped and the sender is told.
    assert_eq!(
        shard.send(taker, &binary(&[0; 16])),
        Err(SendError::MailboxFull)
    );
    assert_eq!(shard.mailbox(taker), Some(0));
    // What fills the mailbox to the byte fits, from an actor and from
    // outside, and nothing after it.
    let mut shard = shard_with(Config {
        max_mailbox_bytes: 4,
        ..Config::default()
    });
    let taker = spawn(&mut shard, "take", &[]);
    let fits = spawn(&mut shard, "flood", &[pid(taker), int(2)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, fits), End::Normal);
    let waiting = spawn(&mut shard, "collect", &[int(3)]);
    assert_eq!(shard.send(waiting, &int(1)), Ok(()));
    assert_eq!(shard.send(waiting, &int(2)), Ok(()));
    assert_eq!(shard.send(waiting, &int(3)), Err(SendError::MailboxFull));
    assert_eq!(shard.mailbox(waiting), Some(2));
}

#[test]
fn a_mailbox_is_full_only_for_an_actor_of_the_shard_that_is_there() {
    let mut shard = shard_with(Config {
        max_mailbox_messages: 1,
        ..Config::default()
    });
    let taker = spawn(&mut shard, "take", &[]);
    settle(&mut shard);
    // More messages than a mailbox holds, to an actor that has ended and
    // to one of another shard with the serial of one that waits here:
    // they are dropped, or leave, and fit.
    let gone = spawn(&mut shard, "poll", &[]);
    settle(&mut shard);
    let away = Id::new(SHARD + 1, taker.serial.get()).expect("serial");
    for to in [gone, away] {
        let sender = spawn(&mut shard, "flood", &[pid(to), int(3)]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, sender), End::Normal, "{to:?}");
    }
    assert_eq!(shard.mailbox(taker), Some(0));
    // Nor is that one reached from outside by the Pid of another shard,
    // which has no mailbox here.
    assert_eq!(shard.send(away, &int(1)), Err(SendError::NoActor));
    assert_eq!((shard.mailbox(away), shard.mailbox(taker)), (None, Some(0)));
    assert!(!shard.kill(away));
    assert!(settle(&mut shard).is_empty());
    assert_eq!(shard.mailbox(taker), Some(0));
    // A child of the turn has a mailbox from its first message on.
    let fits = spawn(&mut shard, "flood_child", &[int(1)]);
    let too_much = spawn(&mut shard, "flood_child", &[int(2)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, fits), End::Normal);
    assert_eq!(
        end_of(&shard, &records, too_much),
        End::Other(Exit::MailboxFull)
    );
}

#[test]
fn a_turn_that_has_spent_exactly_its_ceiling_when_it_waits_has_ended_in_time() {
    // The turn that takes a large message and waits for the next. It
    // began when the turn before it ended: what it spends is the search
    // that found nothing then, which is the last slice before the
    // message, and the first slice after it.
    let message = binary(&[7; 4_000]);
    let turn = |ceiling: u64| {
        let mut shard = shard_with(Config {
            max_turn_reductions: ceiling,
            ..Config::default()
        });
        shard.trace_slices(true);
        let taker = spawn(&mut shard, "collect", &[int(2)]);
        let slice = |record: &Record| match record {
            Record::Slice {
                reductions, beyond, ..
            } => Some(reductions + beyond),
            _ => None,
        };
        let searched = settle(&mut shard).iter().rev().find_map(slice);
        shard.send(taker, &message).expect("sent");
        let records = settle(&mut shard);
        let ran = records.iter().find_map(slice);
        (
            searched.expect("a slice") + ran.expect("a slice"),
            ended(&shard, &records, taker),
        )
    };
    let (cost, end) = turn(Config::default().max_turn_reductions);
    assert_eq!(end, None);
    assert!(cost > 50, "{cost}");
    assert_eq!(turn(cost), (cost, None));
    assert_eq!(turn(cost - 1).1, Some(End::Other(Exit::TurnLimit)));
}

#[test]
fn the_message_a_turn_took_counts_until_the_turn_commits() {
    // A mailbox of one. The actor takes its message and sends itself
    // another: at its commit the one it took is gone, so that fits.
    let mut shard = shard_with(Config {
        max_mailbox_messages: 1,
        actor_slice: 2,
        shard_slice: 2,
        ..Config::default()
    });
    let echo = spawn(&mut shard, "echo_self", &[]);
    assert_eq!(shard.send(echo, &atom("round")), Ok(()));
    assert_eq!(shard.send(echo, &atom("more")), Err(SendError::MailboxFull));
    // While the actor is in the turn that took the message, the mailbox is
    // still full for everyone else.
    let mut records = Vec::new();
    let mut refused_in_a_turn = false;
    for _ in 0..10_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        if shard.mailbox(echo) == Some(0) {
            let sent = shard.send(echo, &atom("more"));
            // Refused in a turn; accepted only while it waits with nothing.
            refused_in_a_turn |= sent == Err(SendError::MailboxFull);
            assert_ne!(sent, Err(SendError::NoActor));
            if sent == Ok(()) {
                panic!("a mailbox of one took a second message");
            }
        }
        if progress == Progress::Idle {
            break;
        }
    }
    assert!(refused_in_a_turn);
    assert_eq!(end_of(&shard, &records, echo), End::Exit(atom("round")));
}

#[test]
fn a_turn_that_fails_sends_nothing_and_one_that_exits_sends() {
    let mut shard = shard();
    let taker = spawn(&mut shard, "take", &[]);
    let failing = spawn(&mut shard, "send_then_fail", &[pid(taker), int(1)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, failing), error("oops"));
    assert_eq!(ended(&shard, &records, taker), None);
    assert_eq!(shard.mailbox(taker), Some(0));

    let leaving = spawn(&mut shard, "send_then_exit", &[pid(taker), int(2)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, leaving), End::Exit(atom("bye")));
    assert_eq!(end_of(&shard, &records, taker), End::Exit(int(2)));
}

#[test]
fn send_checks_its_destination() {
    let mut shard = shard();
    for (destination, expected) in [
        (int(1), error("badarg")),
        (atom("nobody"), error("badarg")),
        (binary(b"name"), error("badarg")),
        // No such actor, here or in another shard: dropped silently.
        (pid(Id::new(SHARD, 999).expect("serial")), End::Normal),
        (pid(Id::new(2, 1).expect("serial")), End::Normal),
    ] {
        let sender = spawn(&mut shard, "send", &[destination.clone(), int(1)]);
        let records = settle(&mut shard);
        assert_eq!(
            end_of(&shard, &records, sender),
            expected,
            "{destination:?}"
        );
    }
}

#[test]
fn a_message_reaches_a_registered_name() {
    let mut shard = shard();
    let server = spawn(&mut shard, "take", &[]);
    assert!(shard.register("server", server));
    assert!(!shard.register("server", server));
    assert!(!shard.register("again", server));
    assert!(!shard.register("undefined", server));
    let sender = spawn(&mut shard, "send", &[atom("server"), int(9)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, sender), End::Normal);
    assert_eq!(end_of(&shard, &records, server), End::Exit(int(9)));
    // The name went with the actor.
    let sender = spawn(&mut shard, "send", &[atom("server"), int(9)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, sender), error("badarg"));
}

#[test]
fn a_message_that_is_too_large_or_may_not_leave_is_refused_at_send() {
    let mut shard = shard_with(Config {
        max_message_bytes: 64,
        ..Config::default()
    });
    let taker = spawn(&mut shard, "take", &[]);
    let large = spawn(&mut shard, "send", &[pid(taker), binary(&[1; 64])]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, large), error("system_limit"));
    assert_eq!(shard.mailbox(taker), Some(0));
    // A capability does not leave the shard (contract 02 §5.1), but goes
    // to an actor of the same shard.
    let capability = Term::Capability(Id::new(SHARD, 4).expect("serial"));
    let away = pid(Id::new(2, 1).expect("serial"));
    let leaving = spawn(&mut shard, "send", &[away, capability.clone()]);
    let staying = spawn(&mut shard, "send", &[pid(taker), capability.clone()]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, leaving), error("badarg"));
    assert_eq!(end_of(&shard, &records, staying), End::Normal);
    assert_eq!(end_of(&shard, &records, taker), End::Exit(capability));
}

#[test]
fn a_message_that_does_not_fit_the_receiver_ends_it_with_heap_limit() {
    let mut shard = shard_with(Config {
        actor_words: 64,
        ..Config::default()
    });
    let taker = spawn(&mut shard, "take", &[]);
    settle(&mut shard);
    assert_eq!(shard.send(taker, &binary(&[0; 4096])), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, taker), End::Other(Exit::HeapLimit));
}

#[test]
fn a_large_message_is_sent_and_taken_across_many_slices() {
    let mut shard = shard_with(Config {
        actor_slice: 5,
        ..Config::default()
    });
    shard.trace_slices(true);
    let message = list(
        (0..500)
            .map(|n| tuple(vec![atom("item"), int(n)]))
            .collect(),
    );
    let taker = spawn(&mut shard, "take", &[]);
    let sender = spawn(&mut shard, "send", &[pid(taker), message.clone()]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, taker), End::Exit(message));
    // Both pay: the sender for writing it, the receiver for reading it.
    assert!(
        spent(&records, sender) > 2_000,
        "{}",
        spent(&records, sender)
    );
    assert!(spent(&records, taker) > 2_000, "{}", spent(&records, taker));
}

#[test]
fn each_receive_ends_a_turn() {
    // Each turn is short, so the ceiling of a turn is never reached,
    // however many turns there are.
    let mut shard = shard_with(Config {
        max_turn_reductions: 40,
        ..Config::default()
    });
    let idle = spawn(&mut shard, "idle", &[int(500)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, idle), End::Normal);
}

#[test]
fn a_search_of_the_mailbox_counts_for_the_turn() {
    // 3,200 messages to look at cost 200 reductions and more: beyond what
    // a turn may spend here.
    let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
    let mut shard = shard_with(Config {
        max_turn_reductions: 100,
        ..Config::default()
    });
    let waiter = spawn(&mut shard, "wait_ref", core::slice::from_ref(&foreign));
    for n in 0..3_200 {
        assert_eq!(shard.send(waiter, &int(n)), Ok(()));
    }
    let records = settle(&mut shard);
    assert_eq!(
        end_of(&shard, &records, waiter),
        End::Other(Exit::TurnLimit)
    );
}

#[test]
fn what_arrives_for_a_waiting_actor_and_is_not_taken_is_charged_later() {
    // An actor waits for a reference of another shard. 1,600 messages
    // without it arrive one by one, each looked at once; then the one.
    let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
    let spent_with = |junk: i64| {
        let mut shard = shard();
        shard.trace_slices(true);
        let waiter = spawn(&mut shard, "told", &[]);
        assert_eq!(shard.send(waiter, &foreign), Ok(()));
        let mut records = settle(&mut shard);
        for n in 0..junk {
            assert_eq!(shard.send(waiter, &int(n)), Ok(()));
        }
        assert!(!shard.is_runnable());
        let wanted = tuple(vec![atom("data"), foreign.clone(), int(7)]);
        assert_eq!(shard.send(waiter, &wanted), Ok(()));
        records.extend(settle(&mut shard));
        assert!(ended(&shard, &records, waiter).is_some());
        spent(&records, waiter)
    };
    assert_eq!(spent_with(1_602) - spent_with(2), 100);
}

#[test]
fn a_turn_may_send_only_so_much() {
    for (config, count, expected) in [
        (
            Config {
                max_turn_messages: 5,
                ..Config::default()
            },
            5,
            End::Normal,
        ),
        (
            Config {
                max_turn_messages: 5,
                ..Config::default()
            },
            6,
            error("system_limit"),
        ),
        // An integer below 64 encodes to two bytes.
        (
            Config {
                max_turn_message_bytes: 9,
                ..Config::default()
            },
            4,
            End::Normal,
        ),
        (
            Config {
                max_turn_message_bytes: 9,
                ..Config::default()
            },
            5,
            error("system_limit"),
        ),
    ] {
        // To nobody: such messages are dropped at commit, and are held
        // until then all the same.
        let mut shard = shard_with(config);
        let nobody = pid(Id::new(SHARD, 999).expect("serial"));
        let sender = spawn(&mut shard, "flood", &[nobody, int(count)]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, sender), expected, "{count}");
    }
    // The count begins again with each turn.
    let mut shard = shard_with(Config {
        max_turn_messages: 1,
        ..Config::default()
    });
    let collector = spawn(&mut shard, "collect", &[int(20)]);
    let sender = spawn(
        &mut shard,
        "sender_turns",
        &[pid(collector), atom("a"), int(20)],
    );
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, sender), End::Normal);
    assert_eq!(collected(end_of(&shard, &records, collector)).len(), 20);
}

#[test]
fn what_an_actor_sends_itself_in_its_last_turn_must_fit_too() {
    for (count, expected) in [(3, End::Normal), (4, End::Other(Exit::MailboxFull))] {
        let mut shard = shard_with(Config {
            max_mailbox_messages: 3,
            ..Config::default()
        });
        let actor = spawn(&mut shard, "flood_self", &[int(count)]);
        let records = settle(&mut shard);
        assert_eq!(end_of(&shard, &records, actor), expected, "{count}");
    }
}

#[test]
fn a_reference_from_outside_that_the_shard_did_not_make_is_still_found() {
    // It names this shard, with a serial the shard has not reached.
    let made_up = Term::Reference(Id::new(SHARD, 100).expect("serial"));
    let mut shard = shard();
    let waiter = spawn(&mut shard, "wait_ref", core::slice::from_ref(&made_up));
    assert_eq!(shard.send(waiter, &int(1)), Ok(()));
    let wanted = tuple(vec![atom("it"), made_up]);
    assert_eq!(shard.send(waiter, &wanted), Ok(()));
    assert_eq!(shard.send(waiter, &int(2)), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), End::Exit(wanted));
}

#[test]
fn what_is_not_delivered_or_registered_adds_no_atom() {
    let mut shard = shard_with(Config {
        max_mailbox_messages: 1,
        max_message_bytes: 64,
        ..Config::default()
    });
    let gone = spawn(&mut shard, "poll", &[]);
    settle(&mut shard);
    let taker = spawn(&mut shard, "take", &[]);
    settle(&mut shard);
    assert_eq!(shard.send(taker, &int(1)), Ok(()));
    let atoms = shard.atoms().len();
    let fresh = |name: &str| tuple(vec![atom(name), binary(&[0; 8])]);
    assert_eq!(
        shard.send(gone, &fresh("never_seen_1")),
        Err(SendError::NoActor)
    );
    assert_eq!(
        shard.send(taker, &fresh("never_seen_2")),
        Err(SendError::MailboxFull)
    );
    let large = tuple(vec![atom("never_seen_3"), binary(&[0; 64])]);
    assert_eq!(shard.send(taker, &large), Err(SendError::SystemLimit));
    assert!(!shard.register("never_seen_4", gone));
    assert!(shard.register("taker", taker));
    assert!(!shard.register("never_seen_5", taker));
    assert_eq!(shard.atoms().len(), atoms + 1);
}

#[test]
fn a_message_from_outside_adds_all_its_atoms_or_none() {
    let mut shard = shard();
    let taker = spawn(&mut shard, "collect", &[int(2)]);
    settle(&mut shard);
    // One place is left in the table.
    let used = shard.atoms().len();
    *shard.atoms_mut() = {
        let mut table = ravm_core::atoms::AtomTable::new(used + 1);
        for index in 0..used {
            let name = shard.atoms().name(u32::try_from(index).expect("index"));
            table.intern(name.expect("name")).expect("room");
        }
        table
    };
    let two = tuple(vec![atom("never_seen_1"), atom("never_seen_2")]);
    assert_eq!(shard.send(taker, &two), Err(SendError::SystemLimit));
    assert_eq!(shard.atoms().len(), used);
    // So wherever in the message they are.
    let (first, second) = (atom("never_seen_1"), atom("never_seen_2"));
    let closure = ravm_format::term::Closure::new([0; 32], 0, vec![first.clone(), second.clone()])
        .expect("a closure");
    for inside in [
        list(vec![first.clone(), second.clone()]),
        Term::map(vec![(first, second)]).expect("a map"),
        Term::Closure(Box::new(closure)),
    ] {
        assert_eq!(shard.send(taker, &inside), Err(SendError::SystemLimit));
        assert_eq!(shard.atoms().len(), used);
    }
    // The same atom twice needs one place.
    let one = tuple(vec![atom("never_seen_2"), atom("never_seen_2")]);
    assert_eq!(shard.send(taker, &one), Ok(()));
    assert_eq!(shard.atoms().len(), used + 1);
}

#[test]
fn a_message_to_an_actor_that_has_ended_is_dropped() {
    let mut shard = shard();
    let gone = spawn(&mut shard, "poll", &[]);
    settle(&mut shard);
    assert_eq!(shard.send(gone, &int(1)), Err(SendError::NoActor));
    assert_eq!(shard.mailbox(gone), None);
}

fn timed_out() -> End {
    End::Exit(atom("timeout"))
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

#[test]
fn a_timeout_fires_when_the_shard_is_told_its_time_has_come() {
    let mut shard = shard();
    assert_eq!((shard.now(), shard.next_timer()), (0, None));
    let waiter = spawn(&mut shard, "wait", &[int(100)]);
    assert!(exits(&settle(&mut shard)).is_empty());
    assert_eq!(shard.next_timer(), Some(100));
    // Never early, and not by running.
    assert_eq!(shard.advance(99), 0);
    assert!(!shard.is_runnable());
    assert_eq!(shard.next_timer(), Some(100));
    assert_eq!(shard.advance(100), 1);
    assert_eq!(shard.next_timer(), None);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), timed_out());
}

#[test]
fn a_timeout_is_measured_from_the_commit_before_the_wait() {
    let mut shard = shard();
    assert_eq!(shard.advance(1_000), 0);
    let waiter = spawn(&mut shard, "wait_twice", &[int(50)]);
    settle(&mut shard);
    assert_eq!(shard.next_timer(), Some(1_050));
    // Told late: the second wait begins at the time the shard knows.
    assert_eq!(shard.advance(1_200), 1);
    assert!(exits(&settle(&mut shard)).is_empty());
    assert_eq!(shard.next_timer(), Some(1_250));
    assert_eq!(shard.advance(1_250), 1);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), End::Exit(atom("twice")));
}

#[test]
fn a_message_that_arrives_first_cancels_the_timeout() {
    let mut shard = shard();
    let waiter = spawn(&mut shard, "wait", &[int(100)]);
    settle(&mut shard);
    assert_eq!(shard.send(waiter, &int(7)), Ok(()));
    assert_eq!(shard.next_timer(), None);
    // The time comes before the actor has run: the message was first.
    assert_eq!(shard.advance(500), 0);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), End::Exit(int(7)));
}

#[test]
fn a_message_that_is_not_taken_does_not_cancel_the_timeout() {
    let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
    let mut shard = shard();
    let waiter = spawn(&mut shard, "wait_ref_for", &[foreign.clone(), int(100)]);
    settle(&mut shard);
    assert_eq!(shard.send(waiter, &int(7)), Ok(()));
    assert_eq!(shard.next_timer(), Some(100));
    assert!(!shard.is_runnable());
    // The one it waits for does.
    let mut other = shard_with(Config::default());
    let second = spawn(&mut other, "wait_ref_for", &[foreign.clone(), int(100)]);
    settle(&mut other);
    let wanted = tuple(vec![atom("it"), foreign]);
    assert_eq!(other.send(second, &wanted), Ok(()));
    assert_eq!(other.next_timer(), None);
    let records = settle(&mut other);
    assert_eq!(end_of(&other, &records, second), End::Exit(wanted));
    assert_eq!(shard.advance(100), 1);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), timed_out());
}

#[test]
fn timeouts_fire_in_the_order_of_their_times_and_then_of_their_actors() {
    let mut shard = shard();
    let waits = [30, 10, 20, 10];
    let actors: Vec<Id> = waits
        .iter()
        .map(|wait| spawn(&mut shard, "wait", &[int(*wait)]))
        .collect();
    settle(&mut shard);
    assert_eq!(shard.next_timer(), Some(10));
    // All at once: in the order of their times, not of their spawns.
    assert_eq!(shard.advance(1_000), 4);
    let records = settle(&mut shard);
    assert_eq!(
        exits(&records),
        [actors[1], actors[3], actors[2], actors[0]]
    );
    // Step by step, with a message between two of them.
    let mut shard = self::shard();
    let actors: Vec<Id> = waits
        .iter()
        .map(|wait| spawn(&mut shard, "wait", &[int(*wait)]))
        .collect();
    settle(&mut shard);
    assert_eq!(shard.advance(10), 2);
    assert_eq!(shard.next_timer(), Some(20));
    assert_eq!(shard.send(actors[0], &int(1)), Ok(()));
    assert_eq!(shard.advance(20), 1);
    let records = settle(&mut shard);
    assert_eq!(
        exits(&records),
        [actors[1], actors[3], actors[0], actors[2]]
    );
    assert_eq!(end_of(&shard, &records, actors[0]), End::Exit(int(1)));
    assert_eq!(shard.next_timer(), None);
}

#[test]
fn a_wait_without_an_end_or_without_a_wait_has_no_timer() {
    let mut shard = shard();
    spawn(&mut shard, "wait", &[atom("infinity")]);
    let poll = spawn(&mut shard, "wait", &[int(0)]);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, poll), timed_out());
    assert_eq!(shard.next_timer(), None);
    assert_eq!(shard.advance(u64::MAX), 0);
    assert_eq!(shard.actors(), 1);
}

#[test]
fn the_longest_timeout_is_a_time_like_another() {
    let mut shard = shard();
    assert_eq!(shard.advance(5), 0);
    let waiter = spawn(&mut shard, "wait", &[int(i64::from(u32::MAX))]);
    settle(&mut shard);
    let time = 5 + u64::from(u32::MAX);
    assert_eq!(shard.next_timer(), Some(time));
    assert_eq!(shard.advance(time - 1), 0);
    assert_eq!(shard.advance(time), 1);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), timed_out());
}

#[test]
fn the_time_of_a_shard_does_not_go_back() {
    let mut shard = shard();
    assert_eq!(shard.advance(100), 0);
    assert_eq!(shard.advance(40), 0);
    assert_eq!(shard.now(), 100);
    spawn(&mut shard, "wait", &[int(10)]);
    settle(&mut shard);
    assert_eq!(shard.next_timer(), Some(110));
}

#[test]
fn a_timeout_that_expires_during_the_search_fires_when_the_search_ends() {
    // The search of 2,000 messages takes many shard slices; the time is
    // told in the middle of it.
    let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
    let mut shard = shard_with(Config {
        actor_slice: 4,
        shard_slice: 4,
        ..Config::default()
    });
    let waiter = spawn(&mut shard, "wait_ref_for", &[foreign, int(10)]);
    for n in 0..2_000 {
        assert_eq!(shard.send(waiter, &int(n)), Ok(()));
    }
    for _ in 0..5 {
        assert_eq!(shard.run(), Progress::More);
    }
    assert_eq!(shard.next_timer(), None);
    assert_eq!(shard.advance(10), 0);
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), timed_out());
    assert_eq!(shard.next_timer(), None);
}

#[test]
fn a_search_that_ends_after_its_timeout_goes_on_in_the_same_slice() {
    // Two that search side by side, in slices of eight reductions. The
    // other is still at it when the first is through. The slices each
    // had when the first ended, of which it is told `timeout` `late`
    // after its time, if it has a time at all.
    let slices = |messages: i64, timeout: i64, late: Option<u64>| {
        let foreign = Term::Reference(Id::new(9, 5).expect("serial"));
        let mut shard = shard_with(Config {
            actor_slice: 8,
            shard_slice: 8,
            ..Config::default()
        });
        shard.trace_slices(true);
        let waiter = spawn(&mut shard, "wait_ref_for", &[foreign.clone(), int(timeout)]);
        let other = spawn(&mut shard, "wait_ref_for", &[foreign, int(1_000)]);
        for n in 0..messages {
            assert_eq!(shard.send(waiter, &int(n)), Ok(()));
        }
        for n in 0..4_000 {
            assert_eq!(shard.send(other, &int(n)), Ok(()));
        }
        let mut records = Vec::new();
        for _ in 0..10 {
            assert_eq!(shard.run(), Progress::More);
            records.extend(shard.take_records());
        }
        if let Some(late) = late {
            assert_eq!(shard.advance(10 + late), 0);
        }
        records.extend(settle(&mut shard));
        assert_eq!(end_of(&shard, &records, waiter), timed_out());
        let at = records
            .iter()
            .position(|record| matches!(record, Record::Exited { pid, .. } if *pid == waiter))
            .expect("it ended");
        records[..at]
            .iter()
            .filter_map(|record| match record {
                Record::Slice {
                    pid, reductions, ..
                } => Some((*pid == other, *reductions)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // An actor that does not wait at all goes on when its search ends, in
    // the slice that ended it if something is left of that. So does one
    // whose time came while it searched, at that time or after it: it
    // does not wait behind the other to be told. The searches end at
    // every place of a slice.
    for messages in 2_000..2_128 {
        let at_once = slices(messages, 0, None);
        assert_eq!(slices(messages, 10, Some(0)), at_once, "{messages}");
        assert_eq!(slices(messages, 10, Some(5)), at_once, "{messages}");
    }
}

#[test]
fn the_same_events_at_the_same_times_give_the_same_run() {
    // What happened, slice by slice, as text.
    fn run(slice: u64) -> Vec<String> {
        let mut shard = shard_with(Config {
            actor_slice: slice,
            ..Config::default()
        });
        shard.trace_slices(true);
        let mut log = Vec::new();
        let note = |shard: &mut Shard, log: &mut Vec<String>| {
            for record in settle(shard) {
                log.push(match &record {
                    Record::Slice {
                        pid, reductions, ..
                    } => format!("{pid:?} ran {reductions}"),
                    Record::Exited { pid, exit, remains } => {
                        format!("{pid:?} ended {:?}", end(shard, exit.clone(), remains))
                    }
                    other => format!("{other:?}"),
                });
            }
            log.push(format!("timer {:?}", shard.next_timer()));
        };
        let collector = spawn(&mut shard, "collect", &[int(3)]);
        let slow = spawn(&mut shard, "wait", &[int(70)]);
        let twice = spawn(&mut shard, "wait_twice", &[int(40)]);
        note(&mut shard, &mut log);
        for (time, message) in [(10, 1), (40, 2), (55, 3), (80, 4), (200, 5)] {
            log.push(format!("at {time}: {}", shard.advance(time)));
            for to in [collector, slow, twice] {
                log.push(format!("{:?}", shard.send(to, &int(message))));
            }
            note(&mut shard, &mut log);
        }
        log
    }
    let first = run(2_000);
    assert_eq!(first, run(2_000));
    assert!(first.iter().any(|line| line.contains("ended")));
    // Another slice is another run, with the same ends.
    let ends = |log: &[String]| -> Vec<String> {
        log.iter()
            .filter(|line| !line.contains("ran"))
            .cloned()
            .collect()
    };
    assert_eq!(ends(&first), ends(&run(3)));
}

#[test]
fn an_actor_that_still_looks_takes_a_message_that_came_after_its_time() {
    // Only an actor that waits has a timeout to fire. After two slices of
    // one reduction this one has committed at its receive, at time 0, and
    // has not looked into its mailbox yet.
    let at_its_receive = || {
        let mut shard = shard_with(Config {
            actor_slice: 1,
            shard_slice: 1,
            ..Config::default()
        });
        let waiter = spawn(&mut shard, "wait", &[int(100)]);
        assert_eq!(shard.run(), Progress::More);
        assert_eq!(shard.run(), Progress::More);
        assert_eq!(shard.next_timer(), None);
        assert_eq!(shard.advance(100), 0);
        (shard, waiter)
    };
    // Its time has passed: with nothing to take it times out, without
    // being told the time again.
    let (mut shard, waiter) = at_its_receive();
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), timed_out());
    assert_eq!(shard.next_timer(), None);
    // A message that comes after that time and before the search is
    // taken.
    let (mut shard, waiter) = at_its_receive();
    assert_eq!(shard.send(waiter, &int(7)), Ok(()));
    let records = settle(&mut shard);
    assert_eq!(end_of(&shard, &records, waiter), End::Exit(int(7)));
}
