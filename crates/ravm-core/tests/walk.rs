//! The class W instructions of contract 04: maps, binaries and the length
//! of a list. Each result is compared with a model on owned terms, and
//! every program is run in one piece, one reduction at a time and seven at
//! a time (`Vm::call`), which must agree.

mod common;

use std::collections::BTreeMap;

use common::vm::*;
use proptest::collection::vec;
use proptest::prelude::*;
use ravm_format::term::Term;

fn map(entries: &BTreeMap<Term, Term>) -> Term {
    Term::map(
        entries
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
    .expect("distinct keys")
}

fn bad() -> Res {
    error("badarg")
}

/// Keys of several types, from a domain small enough that equal keys are
/// common. `1` and `1.0` are different keys.
fn key() -> impl Strategy<Value = Term> {
    prop_oneof![
        (-4i64..4).prop_map(int),
        (-2i32..2).prop_map(|value| float(f64::from(value))),
        "[a-c]".prop_map(|name| atom(&name)),
        vec(0u8..2, 0..3).prop_map(|bytes| binary(&bytes)),
        vec(-1i64..2, 0..3).prop_map(|items| tuple(items.into_iter().map(int).collect())),
        vec(-1i64..2, 0..3).prop_map(|items| list(items.into_iter().map(int).collect())),
        Just(int(i64::MAX)),
        Just(int(i64::MIN)),
    ]
}

fn entries() -> impl Strategy<Value = BTreeMap<Term, Term>> {
    vec((key(), key()), 0..24).prop_map(|pairs| pairs.into_iter().collect())
}

fn ops() -> Vm {
    let mut vm = String::from("module m abi 1\n");
    for (name, arity) in [
        ("LENGTH", 1),
        ("MAP_PUT", 3),
        ("MAP_REMOVE", 2),
        ("MAP_TO_LIST", 1),
        ("MAP_FROM_LIST", 1),
        ("BINARY_CONCAT", 2),
        ("BINARY_SLICE", 3),
        ("BINARY_FROM_LIST", 1),
    ] {
        vm.push_str(&format!(
            "func {}/{arity} export locals 0 stack {arity}\n",
            name.to_lowercase()
        ));
        for slot in 0..arity {
            vm.push_str(&format!("    LOAD_LOCAL {slot}\n"));
        }
        vm.push_str(&format!("    {name}\n    RETURN\nend\n"));
    }
    vm.push_str(
        "func map_get/2 export locals 0 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    MAP_GET @absent
    MAKE_TUPLE 1
    RETURN
absent:
    ATOM absent
    RETURN
end
",
    );
    common::vm::vm(&[&vm])
}

/// A module whose `make/2n` makes a map of its `n` pairs of arguments.
fn maker(pairs: usize) -> Vm {
    let mut source = format!(
        "module m abi 1\nfunc make/{0} export locals 0 stack {1}\n",
        2 * pairs,
        (2 * pairs).max(1)
    );
    for slot in 0..2 * pairs {
        source.push_str(&format!("    LOAD_LOCAL {slot}\n"));
    }
    source.push_str(&format!("    MAKE_MAP {pairs}\n    RETURN\nend\n"));
    common::vm::vm(&[&source])
}

fn make(pairs: &[(Term, Term)]) -> Res {
    let arguments: Vec<Term> = pairs
        .iter()
        .flat_map(|(k, v)| [k.clone(), v.clone()])
        .collect();
    maker(pairs.len()).call("m", "make", &arguments)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..common::config() })]

    #[test]
    fn make_map_sorts_and_the_later_pair_wins(pairs in vec((key(), key()), 0..40)) {
        let model: BTreeMap<Term, Term> = pairs.iter().cloned().collect();
        prop_assert_eq!(make(&pairs), value(map(&model)));
    }

    #[test]
    fn map_from_list_gives_what_make_map_gives(pairs in vec((key(), key()), 0..40), cut in 1u64..9) {
        let vm = ops();
        let model: BTreeMap<Term, Term> = pairs.iter().cloned().collect();
        let listed = list(pairs.iter().map(|(k, v)| tuple(vec![k.clone(), v.clone()])).collect());
        prop_assert_eq!(vm.call("m", "map_from_list", std::slice::from_ref(&listed)), value(map(&model)));
        // However it is cut.
        let (result, _) = vm.sliced("m", "map_from_list", &[listed], 1 << 14, cut);
        prop_assert_eq!(result, value(map(&model)));
    }

    #[test]
    fn put_remove_get_and_to_list(entries in entries(), key in key(), new in key()) {
        let vm = ops();
        let old = map(&entries);

        let mut put = entries.clone();
        put.insert(key.clone(), new.clone());
        prop_assert_eq!(vm.call("m", "map_put", &[old.clone(), key.clone(), new]), value(map(&put)));

        let mut removed = entries.clone();
        removed.remove(&key);
        prop_assert_eq!(vm.call("m", "map_remove", &[old.clone(), key.clone()]), value(map(&removed)));

        let got = match entries.get(&key) {
            Some(found) => tuple(vec![found.clone()]),
            None => atom("absent"),
        };
        prop_assert_eq!(vm.call("m", "map_get", &[old.clone(), key]), value(got));

        let listed = entries.iter().map(|(k, v)| tuple(vec![k.clone(), v.clone()])).collect();
        prop_assert_eq!(vm.call("m", "map_to_list", &[old]), value(list(listed)));
    }

    #[test]
    fn binaries(a in vec(any::<u8>(), 0..40), b in vec(any::<u8>(), 0..40), start in 0usize..45, len in 0usize..45) {
        let vm = ops();
        let joined = [a.clone(), b.clone()].concat();
        prop_assert_eq!(vm.call("m", "binary_concat", &[binary(&a), binary(&b)]), value(binary(&joined)));

        let expected = match joined.get(start..start + len) {
            Some(bytes) => value(binary(bytes)),
            None => bad(),
        };
        let arguments = [binary(&joined), int(start as i64), int(len as i64)];
        prop_assert_eq!(vm.call("m", "binary_slice", &arguments), expected);

        let elements = list(a.iter().map(|byte| int(i64::from(*byte))).collect());
        prop_assert_eq!(vm.call("m", "binary_from_list", std::slice::from_ref(&elements)), value(binary(&a)));
        prop_assert_eq!(vm.call("m", "length", &[elements]), value(int(a.len() as i64)));
    }
}

#[test]
fn make_map_edges() {
    assert_eq!(make(&[]), value(map(&BTreeMap::new())));
    // The same key three times: the last value stays.
    let same = [
        (int(1), atom("a")),
        (int(1), atom("b")),
        (int(1), atom("c")),
    ];
    let expected = [(int(1), atom("c"))].into_iter().collect();
    assert_eq!(make(&same), value(map(&expected)));
    // An Integer and the Float equal to it in value are two keys.
    let mixed = [(float(1.0), atom("f")), (int(1), atom("i"))];
    assert_eq!(make(&mixed), value(map(&mixed.iter().cloned().collect())));
    // As many pairs as a function can take, in descending order, every
    // key twice.
    let pairs: Vec<(Term, Term)> = (0..127).rev().map(|n| (int(n / 2), int(n))).collect();
    let expected: BTreeMap<Term, Term> = pairs.iter().cloned().collect();
    assert_eq!(expected.len(), 64);
    assert_eq!(make(&pairs), value(map(&expected)));
}

#[test]
fn wrong_operands_raise_badarg() {
    let vm = ops();
    let empty = map(&BTreeMap::new());
    let pair = tuple(vec![int(1), int(2)]);
    for not_a_map in [int(1), Term::Nil, pair.clone(), list(vec![pair.clone()])] {
        let m = not_a_map.clone();
        assert_eq!(vm.call("m", "map_put", &[m.clone(), int(1), int(2)]), bad());
        assert_eq!(vm.call("m", "map_remove", &[m.clone(), int(1)]), bad());
        assert_eq!(vm.call("m", "map_get", &[m.clone(), int(1)]), bad());
        assert_eq!(vm.call("m", "map_to_list", &[m]), bad());
    }
    assert_eq!(
        vm.call("m", "map_to_list", std::slice::from_ref(&empty)),
        value(Term::Nil)
    );
    assert_eq!(
        vm.call("m", "map_from_list", &[Term::Nil]),
        value(empty.clone())
    );
    let triple = tuple(vec![int(1), int(2), int(3)]);
    for not_pairs in [
        int(1),
        empty.clone(),
        pair.clone(),
        list(vec![pair.clone(), int(1)]),
        list(vec![pair.clone(), triple]),
        list(vec![tuple(vec![int(1)])]),
        list(vec![list(vec![int(1), int(2)])]),
    ] {
        assert_eq!(vm.call("m", "map_from_list", &[not_pairs]), bad());
    }
    assert_eq!(
        vm.call("m", "map_remove", &[empty.clone(), int(1)]),
        value(empty)
    );

    let bytes = binary(b"hello");
    for not_a_binary in [int(1), Term::Nil, list(vec![int(104)]), atom("hello")] {
        let n = not_a_binary.clone();
        assert_eq!(
            vm.call("m", "binary_concat", &[n.clone(), bytes.clone()]),
            bad()
        );
        assert_eq!(
            vm.call("m", "binary_concat", &[bytes.clone(), n.clone()]),
            bad()
        );
        assert_eq!(vm.call("m", "binary_slice", &[n, int(0), int(0)]), bad());
    }
    for (start, len) in [
        (int(-1), int(1)),
        (int(0), int(-1)),
        (int(0), int(6)),
        (int(6), int(0)),
        (int(i64::MAX), int(1)),
        (int(1), int(i64::MAX)),
        (float(0.0), int(1)),
        (int(0), atom("all")),
    ] {
        let arguments = [bytes.clone(), start, len];
        assert_eq!(
            vm.call("m", "binary_slice", &arguments),
            bad(),
            "{arguments:?}"
        );
    }
    assert_eq!(
        vm.call("m", "binary_slice", &[bytes.clone(), int(5), int(0)]),
        value(binary(b""))
    );
    assert_eq!(
        vm.call("m", "binary_slice", &[bytes.clone(), int(1), int(3)]),
        value(binary(b"ell"))
    );

    assert_eq!(
        vm.call("m", "binary_from_list", &[Term::Nil]),
        value(binary(b""))
    );
    for element in [
        int(256),
        int(-1),
        float(1.0),
        atom("a"),
        Term::Nil,
        binary(b"a"),
    ] {
        // Wrong at the start, and wrong after many right ones.
        let mut elements: Vec<Term> = vec![element.clone()];
        assert_eq!(
            vm.call("m", "binary_from_list", &[list(elements.clone())]),
            bad()
        );
        elements = (0..100).map(|n| int(n % 256)).collect();
        elements.push(element);
        assert_eq!(vm.call("m", "binary_from_list", &[list(elements)]), bad());
    }
    for not_a_list in [int(1), bytes.clone(), pair.clone()] {
        let n = not_a_list.clone();
        assert_eq!(
            vm.call("m", "binary_from_list", std::slice::from_ref(&n)),
            bad()
        );
        assert_eq!(vm.call("m", "length", &[n]), bad());
    }
    assert_eq!(vm.call("m", "length", &[Term::Nil]), value(int(0)));
}

#[test]
fn large_operands_take_many_slices() {
    let vm = ops();
    let bytes: Vec<u8> = (0..8003u32).map(|n| (n % 251) as u8).collect();
    let numbers = list(bytes.iter().map(|byte| int(i64::from(*byte))).collect());
    let entries: BTreeMap<Term, Term> = (0..600).map(|n| (int(n), int(-n))).collect();
    let big = map(&entries);
    let room = 1 << 18;
    // With one reduction a slice, the slices count the reductions charged:
    // at least one for every 16 words, 16 cells or 3 entries.
    let slices = |function: &str, arguments: &[Term], expected: Term, least: u64| {
        let (result, slices) = vm.sliced("m", function, arguments, room, 1);
        assert_eq!(result, value(expected), "{function}");
        assert!(slices >= least, "{function}: {slices} slices");
    };
    slices("length", std::slice::from_ref(&numbers), int(8003), 500);
    slices("binary_from_list", &[numbers], binary(&bytes), 500 + 62);
    let twice = [bytes.clone(), bytes.clone()].concat();
    slices(
        "binary_concat",
        &[binary(&bytes), binary(&bytes)],
        binary(&twice),
        125,
    );
    slices(
        "binary_slice",
        &[binary(&twice), int(3), int(16000)],
        binary(&twice[3..16003]),
        125,
    );
    let mut put = entries.clone();
    put.insert(int(-1), atom("new"));
    slices(
        "map_put",
        &[big.clone(), int(-1), atom("new")],
        map(&put),
        75,
    );
    let mut removed = entries.clone();
    removed.remove(&int(300));
    slices("map_remove", &[big.clone(), int(300)], map(&removed), 75);
    let listed: Vec<Term> = entries
        .iter()
        .map(|(k, v)| tuple(vec![k.clone(), v.clone()]))
        .collect();
    slices("map_to_list", &[big], list(listed.clone()), 200);
    // 600 pairs: 38 for each of the two passes, 3 to number them, at least
    // 300 to write 1,201 words, and the comparisons of the sort.
    slices(
        "map_from_list",
        &[list(listed)],
        map(&entries),
        2 * 38 + 3 + 300 + 600,
    );

    let pairs: Vec<(Term, Term)> = (0..120).rev().map(|n| (int(n), int(n))).collect();
    let arguments: Vec<Term> = pairs
        .iter()
        .flat_map(|(k, v)| [k.clone(), v.clone()])
        .collect();
    let (result, slices) = maker(120).sliced("m", "make", &arguments, room, 1);
    assert_eq!(result, value(map(&pairs.into_iter().collect())));
    assert!(slices >= 400, "{slices} slices");
}

#[test]
fn a_key_that_is_a_large_term_is_compared_in_slices() {
    let vm = ops();
    let long = |last: i64| {
        let mut items: Vec<Term> = (0..3000).map(int).collect();
        items.push(int(last));
        list(items)
    };
    let entries: BTreeMap<Term, Term> = [(long(1), atom("one")), (long(2), atom("two"))]
        .into_iter()
        .collect();
    let (result, slices) = vm.sliced("m", "map_get", &[map(&entries), long(2)], 1 << 18, 50);
    assert_eq!(result, value(tuple(vec![atom("two")])));
    assert!(slices > 50, "{slices} slices");
}

#[test]
fn results_that_do_not_fit_end_with_heap_limit() {
    let vm = ops();
    let bytes = binary(&[7; 800]);
    // 101 words each; the result needs 201 more.
    assert_eq!(
        vm.limited("m", "binary_concat", &[bytes.clone(), bytes.clone()], 300),
        Res::HeapLimit
    );
    let entries: BTreeMap<Term, Term> = (0..50).map(|n| (int(n), int(n))).collect();
    // The map is 101 words; its list needs 250.
    assert_eq!(
        vm.limited("m", "map_to_list", &[map(&entries)], 300),
        Res::HeapLimit
    );
    assert_eq!(
        vm.limited("m", "map_put", &[map(&entries), int(-1), int(0)], 150),
        Res::HeapLimit
    );
    // 50 pairs in a list are 250 words; their map needs 101.
    let pairs = list((0..50).map(|n| tuple(vec![int(n), int(n)])).collect());
    assert_eq!(
        vm.limited("m", "map_from_list", &[pairs], 300),
        Res::HeapLimit
    );
}

#[test]
fn make_map_of_more_pairs_than_one_numbering_step() {
    // 600 pairs pushed by the code itself, keys descending, every key
    // three times: more than the 256 pairs numbered for one reduction.
    let mut source = String::from("module m abi 1\nfunc make/0 export locals 0 stack 1200\n");
    let mut expected = BTreeMap::new();
    for n in (0..600).rev() {
        source.push_str(&format!("    INT {}\n    INT {n}\n", n / 3));
        expected.insert(int(n / 3), int(n));
    }
    source.push_str("    MAKE_MAP 600\n    RETURN\nend\n");
    let vm = common::vm::vm(&[&source]);
    // The pair pushed last for each key has the smallest value.
    assert_eq!(expected.get(&int(5)), Some(&int(15)));
    assert_eq!(expected.len(), 200);
    assert_eq!(vm.call("m", "make", &[]), value(map(&expected)));
}
