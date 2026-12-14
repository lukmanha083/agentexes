//! The interpreter against contract 04 §2.1–§2.7 and contract 05 §1.
//!
//! Every program is run twice: in one piece, and one reduction at a time.
//! Both must give the same result, which is how "a run can be stopped and
//! resumed at any instruction" is checked throughout.

use ravm_core::atoms::AtomTable;
use ravm_core::budget::Budget;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::{Class, Outcome, Process, StartError};
use ravm_core::word::Word;
use ravm_format::instr::Opcode;
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::Term;

const SHARD: u32 = 1;
const ROOM: usize = 1 << 16;

struct Vm {
    atoms: AtomTable,
    release: Release,
}

/// Assembles and loads the given modules.
fn vm(sources: &[&str]) -> Vm {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    for source in sources {
        let module = match assemble(source, DEFAULT_MAX_MODULE_BYTES) {
            Ok(module) => module,
            Err(error) => panic!("{error} ({:?})\n{source}", error.kind),
        };
        let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
        release.add(loaded).expect("a new name");
    }
    Vm { atoms, release }
}

#[derive(Debug, Clone, PartialEq)]
enum Res {
    Value(Term),
    Raised(Class, Term),
    HeapLimit,
    Unsupported(Opcode),
    Fault(&'static str),
}

fn error(reason: &str) -> Res {
    Res::Raised(Class::Error, atom(reason))
}

fn value(term: Term) -> Res {
    Res::Value(term)
}

fn int(value: i64) -> Term {
    Term::Integer(value)
}

fn float(value: f64) -> Term {
    Term::float(value).expect("a finite float")
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

fn tuple(elements: Vec<Term>) -> Term {
    Term::tuple(elements).expect("a tuple")
}

fn list(elements: Vec<Term>) -> Term {
    Term::list(elements)
}

fn binary(bytes: &[u8]) -> Term {
    Term::binary(bytes.to_vec()).expect("a binary")
}

impl Vm {
    /// Starts `module:function` on `arguments` in a process of `limit`
    /// words.
    fn start(
        &self,
        module: &str,
        function: &str,
        arguments: &[Term],
        limit: usize,
    ) -> (Process, AtomTable) {
        let mut atoms = self.atoms.clone();
        let mut process = Process::new(SHARD, limit);
        let words: Vec<Word> = arguments
            .iter()
            .map(|term| {
                process
                    .arena_mut()
                    .import(term, &mut atoms)
                    .expect("room for arguments")
            })
            .collect();
        let module = self
            .release
            .by_name(atoms.lookup(module).expect("module atom"))
            .expect("module");
        let name = atoms.lookup(function).expect("function atom");
        let arity = u8::try_from(arguments.len()).expect("few arguments");
        let function = self
            .release
            .module(module)
            .and_then(|m| m.function(name, arity))
            .expect("function");
        process
            .start(&self.release, module, function, &words)
            .expect("starts");
        (process, atoms)
    }

    /// Runs in slices of `slice` reductions; also returns how many slices.
    fn sliced(
        &self,
        module: &str,
        function: &str,
        arguments: &[Term],
        limit: usize,
        slice: u64,
    ) -> (Res, u64) {
        let (mut process, atoms) = self.start(module, function, arguments, limit);
        let mut slices = 0;
        loop {
            slices += 1;
            let export =
                |process: &Process, word| process.arena().export(word, &atoms).expect("a term");
            let result = match process.run(&self.release, &atoms, &mut Budget::new(slice)) {
                Outcome::Paused => continue,
                Outcome::Returned(word) => Res::Value(export(&process, word)),
                Outcome::Raised { class, reason } => Res::Raised(class, export(&process, reason)),
                Outcome::HeapLimit => Res::HeapLimit,
                Outcome::Unsupported(opcode) => Res::Unsupported(opcode),
                Outcome::Fault(what) => Res::Fault(what),
            };
            return (result, slices);
        }
    }

    /// Runs in one piece and one reduction at a time, and requires the same
    /// result.
    fn limited(&self, module: &str, function: &str, arguments: &[Term], limit: usize) -> Res {
        let (whole, slices) = self.sliced(module, function, arguments, limit, u64::MAX);
        assert_eq!(slices, 1, "an unlimited budget is not spent");
        let (stepped, _) = self.sliced(module, function, arguments, limit, 1);
        assert_eq!(
            stepped, whole,
            "{module}:{function} one reduction at a time"
        );
        let (chunked, _) = self.sliced(module, function, arguments, limit, 7);
        assert_eq!(
            chunked, whole,
            "{module}:{function} seven reductions at a time"
        );
        whole
    }

    fn call(&self, module: &str, function: &str, arguments: &[Term]) -> Res {
        self.limited(module, function, arguments, ROOM)
    }
}

/// A module `m` with one exported function per instruction name: each
/// loads its arguments and applies the instruction.
fn operators(names: &[(&str, usize)]) -> Vm {
    let mut source = String::from("module m abi 1\n");
    for (name, arity) in names {
        source.push_str(&format!(
            "func {}/{arity} export locals 0 stack {arity}\n",
            name.to_lowercase()
        ));
        for slot in 0..*arity {
            source.push_str(&format!("    LOAD_LOCAL {slot}\n"));
        }
        source.push_str(&format!("    {name}\n    RETURN\nend\n"));
    }
    vm(&[&source])
}

#[test]
fn the_example_of_contract_04() {
    let vm = vm(&["module m abi 1
func add1/1 export locals 0 stack 2
    LOAD_LOCAL 0
    INT 1
    ADD
    RETURN
end"]);
    assert_eq!(vm.call("m", "add1", &[int(41)]), value(int(42)));
    // ADD does not mix a Float with an Integer.
    assert_eq!(vm.call("m", "add1", &[float(1.5)]), error("badarith"));
    assert_eq!(vm.call("m", "add1", &[int(i64::MAX)]), error("badarith"));
    assert_eq!(vm.call("m", "add1", &[atom("one")]), error("badarith"));
}

#[test]
fn arithmetic() {
    let vm = operators(&[
        ("ADD", 2),
        ("SUB", 2),
        ("MUL", 2),
        ("DIV", 2),
        ("REM", 2),
        ("NEG", 1),
        ("INT_TO_FLOAT", 1),
        ("FLOAT_TO_INT", 1),
        ("BAND", 2),
        ("BOR", 2),
        ("BXOR", 2),
        ("BNOT", 1),
        ("BSL", 2),
        ("BSR", 2),
    ]);
    let (min, max) = (i64::MIN, i64::MAX);
    let ok = |function: &str, arguments: &[Term], expected: Term| {
        assert_eq!(
            vm.call("m", function, arguments),
            value(expected),
            "{function} {arguments:?}"
        );
    };
    let bad = |function: &str, arguments: &[Term]| {
        assert_eq!(
            vm.call("m", function, arguments),
            error("badarith"),
            "{function} {arguments:?}"
        );
    };
    ok("add", &[int(2), int(3)], int(5));
    ok("add", &[float(0.5), float(0.25)], float(0.75));
    ok("add", &[int(max - 1), int(1)], int(max));
    bad("add", &[int(max), int(1)]);
    bad("add", &[int(1), float(1.0)]);
    bad("add", &[float(1.0), int(1)]);
    bad("add", &[float(f64::MAX), float(f64::MAX)]);
    ok("sub", &[int(2), int(3)], int(-1));
    bad("sub", &[int(min), int(1)]);
    ok("sub", &[float(1.0), float(1.0)], float(0.0));
    ok("mul", &[int(-4), int(5)], int(-20));
    bad("mul", &[int(max), int(2)]);
    // A product that is −0.0 becomes +0.0.
    ok("mul", &[float(-1.0), float(0.0)], float(0.0));
    // Integer division rounds toward zero.
    ok("div", &[int(7), int(2)], int(3));
    ok("div", &[int(-7), int(2)], int(-3));
    ok("div", &[float(7.0), float(2.0)], float(3.5));
    bad("div", &[int(1), int(0)]);
    bad("div", &[float(1.0), float(0.0)]);
    bad("div", &[int(min), int(-1)]);
    // REM has the sign of the dividend.
    ok("rem", &[int(7), int(3)], int(1));
    ok("rem", &[int(-7), int(3)], int(-1));
    ok("rem", &[int(7), int(-3)], int(1));
    ok("rem", &[int(min), int(-1)], int(0));
    bad("rem", &[int(1), int(0)]);
    bad("rem", &[float(1.0), float(1.0)]);
    ok("neg", &[int(5)], int(-5));
    ok("neg", &[float(2.5)], float(-2.5));
    ok("neg", &[float(0.0)], float(0.0));
    bad("neg", &[int(min)]);
    bad("neg", &[atom("x")]);
    ok("int_to_float", &[int(3)], float(3.0));
    // 2^53 + 1 rounds to the nearest float, ties to even.
    ok(
        "int_to_float",
        &[int(9_007_199_254_740_993)],
        float(9_007_199_254_740_992.0),
    );
    bad("int_to_float", &[float(1.0)]);
    ok("float_to_int", &[float(2.9)], int(2));
    ok("float_to_int", &[float(-2.9)], int(-2));
    ok(
        "float_to_int",
        &[float(-9_223_372_036_854_775_808.0)],
        int(min),
    );
    bad("float_to_int", &[float(9_223_372_036_854_775_808.0)]);
    bad("float_to_int", &[float(1e300)]);
    bad("float_to_int", &[int(1)]);
    ok("band", &[int(0b1100), int(0b1010)], int(0b1000));
    ok("bor", &[int(0b1100), int(0b1010)], int(0b1110));
    ok("bxor", &[int(0b1100), int(0b1010)], int(0b0110));
    ok("bnot", &[int(0)], int(-1));
    bad("band", &[int(1), float(1.0)]);
    bad("bnot", &[float(1.0)]);
    ok("bsl", &[int(1), int(62)], int(1 << 62));
    ok("bsl", &[int(-1), int(63)], int(min));
    ok("bsl", &[int(0), int(63)], int(0));
    bad("bsl", &[int(1), int(63)]);
    bad("bsl", &[int(1), int(64)]);
    bad("bsl", &[int(1), int(-1)]);
    // BSR is an arithmetic shift.
    ok("bsr", &[int(-8), int(1)], int(-4));
    ok("bsr", &[int(min), int(63)], int(-1));
    bad("bsr", &[int(1), int(64)]);
}

#[test]
fn comparison() {
    let vm = operators(&[
        ("EQ", 2),
        ("NE", 2),
        ("LT", 2),
        ("LE", 2),
        ("GT", 2),
        ("GE", 2),
        ("NOT", 1),
    ]);
    let truth = |function: &str, a: Term, b: Term| match vm.call("m", function, &[a, b]) {
        Res::Value(term) if term == atom("true") => true,
        Res::Value(term) if term == atom("false") => false,
        other => panic!("{function}: {other:?}"),
    };
    // An Integer never equals a Float, and is the smaller on a tie.
    for (a, b, order) in [
        (int(1), int(1), 0),
        (int(1), float(1.0), -1),
        (float(1.0), int(1), 1),
        (int(1), atom("a"), -1),
        (atom("b"), atom("a"), 1),
        (list(vec![int(1), int(2)]), list(vec![int(1), int(2)]), 0),
        (list(vec![int(1)]), list(vec![int(1), int(2)]), -1),
        (tuple(vec![int(9)]), tuple(vec![int(1), int(1)]), -1),
        (binary(b"abc"), binary(b"abd"), -1),
        (Term::Nil, list(vec![Term::Nil]), -1),
    ] {
        let case = format!("{a:?} against {b:?}");
        assert_eq!(truth("eq", a.clone(), b.clone()), order == 0, "{case}");
        assert_eq!(truth("ne", a.clone(), b.clone()), order != 0, "{case}");
        assert_eq!(truth("lt", a.clone(), b.clone()), order < 0, "{case}");
        assert_eq!(truth("le", a.clone(), b.clone()), order <= 0, "{case}");
        assert_eq!(truth("gt", a.clone(), b.clone()), order > 0, "{case}");
        assert_eq!(truth("ge", a, b), order >= 0, "{case}");
    }
    assert_eq!(vm.call("m", "not", &[atom("true")]), value(atom("false")));
    assert_eq!(vm.call("m", "not", &[atom("false")]), value(atom("true")));
    assert_eq!(vm.call("m", "not", &[int(0)]), error("badarg"));
}

#[test]
fn a_comparison_of_large_terms_is_cut_into_slices() {
    let vm = operators(&[("EQ", 2)]);
    let long = |last: i64| {
        let mut elements: Vec<Term> = (0..2000).map(int).collect();
        elements.push(int(last));
        list(elements)
    };
    for (last, expected) in [(7, "true"), (8, "false")] {
        let arguments = [long(7), long(last)];
        let (result, slices) = vm.sliced("m", "eq", &arguments, ROOM, 100);
        assert_eq!(result, value(atom(expected)));
        // About two steps an element; far more than one slice.
        assert!(slices > 30, "{slices} slices");
    }
}

#[test]
fn stack_and_locals() {
    let vm = vm(&["module m abi 1
const {a, [1, 2.5], <<1,2,3>>}
func shuffle/2 export locals 1 stack 3
    ; slot 2 is a local: it starts as Nil
    LOAD_LOCAL 2
    IS_NIL @wrong
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SWAP                ; b a
    STORE_LOCAL 2       ; local := a
    DUP                 ; b b
    POP                 ; b
    LOAD_LOCAL 2        ; b a
    MAKE_TUPLE 2
    RETURN
wrong:
    ATOM wrong
    RETURN
end
func constant/0 export locals 0 stack 1
    CONST 0
    RETURN
end
func big/0 export locals 0 stack 1
    INT 9223372036854775807
    RETURN
end
func small/0 export locals 0 stack 1
    INT -1152921504606846976
    RETURN
end"]);
    assert_eq!(
        vm.call("m", "shuffle", &[int(1), int(2)]),
        value(tuple(vec![int(2), int(1)]))
    );
    let constant = tuple(vec![
        atom("a"),
        list(vec![int(1), float(2.5)]),
        binary(&[1, 2, 3]),
    ]);
    assert_eq!(vm.call("m", "constant", &[]), value(constant));
    assert_eq!(vm.call("m", "big", &[]), value(int(i64::MAX)));
    assert_eq!(vm.call("m", "small", &[]), value(int(-(1 << 60))));
}

#[test]
fn construction_and_access() {
    let vm = vm(&["module m abi 1
func set1/2 export locals 0 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SET_ELEMENT 1
    RETURN
end
func get1/1 export locals 0 stack 1
    LOAD_LOCAL 0
    GET_ELEMENT 1
    RETURN
end
func empty/0 export locals 0 stack 1
    MAKE_TUPLE 0
    RETURN
end"]);
    let pair = tuple(vec![atom("a"), atom("b")]);
    assert_eq!(
        vm.call("m", "set1", &[pair.clone(), int(7)]),
        value(tuple(vec![atom("a"), int(7)]))
    );
    assert_eq!(
        vm.call("m", "set1", &[tuple(vec![atom("a")]), int(7)]),
        error("badarg")
    );
    assert_eq!(
        vm.call("m", "set1", &[list(vec![int(1), int(2)]), int(7)]),
        error("badarg")
    );
    assert_eq!(
        vm.call("m", "get1", std::slice::from_ref(&pair)),
        value(atom("b"))
    );
    assert_eq!(
        vm.call("m", "get1", &[tuple(vec![atom("a")])]),
        error("badarg")
    );
    assert_eq!(vm.call("m", "get1", &[int(1)]), error("badarg"));
    assert_eq!(vm.call("m", "empty", &[]), value(tuple(vec![])));

    let vm = operators(&[
        ("CONS", 2),
        ("ATOM_TO_BINARY", 1),
        ("SIZE", 1),
        ("ELEMENT", 2),
        ("HEAD", 1),
        ("TAIL", 1),
        ("BINARY_AT", 2),
    ]);
    let ok = |function: &str, arguments: &[Term], expected: Term| {
        assert_eq!(
            vm.call("m", function, arguments),
            value(expected),
            "{function} {arguments:?}"
        );
    };
    let bad = |function: &str, arguments: &[Term]| {
        assert_eq!(
            vm.call("m", function, arguments),
            error("badarg"),
            "{function} {arguments:?}"
        );
    };
    ok("cons", &[int(1), Term::Nil], list(vec![int(1)]));
    ok(
        "cons",
        &[int(1), list(vec![int(2)])],
        list(vec![int(1), int(2)]),
    );
    // No improper lists.
    bad("cons", &[int(1), int(2)]);
    ok(
        "atom_to_binary",
        &[atom("héllo")],
        binary("héllo".as_bytes()),
    );
    bad("atom_to_binary", &[binary(b"x")]);
    ok("size", std::slice::from_ref(&pair), int(2));
    ok("size", &[binary(b"hello")], int(5));
    ok(
        "size",
        &[Term::map(vec![(int(1), int(2))]).expect("a map")],
        int(1),
    );
    // The length of a list is LENGTH, not SIZE.
    bad("size", &[list(vec![int(1)])]);
    bad("size", &[Term::Nil]);
    ok("element", &[pair.clone(), int(0)], atom("a"));
    ok("element", &[pair.clone(), int(1)], atom("b"));
    bad("element", &[pair.clone(), int(2)]);
    bad("element", &[pair.clone(), int(-1)]);
    bad("element", &[pair.clone(), float(0.0)]);
    bad("element", &[int(1), int(0)]);
    ok("head", &[list(vec![int(1), int(2)])], int(1));
    ok("tail", &[list(vec![int(1), int(2)])], list(vec![int(2)]));
    ok("tail", &[list(vec![int(1)])], Term::Nil);
    // Nil is not a List.
    bad("head", &[Term::Nil]);
    bad("tail", &[Term::Nil]);
    bad("head", &[pair]);
    ok("binary_at", &[binary(&[10, 20, 255]), int(2)], int(255));
    bad("binary_at", &[binary(&[10, 20, 255]), int(3)]);
    bad("binary_at", &[binary(&[10]), int(-1)]);
    bad("binary_at", &[int(1), int(0)]);
}

#[test]
fn type_tests_and_switches() {
    // Each test pops its operand, so the term is loaded again for the next.
    let tests = [
        ("IS_INT", "integer"),
        ("IS_FLOAT", "float"),
        ("IS_ATOM", "atom"),
        ("IS_NIL", "nil"),
        ("IS_LIST", "list"),
        ("IS_TUPLE", "tuple"),
        ("IS_MAP", "map"),
        ("IS_BINARY", "binary"),
        ("IS_PID", "pid"),
        ("IS_REF", "reference"),
        ("IS_CLOSURE", "closure"),
        ("IS_CAP", "capability"),
    ];
    let mut source = String::from("module m abi 1\nfunc type_of/1 export locals 0 stack 1\n");
    for (index, (test, name)) in tests.iter().enumerate() {
        source.push_str(&format!(
            "    LOAD_LOCAL 0\n    {test} @next{index}\n    ATOM {name}\n    RETURN\nnext{index}:\n"
        ));
    }
    source.push_str("    ATOM unknown\n    RETURN\nend\n");
    source.push_str(
        "func pair/1 export locals 0 stack 1
    LOAD_LOCAL 0
    TEST_ARITY 2 @no
    ATOM yes
    RETURN
no:
    ATOM no
    RETURN
end
func colour/1 export locals 0 stack 1
    LOAD_LOCAL 0
    SWITCH_ATOM red @r, green @g, blue @b, _ @other
r:
    INT 1
    RETURN
g:
    INT 2
    RETURN
b:
    INT 3
    RETURN
other:
    INT 0
    RETURN
end
func digit/1 export locals 0 stack 1
    LOAD_LOCAL 0
    SWITCH_INT -1 @minus, 0 @zero, 9223372036854775807 @max, _ @other
minus:
    ATOM minus
    RETURN
zero:
    ATOM zero
    RETURN
max:
    ATOM max
    RETURN
other:
    ATOM other
    RETURN
end
func truth/1 export locals 0 stack 1
    LOAD_LOCAL 0
    JUMP_IF_TRUE @yes
    LOAD_LOCAL 0
    JUMP_IF_FALSE @no
    ATOM neither
    RETURN
yes:
    ATOM yes
    RETURN
no:
    ATOM no
    RETURN
end
",
    );
    let vm = vm(&[&source]);
    let id = ravm_format::term::Id::new(SHARD, 5).expect("non-zero");
    let closure = ravm_format::term::Closure::new([0; 32], 0, vec![]).expect("a closure");
    for (term, name) in [
        (int(1), "integer"),
        (int(i64::MAX), "integer"),
        (float(1.0), "float"),
        (atom("a"), "atom"),
        (Term::Nil, "nil"),
        (list(vec![Term::Nil]), "list"),
        (tuple(vec![]), "tuple"),
        (Term::map(vec![]).expect("a map"), "map"),
        (binary(b""), "binary"),
        (Term::Pid(id), "pid"),
        (Term::Reference(id), "reference"),
        (Term::Closure(Box::new(closure)), "closure"),
        (Term::Capability(id), "capability"),
    ] {
        assert_eq!(
            vm.call("m", "type_of", std::slice::from_ref(&term)),
            value(atom(name)),
            "{term:?}"
        );
    }
    assert_eq!(
        vm.call("m", "pair", &[tuple(vec![int(1), int(2)])]),
        value(atom("yes"))
    );
    assert_eq!(
        vm.call("m", "pair", &[tuple(vec![int(1)])]),
        value(atom("no"))
    );
    assert_eq!(
        vm.call("m", "pair", &[list(vec![int(1), int(2)])]),
        value(atom("no"))
    );
    // The switch is by atom, whatever index the shard gave it.
    for (term, expected) in [
        (atom("red"), 1),
        (atom("green"), 2),
        (atom("blue"), 3),
        (atom("pink"), 0),
        (int(1), 0),
    ] {
        assert_eq!(vm.call("m", "colour", &[term]), value(int(expected)));
    }
    for (term, expected) in [
        (int(-1), "minus"),
        (int(0), "zero"),
        (int(i64::MAX), "max"),
        (int(5), "other"),
        (float(0.0), "other"),
        (atom("zero"), "other"),
    ] {
        assert_eq!(vm.call("m", "digit", &[term]), value(atom(expected)));
    }
    assert_eq!(vm.call("m", "truth", &[atom("true")]), value(atom("yes")));
    assert_eq!(vm.call("m", "truth", &[atom("false")]), value(atom("no")));
    assert_eq!(vm.call("m", "truth", &[int(1)]), error("badarg"));
}

const LOOPS: &str = "module loops abi 1
; fact(N) = N * fact(N - 1): not a tail call.
func fact/1 export locals 0 stack 3
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @one
    LOAD_LOCAL 0
    LOAD_LOCAL 0
    INT 1
    SUB
    CALL fact/1
    MUL
    RETURN
one:
    INT 1
    RETURN
end
; count(N, Acc) = count(N - 1, Acc + 1): a tail call.
func count/2 export locals 0 stack 3
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    INT 1
    SUB
    LOAD_LOCAL 1
    INT 1
    ADD
    TAIL_CALL count/2
done:
    LOAD_LOCAL 1
    RETURN
end
func forever/0 export locals 0 stack 1
    CALL forever/0
    RETURN
end
; Builds a list without end.
func grow/1 export locals 0 stack 2
    INT 1
    LOAD_LOCAL 0
    CONS
    TAIL_CALL grow/1
end";

#[test]
fn calls_and_returns() {
    let vm = vm(&[LOOPS]);
    assert_eq!(vm.call("loops", "fact", &[int(0)]), value(int(1)));
    assert_eq!(vm.call("loops", "fact", &[int(10)]), value(int(3_628_800)));
    assert_eq!(
        vm.call("loops", "fact", &[int(20)]),
        value(int(2_432_902_008_176_640_000))
    );
    // 21! does not fit 64 bits: the error comes up through 21 frames.
    assert_eq!(vm.call("loops", "fact", &[int(21)]), error("badarith"));
    assert_eq!(
        vm.call("loops", "count", &[int(1000), int(0)]),
        value(int(1000))
    );
}

#[test]
fn a_tail_call_loop_runs_in_constant_space() {
    let vm = vm(&[LOOPS]);
    // A million iterations in a process of 64 words.
    let (mut process, atoms) = vm.start("loops", "count", &[int(1_000_000), int(0)], 64);
    let (depth, words, used) = (
        process.depth(),
        process.stack_words(),
        process.arena().used(),
    );
    let result = loop {
        match process.run(&vm.release, &atoms, &mut Budget::new(50_000)) {
            Outcome::Paused => {
                assert_eq!(process.depth(), depth);
                assert!(process.stack_words() <= words + 3);
                assert_eq!(process.arena().used(), used);
            }
            outcome => break outcome,
        }
    };
    let Outcome::Returned(word) = result else {
        panic!("{result:?}")
    };
    assert_eq!(process.arena().export(word, &atoms), Some(int(1_000_000)));
    // The same loop as ordinary calls needs a frame for each iteration.
    assert_eq!(vm.limited("loops", "fact", &[int(15)], 64), Res::HeapLimit);
    assert_eq!(
        vm.limited("loops", "fact", &[int(15)], 1000),
        value(int(1_307_674_368_000))
    );
}

#[test]
fn memory_is_limited_for_frames_and_for_terms() {
    let vm = vm(&[LOOPS]);
    for limit in [0, 10, 100, 5000] {
        // Frames without end, though no frame holds a single term.
        if limit > 0 {
            assert_eq!(
                vm.limited("loops", "forever", &[], limit),
                Res::HeapLimit,
                "limit {limit}"
            );
        }
        // Terms without end, in one frame.
        if limit >= 10 {
            assert_eq!(
                vm.limited("loops", "grow", &[Term::Nil], limit),
                Res::HeapLimit,
                "limit {limit}"
            );
        }
    }
    // The limit covers both together and is never exceeded.
    let (mut process, atoms) = vm.start("loops", "grow", &[Term::Nil], 500);
    loop {
        let outcome = process.run(&vm.release, &atoms, &mut Budget::new(13));
        assert!(process.arena().used() + process.stack_words() <= 500);
        if outcome != Outcome::Paused {
            assert_eq!(outcome, Outcome::HeapLimit);
            // It stays finished.
            assert_eq!(
                process.run(&vm.release, &atoms, &mut Budget::new(13)),
                Outcome::HeapLimit
            );
            break;
        }
    }
}

#[test]
fn a_caller_keeps_its_stack_space_while_a_callee_runs() {
    // The caller has room for ten operands and uses it after the call; the
    // callee returns a term that takes two words of the arena. Those two
    // words must not come out of what the caller still needs.
    let dups = "    DUP\n".repeat(9);
    let pops = "    POP\n".repeat(9);
    let source = format!(
        "module m abi 1
func caller/0 export locals 0 stack 10
    CALL boxed/0
{dups}{pops}    RETURN
end
func boxed/0 locals 0 stack 1
    INT 9223372036854775807
    RETURN
end"
    );
    let vm = vm(&[&source]);
    let module = vm
        .release
        .by_name(vm.atoms.lookup("m").expect("atom"))
        .expect("module m");
    let caller = vm
        .release
        .module(module)
        .and_then(|m| m.function(vm.atoms.lookup("caller")?, 0))
        .expect("caller/0");
    let run = |limit: usize| {
        let mut process = Process::new(SHARD, limit);
        if process.start(&vm.release, module, caller, &[]).is_err() {
            return Outcome::HeapLimit;
        }
        loop {
            let outcome = process.run(&vm.release, &vm.atoms, &mut Budget::new(1));
            let held = process.arena().used() + process.stack_words() + 4 * process.depth();
            assert!(held <= limit, "{held} words held under a limit of {limit}");
            if outcome != Outcome::Paused {
                return outcome;
            }
        }
    };
    // Caller: 10 words and a frame of 4. Callee: 1 word and a frame of 4.
    // The result: 2 words. 21 in all, and not one less.
    for limit in 0..21 {
        assert_eq!(run(limit), Outcome::HeapLimit, "limit {limit}");
    }
    for limit in 21..30 {
        assert!(matches!(run(limit), Outcome::Returned(_)), "limit {limit}");
    }
}

#[test]
fn a_call_pays_for_the_frame_it_makes() {
    let vm = vm(&["module m abi 1
func small/0 export locals 0 stack 1
    CALL none/0
    RETURN
end
func large/0 export locals 0 stack 1
    CALL many/0
    RETURN
end
func large_tail/0 export locals 0 stack 1
    TAIL_CALL many/0
end
func none/0 locals 0 stack 1
    NIL
    RETURN
end
func many/0 locals 3200 stack 1
    NIL
    RETURN
end"]);
    let spent = |function: &str| {
        let (mut process, atoms) = vm.start("m", function, &[], ROOM);
        let mut budget = Budget::new(1_000_000);
        let outcome = process.run(&vm.release, &atoms, &mut budget);
        assert_eq!(outcome, Outcome::Returned(Word::NIL));
        1_000_000 - budget.left()
    };
    // CALL, NIL, RETURN, RETURN; and one reduction for every 16 words of
    // the frame of 3201.
    assert_eq!(spent("small"), 4);
    assert_eq!(spent("large"), 4 + 200);
    // A tail call is class S: a fixed charge.
    assert_eq!(spent("large_tail"), 3);
}

#[test]
fn calls_between_modules() {
    let vm = vm(&[
        "module a abi 1
func twice/1 export locals 0 stack 1
    LOAD_LOCAL 0
    CALL_EXT b:double/1
    TAIL_CALL_EXT b:double/1
end
func hidden/0 export locals 0 stack 1
    CALL_EXT b:private/0
    RETURN
end
func missing_function/0 export locals 0 stack 1
    TAIL_CALL_EXT b:nothing/0
end
func missing_arity/0 export locals 0 stack 2
    INT 1
    INT 2
    CALL_EXT b:double/2
    RETURN
end
func missing_module/0 export locals 0 stack 1
    CALL_EXT nowhere:f/0
    RETURN
end",
        "module b abi 1
func double/1 export locals 0 stack 2
    LOAD_LOCAL 0
    INT 2
    MUL
    RETURN
end
func private/0 locals 0 stack 1
    NIL
    RETURN
end",
    ]);
    assert_eq!(vm.call("a", "twice", &[int(5)]), value(int(20)));
    // Not exported, no such name, no such arity, no such module.
    for function in [
        "hidden",
        "missing_function",
        "missing_arity",
        "missing_module",
    ] {
        assert_eq!(vm.call("a", function, &[]), error("undef"), "{function}");
    }
}

#[test]
fn closures() {
    let vm = vm(&["module m abi 1
func add/2 locals 0 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    ADD
    RETURN
end
func three/3 locals 0 stack 3
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    MAKE_TUPLE 3
    RETURN
end
func adder/1 export locals 0 stack 1
    LOAD_LOCAL 0
    MAKE_CLOSURE add/2 1
    RETURN
end
; apply(N, X): (adder(N))(X)
func apply/2 export locals 0 stack 2
    LOAD_LOCAL 1
    LOAD_LOCAL 0
    CALL adder/1
    CALL_CLOSURE 1
    RETURN
end
func apply_tail/2 export locals 0 stack 2
    LOAD_LOCAL 1
    LOAD_LOCAL 0
    CALL adder/1
    TAIL_CALL_CLOSURE 1
end
; Captured terms come first: {a, b, X} from a closure over a and b.
func order/1 export locals 0 stack 3
    LOAD_LOCAL 0
    ATOM a
    ATOM b
    MAKE_CLOSURE three/3 2
    CALL_CLOSURE 1
    RETURN
end
func no_capture/0 export locals 0 stack 3
    INT 1
    INT 2
    MAKE_CLOSURE add/2 0
    CALL_CLOSURE 2
    RETURN
end
func not_a_closure/1 export locals 0 stack 2
    INT 1
    LOAD_LOCAL 0
    CALL_CLOSURE 1
    RETURN
end
func wrong_arity/0 export locals 0 stack 3
    INT 1
    INT 2
    INT 10
    MAKE_CLOSURE add/2 1
    CALL_CLOSURE 2
    RETURN
end
func call_given/1 export locals 0 stack 1
    LOAD_LOCAL 0
    CALL_CLOSURE 0
    RETURN
end"]);
    assert_eq!(vm.call("m", "apply", &[int(10), int(5)]), value(int(15)));
    assert_eq!(
        vm.call("m", "apply_tail", &[int(10), int(5)]),
        value(int(15))
    );
    assert_eq!(
        vm.call("m", "order", &[int(7)]),
        value(tuple(vec![atom("a"), atom("b"), int(7)]))
    );
    assert_eq!(vm.call("m", "no_capture", &[]), value(int(3)));
    assert_eq!(vm.call("m", "not_a_closure", &[int(1)]), error("badfun"));
    assert_eq!(
        vm.call("m", "not_a_closure", &[atom("add")]),
        error("badfun")
    );
    assert_eq!(vm.call("m", "wrong_arity", &[]), error("badarity"));
    // The error of the called function comes back through the closure.
    assert_eq!(
        vm.call("m", "apply", &[int(10), atom("x")]),
        error("badarith")
    );

    // Closures that arrive from outside may not fit their module.
    let hash = *ravm_format::rasm::assemble("module other abi 1", 1 << 20)
        .expect("assembles")
        .hash();
    let foreign = |module: [u8; 32], function: u32, captured: Vec<Term>| {
        let closure =
            ravm_format::term::Closure::new(module, function, captured).expect("a closure");
        Term::Closure(Box::new(closure))
    };
    // A module the release does not have.
    assert_eq!(
        vm.call("m", "call_given", &[foreign(hash, 0, vec![])]),
        error("undef")
    );
    let own = *vm.release.module(0).expect("module m").hash();
    // A function index past the end, and more captured terms than
    // parameters.
    assert_eq!(
        vm.call("m", "call_given", &[foreign(own, 99, vec![])]),
        error("badfun")
    );
    let too_many = vec![int(1), int(2), int(3)];
    assert_eq!(
        vm.call("m", "call_given", &[foreign(own, 0, too_many)]),
        error("badfun")
    );
    // add/2 with both arguments captured is callable with none.
    assert_eq!(
        vm.call("m", "call_given", &[foreign(own, 0, vec![int(1), int(2)])]),
        value(int(3))
    );
    assert_eq!(
        vm.call("m", "call_given", &[foreign(own, 0, vec![int(1)])]),
        error("badarity")
    );
}

const HANDLERS: &str = "module h abi 1
; {caught, Class, Reason} if dividing raises.
func safe_div/2 export locals 0 stack 3
try:
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    DIV
    RETURN
caught:
    STORE_LOCAL 1       ; the reason is on top
    STORE_LOCAL 0       ; then the class
    ATOM caught
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    MAKE_TUPLE 3
    RETURN
    handler @try @caught @caught
end
func raise/2 export locals 0 stack 3
    LOAD_LOCAL 0
    SWITCH_ATOM error @e, exit @x, throw @t, _ @e
e:
    LOAD_LOCAL 1
    RAISE error
x:
    LOAD_LOCAL 1
    RAISE exit
t:
    LOAD_LOCAL 1
    RAISE throw
end
; Calls raise/2 three frames down and catches what comes up. Slot 2 is
; set before the call and read in the handler.
func deep/2 export locals 1 stack 4
    ATOM kept
    STORE_LOCAL 2
try:
    INT 1               ; operands that the handler must not see
    INT 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CALL down/2
    STORE_LOCAL 0
    POP
    POP
    LOAD_LOCAL 0
    RETURN
caught:
    LOAD_LOCAL 2
    MAKE_TUPLE 3
    RETURN
    handler @try @caught @caught
end
func down/2 locals 0 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CALL raise/2
    RETURN
end
; The inner handler catches and raises again; the outer one sees it.
func nested/0 export locals 0 stack 3
outer:
inner:
    INT 1
    INT 0
    DIV
    RETURN
inner_caught:
    RERAISE
outer_caught:
    ATOM outer
    MAKE_TUPLE 3
    RETURN
    handler @inner @inner_caught @inner_caught
    handler @outer @outer_caught @outer_caught
end
; RERAISE with a class that is not one.
func bad_reraise/0 export locals 0 stack 2
    ATOM oops
    INT 1
    RERAISE
end
; A handler does not cover the code after its range.
func after/0 export locals 0 stack 2
try:
    NIL
    POP
done:
    INT 1
    INT 0
    DIV
    RETURN
caught:
    RERAISE
    handler @try @done @caught
end";

#[test]
fn exceptions_and_handlers() {
    let vm = vm(&[HANDLERS]);
    let caught =
        |class: &str, reason: Term| value(tuple(vec![atom("caught"), atom(class), reason]));
    assert_eq!(vm.call("h", "safe_div", &[int(6), int(3)]), value(int(2)));
    assert_eq!(
        vm.call("h", "safe_div", &[int(6), int(0)]),
        caught("error", atom("badarith"))
    );

    // Uncaught: each class comes out as it was raised.
    let reason = tuple(vec![atom("why"), int(1)]);
    for (name, class) in [
        ("error", Class::Error),
        ("exit", Class::Exit),
        ("throw", Class::Throw),
    ] {
        let result = vm.call("h", "raise", &[atom(name), reason.clone()]);
        assert_eq!(result, Res::Raised(class, reason.clone()));
        // Caught three frames up: the operand stack was emptied, the class
        // and the reason were pushed, and the slot kept its value.
        let result = vm.call("h", "deep", &[atom(name), reason.clone()]);
        assert_eq!(
            result,
            value(tuple(vec![atom(name), reason.clone(), atom("kept")]))
        );
    }
    let outer = tuple(vec![atom("error"), atom("badarith"), atom("outer")]);
    assert_eq!(vm.call("h", "nested", &[]), value(outer));
    assert_eq!(vm.call("h", "bad_reraise", &[]), error("badarg"));
    assert_eq!(vm.call("h", "after", &[]), error("badarith"));
}

#[test]
fn unwinding_is_charged_by_the_frame() {
    // Both go N frames down; one raises at the bottom, the other returns.
    let body = |name: &str, bottom: &str| {
        format!(
            "func {name}/1 export locals 0 stack 2
    LOAD_LOCAL 0
    INT 0
    EQ
    JUMP_IF_TRUE @bottom
    LOAD_LOCAL 0
    INT 1
    SUB
    CALL {name}/1
    RETURN
bottom:
    ATOM bottom
    {bottom}
end
"
        )
    };
    let source = format!(
        "module m abi 1\n{}{}",
        body("fall", "RAISE error"),
        body("rise", "RETURN")
    );
    let vm = vm(&[&source]);
    let slices = |function: &str, depth: i64| vm.sliced("m", function, &[int(depth)], ROOM, 1).1;
    assert_eq!(vm.call("m", "fall", &[int(30)]), error("bottom"));
    assert_eq!(vm.call("m", "rise", &[int(30)]), value(atom("bottom")));
    // One reduction at a time, slices count reductions. A frame more costs
    // the same whether it is left by RETURN or removed by an exception:
    // removing a frame is one reduction, not free.
    let returning = slices("rise", 31) - slices("rise", 30);
    assert_eq!(slices("fall", 31) - slices("fall", 30), returning);
    assert_eq!(slices("fall", 61) - slices("fall", 60), returning);
}

#[test]
fn instructions_not_run_yet_are_reported() {
    let vm = vm(&["module m abi 1
func me/0 export locals 0 stack 1
    SELF
    RETURN
end
func length/1 export locals 0 stack 1
    LOAD_LOCAL 0
    LENGTH
    RETURN
end"]);
    assert_eq!(vm.call("m", "me", &[]), Res::Unsupported(Opcode::SelfPid));
    assert_eq!(
        vm.call("m", "length", &[Term::Nil]),
        Res::Unsupported(Opcode::Length)
    );
}

#[test]
fn starting_a_process() {
    let vm = vm(&[LOOPS]);
    let module = vm
        .release
        .by_name(vm.atoms.lookup("loops").expect("atom"))
        .expect("module");
    let count = vm
        .release
        .module(module)
        .and_then(|m| m.function(vm.atoms.lookup("count")?, 2));
    let count = count.expect("count/2");
    let one = Word::small_int(1).expect("small");

    let mut process = Process::new(SHARD, ROOM);
    assert_eq!(
        process.start(&vm.release, 9, 0, &[]),
        Err(StartError::Undefined)
    );
    assert_eq!(
        process.start(&vm.release, module, 99, &[]),
        Err(StartError::Undefined)
    );
    assert_eq!(
        process.start(&vm.release, module, count, &[one]),
        Err(StartError::BadArg)
    );
    // A word that is not a term of the process.
    let stray = {
        let mut other = Process::new(SHARD, ROOM);
        other.arena_mut().tuple(&[]).expect("room")
    };
    assert_eq!(
        process.start(&vm.release, module, count, &[one, stray]),
        Err(StartError::BadArg)
    );
    // Running before starting is a fault, not a panic.
    assert!(matches!(
        process.run(&vm.release, &vm.atoms, &mut Budget::new(5)),
        Outcome::Fault(_)
    ));
    assert_eq!(
        process.start(&vm.release, module, count, &[one, one]),
        Ok(())
    );
    assert_eq!(
        process.start(&vm.release, module, count, &[one, one]),
        Err(StartError::Started)
    );
    let outcome = process.run(&vm.release, &vm.atoms, &mut Budget::unlimited());
    assert_eq!(
        outcome,
        Outcome::Returned(Word::small_int(2).expect("small"))
    );
    // The result stays, and the process cannot be started again.
    assert_eq!(
        process.run(&vm.release, &vm.atoms, &mut Budget::unlimited()),
        outcome
    );
    assert_eq!(
        process.start(&vm.release, module, count, &[one, one]),
        Err(StartError::Started)
    );
    assert_eq!((process.depth(), process.stack_words()), (0, 0));

    // A first frame that does not fit.
    let mut tiny = Process::new(SHARD, 3);
    assert_eq!(
        tiny.start(&vm.release, module, count, &[one, one]),
        Err(StartError::HeapLimit)
    );
}

#[test]
fn a_constant_is_copied_in_slices() {
    let elements: Vec<String> = (0..500).map(|i| i.to_string()).collect();
    let source = format!(
        "module m abi 1\nconst [{}]\nfunc big/0 export locals 0 stack 1\n    CONST 0\n    RETURN\nend",
        elements.join(", ")
    );
    let vm = vm(&[&source]);
    let expected = list((0..500).map(int).collect());
    let (result, slices) = vm.sliced("m", "big", &[], ROOM, 20);
    assert_eq!(result, value(expected.clone()));
    assert!(slices > 50, "{slices} slices");
    assert_eq!(vm.call("m", "big", &[]), value(expected));
    // Too large for the process: memory runs out part of the way through.
    assert_eq!(vm.limited("m", "big", &[], 300), Res::HeapLimit);
}
