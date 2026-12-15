//! Strategies shared by the property tests.
#![allow(dead_code)] // Each test file uses a part of this.

pub mod sim;
pub mod vm;

use proptest::collection::vec;
use proptest::prelude::*;
use ravm_format::term::{Closure, HASH_BYTES, Id, Term};

pub fn config() -> ProptestConfig {
    // No regression files: the Wasm test run has no file system.
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

pub fn id() -> impl Strategy<Value = Id> {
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

pub fn leaf() -> impl Strategy<Value = Term> {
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

pub fn term() -> impl Strategy<Value = Term> {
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
