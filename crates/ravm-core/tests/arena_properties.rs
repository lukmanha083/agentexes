//! Property tests for terms in an arena (contract 01 §6).

use proptest::collection::vec;
use proptest::prelude::*;
use ravm_core::arena::{Arena, BuildError};
use ravm_core::atoms::AtomTable;
use ravm_format::term::{Closure, HASH_BYTES, Id, Term};

fn config() -> ProptestConfig {
    // No regression files: the Wasm test run has no file system.
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn id() -> impl Strategy<Value = Id> {
    // Shard 1 is the arena's own shard in these tests, so both forms of a
    // Pid occur; serials reach past what fits in a word.
    (
        0u32..3,
        prop_oneof![1u64..1000, (u64::MAX - 1000)..=u64::MAX],
    )
        .prop_filter_map("serial 0 is never issued", |(shard, serial)| {
            Id::new(shard, serial)
        })
}

fn leaf() -> impl Strategy<Value = Term> {
    prop_oneof![
        any::<i64>().prop_map(Term::Integer),
        // Integers around the edge of the small range.
        ((1i64 << 60) - 3..(1i64 << 60) + 3).prop_map(Term::Integer),
        (-(1i64 << 60) - 3..-(1i64 << 60) + 3).prop_map(Term::Integer),
        any::<f64>().prop_filter_map("finite, not -0.0", Term::float),
        "[a-z]{1,6}|ok|true|error".prop_filter_map("an atom", |name| Term::atom(&name)),
        Just(Term::Nil),
        vec(any::<u8>(), 0..20).prop_filter_map("a binary", Term::binary),
        id().prop_map(Term::Pid),
        id().prop_map(Term::Reference),
        id().prop_map(Term::Capability),
    ]
}

fn term() -> impl Strategy<Value = Term> {
    leaf().prop_recursive(5, 48, 6, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..6).prop_filter_map("a tuple", Term::tuple),
            vec(inner.clone(), 0..6).prop_map(Term::list),
            // Equal keys make `Term::map` refuse; those cases are dropped.
            vec((inner.clone(), inner.clone()), 0..5).prop_filter_map("distinct keys", Term::map),
            (any::<[u8; HASH_BYTES]>(), any::<u32>(), vec(inner, 0..4)).prop_filter_map(
                "a closure",
                |(module, function, captured)| {
                    Closure::new(module, function, captured).map(|c| Term::Closure(Box::new(c)))
                }
            ),
        ]
    })
}

proptest! {
    #![proptest_config(config())]

    /// A term built in an arena reads back equal.
    #[test]
    fn import_then_export_is_the_identity(term in term()) {
        let mut atoms = AtomTable::default();
        let mut arena = Arena::new(1, 1 << 20);
        let word = arena.import(&term, &mut atoms).expect("room");
        prop_assert_eq!(arena.export(word, &atoms), Some(term));
    }

    /// Terms built earlier are not disturbed by terms built later: an arena
    /// only grows.
    #[test]
    fn earlier_terms_survive_later_ones(first in term(), second in term()) {
        let mut atoms = AtomTable::default();
        let mut arena = Arena::new(1, 1 << 20);
        let first_word = arena.import(&first, &mut atoms).expect("room");
        let used = arena.used();
        let second_word = arena.import(&second, &mut atoms).expect("room");
        prop_assert!(arena.used() >= used);
        prop_assert_eq!(arena.export(first_word, &atoms), Some(first));
        prop_assert_eq!(arena.export(second_word, &atoms), Some(second));
    }

    /// Under any limit, building either succeeds within the limit or
    /// reports `heap_limit`; it never exceeds the limit and never panics.
    #[test]
    fn the_limit_is_never_exceeded(term in term(), limit in 0usize..200) {
        let mut atoms = AtomTable::default();
        let mut arena = Arena::new(1, limit);
        match arena.import(&term, &mut atoms) {
            Ok(word) => prop_assert_eq!(arena.export(word, &atoms), Some(term)),
            Err(error) => {
                prop_assert_eq!(error, BuildError::HeapLimit);
                // A failed build leaves nothing behind.
                prop_assert_eq!(arena.used(), 0);
            }
        }
        prop_assert!(arena.used() <= limit);
    }
}
