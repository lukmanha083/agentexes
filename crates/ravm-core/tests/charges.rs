//! What the actor instructions charge (specification §9.3), measured as
//! differences between runs so that only the charge in question is left.

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Priority, Progress, Record, Shard};
use ravm_core::store::MemoryStore;
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

const PROGRAMS: &str = "module c abi 1
const #{}

func idle/0 export locals 0 stack 1
    NIL
    RETURN
end

; N times: two operands, dropped.
func pops/1 export locals 0 stack 3
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    SELF
    INT 7
    POP
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    NIL
    RETURN
end

; N times: the release the actor is of, said again, and dropped with
; another operand.
func rebinds/1 export locals 0 stack 3
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    SELF
    INT 0
    REBIND
    POP
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    NIL
    RETURN
end

; N times: the same two operands, sent.
func sends/1 export locals 0 stack 3
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    SELF
    INT 7
    SEND
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    NIL
    RETURN
end

; N times: an integer sent to To.
func sends_to/2 export locals 0 stack 3
loop:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 7
    SEND
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
done:
    NIL
    RETURN
end

; Sends itself N integers, then takes them one by one, a turn for each.
func gets/1 export locals 1 stack 3
    LOAD_LOCAL 0
    STORE_LOCAL 1
send:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @take
    SELF
    INT 7
    SEND
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @send
take:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @done
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @take
done:
    NIL
    RETURN
end

; N times: the four operands of a spawn, dropped.
func drops/1 export locals 0 stack 5
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    ATOM c
    ATOM idle
    NIL
    CONST 0
    POP
    POP
    POP
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    NIL
    RETURN
end

; N times: a spawn of an actor without arguments.
func spawns/1 export locals 0 stack 5
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    ATOM c
    ATOM idle
    NIL
    CONST 0
    SPAWN
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    NIL
    RETURN
end

; Sends itself Before integers, a message with a new reference, and
; After integers, and then takes the one with the reference.
func middle/2 export locals 1 stack 3
    MAKE_REF
    STORE_LOCAL 2
before:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @mark
    SELF
    INT 7
    SEND
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @before
mark:
    SELF
    ATOM mark
    LOAD_LOCAL 2
    MAKE_TUPLE 2
    SEND
after:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @take
    SELF
    INT 7
    SEND
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @after
take:
    LOAD_LOCAL 2
    ATOM infinity
    RECEIVE_REF @none
    POP
none:
    NIL
    RETURN
end

; A list of N integers, built and kept, then given to a monitored child.
; Built in this frame, so that nothing is given back before the spawn.
func heavy/1 export locals 1 stack 5
    NIL
    STORE_LOCAL 1
build:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @built
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CONS
    STORE_LOCAL 1
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @build
built:
    ATOM c
    ATOM held
    LOAD_LOCAL 1
    NIL
    CONS
    CONST 0
    SPAWN_MONITOR
    POP
    NIL
    RETURN
end

func held/1 export locals 0 stack 1
    NIL
    RETURN
end

; Spawns c:waits on [N, 0] under Options, and returns.
func boss/2 export locals 2 stack 5
    ATOM c
    ATOM waits
    LOAD_LOCAL 0
    INT 0
    NIL
    CONS
    CONS
    LOAD_LOCAL 1
    SPAWN
    RETURN
end

; Takes N messages, a turn for each, with one more local than it has
; arguments.
func waits/2 export locals 3 stack 3
loop:
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @done
    POP
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    NIL
    RETURN
end
";

/// The reductions charged to a child that takes `turns` messages, one
/// in a turn, in a shard over a store: durable or not.
fn turns(turns: i64, durable: bool) -> u64 {
    let module = assemble(PROGRAMS, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    let mut atoms = AtomTable::default();
    let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
    let mut release = Release::new();
    release.add(loaded).expect("one module");
    let store = Box::new(MemoryStore::new());
    let mut shard = Shard::open(SHARD, Config::default(), atoms, release, store).expect("opens");
    shard.trace_slices(true);
    let atom = |name: &str| Term::atom(name).expect("an atom");
    let options = Term::map(vec![(
        atom("durable"),
        atom(if durable { "true" } else { "false" }),
    )])
    .expect("a map");
    let (module, boss) = (
        shard.atoms().lookup("c").expect("module atom"),
        shard.atoms().lookup("boss").expect("function atom"),
    );
    let boss = shard
        .spawn(
            module,
            boss,
            &[Term::Integer(turns), options],
            Priority::Normal,
        )
        .expect("spawns");
    let (mut child, mut charged, mut ended) = (None, 0, false);
    let mut sent = 0;
    loop {
        let progress = shard.run();
        for record in shard.take_records() {
            match record {
                Record::Spawned {
                    pid,
                    parent: Some(parent),
                    ..
                } if parent == boss => child = Some(pid),
                Record::Slice {
                    pid,
                    reductions,
                    beyond,
                } if Some(pid) == child => charged += reductions + beyond,
                Record::Exited { pid, exit, .. } if Some(pid) == child => {
                    ended = exit.committed();
                }
                _ => {}
            }
        }
        match progress {
            Progress::More => continue,
            Progress::Idle => {}
            Progress::Stopped => panic!("the store failed"),
        }
        if sent == turns {
            assert!(ended, "the child did not end well");
            return charged;
        }
        shard
            .send(child.expect("a child"), &Term::Integer(7))
            .expect("sent");
        sent += 1;
    }
}

fn shard(config: Config) -> Shard {
    let module = assemble(PROGRAMS, DEFAULT_MAX_MODULE_BYTES)
        .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind));
    let mut atoms = AtomTable::default();
    let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
    let mut release = Release::new();
    release.add(loaded).expect("one module");
    Shard::new(SHARD, config, atoms, release)
}

/// The reductions charged to the actor that runs `function`, and whether
/// it ended as a turn that commits does.
fn cost_with(config: Config, function: &str, arguments: &[i64]) -> (u64, bool) {
    let arguments: Vec<Term> = arguments.iter().map(|n| Term::Integer(*n)).collect();
    cost_of(config, function, &arguments)
}

/// The same, of a function whose arguments are any terms.
fn cost_of(config: Config, function: &str, arguments: &[Term]) -> (u64, bool) {
    let mut shard = shard(config);
    shard.trace_slices(true);
    let module = shard.atoms().lookup("c").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    let actor = shard
        .spawn(module, function, arguments, Priority::Normal)
        .expect("spawns");
    let mut charged = 0;
    let mut committed = false;
    loop {
        let progress = shard.run();
        for record in shard.take_records() {
            match record {
                Record::Slice {
                    pid,
                    reductions,
                    beyond,
                } if pid == actor => charged += reductions + beyond,
                Record::Exited { pid, exit, .. } if pid == actor => committed = exit.committed(),
                _ => {}
            }
        }
        if progress == Progress::Idle {
            return (charged, committed);
        }
    }
}

fn cost(function: &str, arguments: &[i64]) -> u64 {
    let (charged, committed) = cost_with(Config::default(), function, arguments);
    assert!(committed, "{function} did not end well");
    charged
}

/// What one more round of the loop of `function` costs.
fn each(function: &str) -> u64 {
    let (few, many) = (cost(function, &[100]), cost(function, &[300]));
    assert_eq!((many - few) % 200, 0, "{function} is not linear");
    (many - few) / 200
}

#[test]
fn a_rebind_costs_one() {
    // `REBIND` between the two operands and the two `POP`s: one
    // instruction more, and nothing for what it does at the commit.
    assert_eq!(each("rebinds"), each("pops") + 1);
}

#[test]
fn a_send_costs_its_encoding_and_ten() {
    // `SEND` in place of two `POP`s: one instruction less, the integer's
    // encoding as RTF (2 for the term), and 10 for the message itself.
    assert_eq!(each("sends") + 1, each("pops") + 2 + 10);
}

#[test]
fn a_send_to_another_shard_costs_what_a_send_costs() {
    // The record it becomes at the commit is the shard's work, as a
    // message put in a mailbox is: nothing of it is charged to the
    // sender, which pays for the encoding and the 10 as for any send.
    let each = |to: Id| {
        let cost = |count: i64| {
            let arguments = [Term::Pid(to), Term::Integer(count)];
            let (charged, committed) = cost_of(Config::default(), "sends_to", &arguments);
            assert!(committed);
            charged
        };
        let more = cost(300) - cost(100);
        assert_eq!(more % 200, 0, "a send to {to:?} is not linear");
        more / 200
    };
    let nobody = Id::new(SHARD, 900).expect("a serial");
    let far = Id::new(SHARD + 1, 1).expect("a serial");
    assert_eq!(each(far), each(nobody));
    assert_eq!(each(far), self::each("sends"));
}

#[test]
fn a_message_taken_costs_its_decoding_and_ten() {
    // Besides sending it: the 11 other instructions of the loop that
    // takes it and the comparison of its `EQ`, 2 for `RECEIVE` (reached,
    // and gone on), 1 for the step of the search that finds it at the
    // front, 2 to decode the integer, and 10 for the message itself.
    assert_eq!(each("gets"), each("sends") + 11 + 1 + 2 + 1 + 2 + 10);
}

#[test]
fn a_spawn_costs_its_first_frame_and_sixty_four() {
    // `SPAWN` and `POP` in place of four `POP`s: two instructions less.
    // The child has no arguments, and its first frame is less than 16
    // words, so what is left is the 64 of an actor.
    assert_eq!(each("spawns") + 2, each("drops") + 64);
}

#[test]
fn a_message_taken_from_the_middle_costs_one_for_sixteen_moved() {
    // Taking it from behind 1,600 others costs the same search whatever
    // comes after it; with 1,600 after it as well, 1,600 messages are
    // moved to close the gap. The sends cancel out.
    let behind = cost("middle", &[1_600, 1_600]) - cost("middle", &[1_600, 0]);
    let front = cost("middle", &[0, 1_600]) - cost("middle", &[0, 0]);
    assert_eq!(behind - front, 1_600 / 16);
    // The shorter side is what moves.
    let short = cost("middle", &[160, 1_600]) - cost("middle", &[160, 0]);
    assert_eq!(short - front, 160 / 16);
}

#[test]
fn a_spawn_monitor_that_finds_no_room_for_its_result_has_not_paid_for_the_copy() {
    // The list of 2,000 cells takes 4,000 words and costs more than 2,000
    // reductions to copy to the child. Whatever room is left beside it,
    // the copy is paid for once: with no room for the result the spawn
    // collects first, and with none after that the actor ends.
    let roomy = cost("heavy", &[2_000]);
    let mut ended_without_room = 0;
    for actor_words in 4_000..4_120 {
        let config = Config {
            actor_words,
            ..Config::default()
        };
        let (charged, committed) = cost_with(config, "heavy", &[2_000]);
        if committed {
            // A collection of the 4,000 words costs some hundreds.
            assert!(charged < roomy + 1_000, "{actor_words} words: {charged}");
        } else {
            ended_without_room += 1;
            assert!(charged < roomy, "{actor_words} words: {charged}");
        }
    }
    assert!(ended_without_room > 0 && ended_without_room < 120);
}

#[test]
fn a_durable_turn_costs_its_continuation_and_ninety_six() {
    // Twenty more turns of each kind. A durable one ends with its
    // continuation written and read again: for this actor, with one
    // frame and three slots that hold integers, that is 31 by the
    // charges of the frame, the head and RTF (specification §9.3). The
    // 96 are for the rows and the memory that the shard makes of it.
    let each = |durable| turns(30, durable) - turns(10, durable);
    assert_eq!(each(true), each(false) + 20 * (31 + 96));
}
