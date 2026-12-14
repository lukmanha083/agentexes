//! Property tests for the three guarantees of RTF (contract 02 §1) and for
//! the term order (contract 01 §3).

use std::cmp::Ordering;

use proptest::collection::vec;
use proptest::prelude::*;
use ravm_format::rtf::{Context, DecodeOptions, decode_document, encode_document};
use ravm_format::term::{Closure, Id, Term, compare};

const ANY: usize = usize::MAX;

fn id() -> impl Strategy<Value = Id> {
    (any::<u32>(), 1..=u64::MAX).prop_filter_map("serial is never 0", |(shard, serial)| {
        Id::new(shard, serial)
    })
}

fn leaf() -> impl Strategy<Value = Term> {
    prop_oneof![
        any::<i64>().prop_map(Term::Integer),
        // Small integers and floats near each other exercise the mixed order.
        (-4i64..4).prop_map(Term::Integer),
        (-8i32..8).prop_filter_map("finite", |n| Term::float(f64::from(n) / 2.0)),
        any::<f64>().prop_filter_map("finite and not -0.0", Term::float),
        "[a-c]{1,3}".prop_filter_map("atom", |name| Term::atom(&name)),
        id().prop_map(Term::Reference),
        id().prop_map(Term::Pid),
        id().prop_map(Term::Capability),
        Just(Term::Nil),
        vec(any::<u8>(), 0..6).prop_filter_map("binary", Term::binary),
    ]
}

fn map_of(mut pairs: Vec<(Term, Term)>) -> Term {
    pairs.sort_by(|a, b| compare(&a.0, &b.0));
    pairs.dedup_by(|a, b| a.0 == b.0);
    Term::map(pairs).expect("keys are distinct after dedup")
}

fn term() -> impl Strategy<Value = Term> {
    leaf().prop_recursive(4, 48, 5, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..5).prop_filter_map("tuple", Term::tuple),
            vec(inner.clone(), 0..5).prop_map(Term::list),
            vec((inner.clone(), inner.clone()), 0..4).prop_map(map_of),
            (any::<[u8; 32]>(), any::<u32>(), vec(inner, 0..3)).prop_filter_map(
                "closure",
                |(module, function, captured)| {
                    Closure::new(module, function, captured).map(|c| Term::Closure(Box::new(c)))
                }
            ),
        ]
    })
}

fn encode(term: &Term) -> Vec<u8> {
    encode_document(term, Context::Storage, ANY).expect("storage accepts every term")
}

fn decode(bytes: &[u8]) -> Result<Term, ravm_format::rtf::DecodeError> {
    decode_document(bytes, &DecodeOptions::new(Context::Storage, ANY))
}

fn config() -> ProptestConfig {
    // No regression files: the Wasm test run has no file system.
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn decoding_inverts_encoding(term in term()) {
        let bytes = encode(&term);
        prop_assert_eq!(decode(&bytes), Ok(term));
    }

    /// Unique: terms are equal exactly when their encodings are.
    #[test]
    fn equal_terms_have_equal_encodings(a in term(), b in term()) {
        prop_assert_eq!(a == b, encode(&a) == encode(&b));
        prop_assert_eq!(encode(&a.clone()), encode(&a));
    }

    /// Strict: whatever the decoder accepts is the encoding of what it
    /// returned. Mutating a valid document reaches far more accepted inputs
    /// than random bytes would.
    #[test]
    fn accepted_input_is_canonical(
        term in term(),
        edits in vec((any::<prop::sample::Index>(), any::<u8>()), 0..3),
        cut in any::<prop::sample::Index>(),
        truncate in any::<bool>(),
    ) {
        let mut bytes = encode(&term);
        for (position, value) in edits {
            let position = position.index(bytes.len());
            bytes[position] = value;
        }
        if truncate {
            bytes.truncate(cut.index(bytes.len() + 1));
        }
        if let Ok(decoded) = decode(&bytes) {
            prop_assert_eq!(encode(&decoded), bytes);
        }
    }

    /// The version byte is supplied, so that every case reaches the term
    /// parser instead of stopping at `bad_version`.
    #[test]
    fn arbitrary_bytes_never_panic(body in vec(any::<u8>(), 0..64)) {
        let mut bytes = vec![ravm_format::rtf::VERSION];
        bytes.extend(body);
        if let Ok(decoded) = decode(&bytes) {
            prop_assert_eq!(encode(&decoded), bytes);
        }
    }

    #[test]
    fn the_order_is_total_and_consistent(a in term(), b in term(), c in term()) {
        prop_assert_eq!(compare(&a, &b), compare(&b, &a).reverse());
        prop_assert_eq!(compare(&a, &a), Ordering::Equal);
        if compare(&a, &b) != Ordering::Greater && compare(&b, &c) != Ordering::Greater {
            prop_assert_ne!(compare(&a, &c), Ordering::Greater);
        }
    }
}
