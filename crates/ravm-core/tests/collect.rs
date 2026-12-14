//! The collector, seen from programs. That collecting at any point leaves
//! every result as it is, is checked by all the tests that use `Vm::call`:
//! it runs each program again with a collection asked for before every
//! slice. Here: memory stays bounded, sharing and the region from before
//! the turn are kept, and a collection is charged and can be cut.

mod common;

use common::vm::*;
use ravm_core::budget::Budget;
use ravm_core::interp::{Outcome, Process};
use ravm_format::term::Term;

const PROGRAMS: &str = "module g abi 1
const <<1,2,3,4,5,6,7,8,9>>
; spin(N, T): every round makes a new {N, Binary} and drops the old one.
func spin/2 export locals 0 stack 3
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 1
    SUB
    LOAD_LOCAL 0
    CONST 0
    MAKE_TUPLE 2
    TAIL_CALL spin/2
done:
    LOAD_LOCAL 1
    RETURN
end
; {X, X}, after making two words that nothing keeps.
func share/1 export locals 1 stack 2
    LOAD_LOCAL 0
    DUP
    MAKE_TUPLE 2
    STORE_LOCAL 1
    INT 9223372036854775807
    POP
    LOAD_LOCAL 1
    RETURN
end
func same/1 export locals 0 stack 1
    LOAD_LOCAL 0
    RETURN
end
; Builds a list without end.
func grow/1 export locals 0 stack 2
    INT 1
    LOAD_LOCAL 0
    CONS
    TAIL_CALL grow/1
end";

fn exported(process: &Process, atoms: &ravm_core::atoms::AtomTable, outcome: Outcome) -> Term {
    let Outcome::Returned(word) = outcome else {
        panic!("{outcome:?}");
    };
    process.arena().export(word, atoms).expect("a term")
}

#[test]
fn a_loop_that_allocates_runs_in_constant_memory() {
    let vm = vm(&[PROGRAMS]);
    // 200,000 rounds of six words each, in a process of 256 words.
    let limit = 256;
    let (mut process, atoms) = vm.start("g", "spin", &[int(200_000), Term::Nil], limit);
    let outcome = loop {
        let outcome = process.run(&vm.release, &atoms, &mut Budget::new(5_000));
        let held = process.arena().used() + process.stack_words() + 4 * process.depth();
        assert!(held <= limit, "{held} words held");
        if outcome != Outcome::Paused {
            break outcome;
        }
    };
    let expected = tuple(vec![int(1), binary(&[1, 2, 3, 4, 5, 6, 7, 8, 9])]);
    assert_eq!(exported(&process, &atoms, outcome), expected);
    assert!(
        process.collections() > 1000,
        "{} collections",
        process.collections()
    );

    // With room to spare it collects unasked, long before the limit.
    let (mut process, atoms) = vm.start("g", "spin", &[int(200_000), Term::Nil], 1 << 20);
    let outcome = process.run(&vm.release, &atoms, &mut Budget::unlimited());
    assert_eq!(exported(&process, &atoms, outcome), expected);
    assert!(
        process.collections() > 100,
        "{} collections",
        process.collections()
    );
    assert!(
        process.arena().used() < 10_000,
        "{} words",
        process.arena().used()
    );
}

#[test]
fn what_is_live_does_not_fit_ends_with_heap_limit() {
    let vm = vm(&[PROGRAMS]);
    let (mut process, atoms) = vm.start("g", "grow", &[Term::Nil], 300);
    let outcome = process.run(&vm.release, &atoms, &mut Budget::unlimited());
    assert_eq!(outcome, Outcome::HeapLimit);
    // It tried once, and did not try again when that freed nothing.
    assert_eq!(process.collections(), 1);
}

#[test]
fn a_term_referred_to_twice_is_copied_once() {
    let vm = vm(&[PROGRAMS]);
    let x = tuple((0..50).map(int).collect());
    let (mut process, atoms) = vm.start("g", "share", std::slice::from_ref(&x), 1 << 12);
    // X is 51 words. Six instructions: the pair (3 words) is made and kept
    // in a slot, and a boxed integer (2 words) is made and dropped.
    assert_eq!(
        process.run(&vm.release, &atoms, &mut Budget::new(6)),
        Outcome::Paused
    );
    assert_eq!(process.arena().used(), 51 + 3 + 2);
    process.request_collection();
    let outcome = process.run(&vm.release, &atoms, &mut Budget::unlimited());
    assert_eq!(process.collections(), 1);
    // X once, the pair, and nothing else.
    assert_eq!(process.arena().used(), 51 + 3);
    assert_eq!(
        exported(&process, &atoms, outcome),
        tuple(vec![x.clone(), x])
    );
}

#[test]
fn the_region_from_before_the_turn_stays() {
    let vm = vm(&[PROGRAMS]);
    let mut atoms = vm.atoms.clone();
    let module = vm
        .release
        .by_name(atoms.lookup("g").expect("atom"))
        .expect("module g");
    let spin = vm
        .release
        .module(module)
        .and_then(|m| m.function(atoms.lookup("spin")?, 2))
        .expect("spin/2");
    let kept = list((0..100).map(|n| tuple(vec![int(n), float(0.5)])).collect());

    let mut process = Process::new(SHARD, 1 << 12);
    let old = process.arena_mut().import(&kept, &mut atoms).expect("room");
    let rounds = process.arena_mut().integer(3_000).expect("room");
    assert!(process.begin_turn());
    let floor = process.floor();
    assert_eq!(floor, process.arena().used());
    process
        .start(&vm.release, module, spin, &[rounds, old])
        .expect("starts");

    let outcome = loop {
        process.request_collection();
        let outcome = process.run(&vm.release, &atoms, &mut Budget::new(11));
        // A turn cannot begin while a collection is cut, and nothing moves
        // the floor meanwhile.
        assert_eq!(process.floor(), floor);
        assert!(process.arena().used() >= floor);
        if outcome != Outcome::Paused {
            break outcome;
        }
    };
    assert!(process.collections() > 1000);
    // The same word still names the old term: it was not moved.
    assert_eq!(process.arena().export(old, &atoms), Some(kept));
    let expected = tuple(vec![int(1), binary(&[1, 2, 3, 4, 5, 6, 7, 8, 9])]);
    assert_eq!(exported(&process, &atoms, outcome), expected);
    // What the turn left is the result alone: a tuple and a binary.
    assert_eq!(process.arena().used() - floor, 6);
}

#[test]
fn a_collection_is_charged_and_can_be_cut() {
    let vm = vm(&[PROGRAMS]);
    // 20,000 cells whose elements are boxed: 80,000 live words.
    let big = list((0..20_000).map(|n| int(i64::MAX - n)).collect());
    let (mut process, atoms) = vm.start("g", "same", std::slice::from_ref(&big), 1 << 20);
    process.request_collection();
    let mut slices = 0u64;
    let outcome = loop {
        slices += 1;
        let outcome = process.run(&vm.release, &atoms, &mut Budget::new(1));
        if outcome != Outcome::Paused {
            break outcome;
        }
    };
    assert_eq!(process.collections(), 1);
    // Scanning alone is a reduction for every 16 words.
    assert!(slices > 80_000 / 16, "{slices} slices");
    assert_eq!(process.arena().used(), 80_000);
    assert_eq!(exported(&process, &atoms, outcome), big);
}

/// A tuple of 700 elements as a constant: 701 words.
fn with_large_constant(functions: &str) -> Vm {
    let elements: Vec<String> = (0..700).map(|n| n.to_string()).collect();
    let source = format!(
        "module h abi 1\nconst {{{}}}\n{functions}",
        elements.join(", ")
    );
    vm(&[&source])
}

#[test]
fn what_an_exception_drops_can_be_collected() {
    // The tuple is on the operand stack when DIV raises. The handler's call
    // needs 517 words for its frame, which fit only once the tuple is gone,
    // also when a collection that kept the tuple has just finished.
    let vm = with_large_constant(
        "func f/0 export locals 0 stack 3
try:
    CONST 0
    INT 1
    INT 0
    DIV
    SWAP
    POP
    RETURN
caught:
    CALL wide/0         ; the handler's first instruction: nothing has
    SWAP                ; completed since the exception
    POP
    SWAP
    POP
    RETURN
    handler @try @caught @caught
end
func wide/0 locals 512 stack 1
    ATOM fits
    RETURN
end",
    );
    assert_eq!(vm.limited("h", "f", &[], 1024), value(atom("fits")));
}

#[test]
fn a_turn_does_not_begin_inside_an_instruction() {
    let vm = with_large_constant(
        "func f/0 export locals 0 stack 1
    CONST 0
    SIZE
    RETURN
end",
    );
    let (mut process, atoms) = vm.start("h", "f", &[], 1 << 12);
    // The copy of the constant is cut.
    assert_eq!(
        process.run(&vm.release, &atoms, &mut Budget::new(10)),
        Outcome::Paused
    );
    assert!(process.arena().used() < 701);
    assert!(!process.begin_turn());
    assert_eq!(process.floor(), 0);
    // Between instructions a turn can begin: first when the copy is done.
    while !process.begin_turn() {
        assert_eq!(
            process.run(&vm.release, &atoms, &mut Budget::new(1)),
            Outcome::Paused
        );
    }
    assert_eq!(process.floor(), 701);
    process.request_collection();
    let outcome = process.run(&vm.release, &atoms, &mut Budget::unlimited());
    assert_eq!(exported(&process, &atoms, outcome), int(700));
}
