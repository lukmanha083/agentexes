//! The arena codec for RTF against the one-call codec of `ravm-format`
//! (contract 02): the same documents accepted and rejected, the same
//! bytes, the same errors, and the same result wherever the work is cut.

mod common;

use common::{config, term};
use proptest::collection::vec;
use proptest::prelude::*;
use ravm_core::arena::Arena;
use ravm_core::atoms::{AtomTable, PRE_REGISTERED};
use ravm_core::budget::{Budget, Step};
use ravm_core::rtf::{Decode, DecodeFailure, Encode, EncodeError};
use ravm_core::word::Word;
use ravm_format::rtf::{self, Context, DecodeError, DecodeOptions, conformance};
use ravm_format::term::Term;

const SHARD: u32 = 1;
const ROOM: usize = 1 << 20;
const LIMIT: usize = 1 << 16;
const CONTEXTS: [Context; 4] = [
    Context::Storage,
    Context::Channel,
    Context::External,
    Context::Constant,
];
/// Slices that cut the work at every step, at odd places, and not at all.
const SLICES: [u64; 4] = [1, 3, 50, u64::MAX];

/// Encodes in slices of `slice` reductions; with the result, what was
/// charged in all.
fn encode(
    arena: &Arena,
    atoms: &AtomTable,
    mut state: Encode,
    slice: u64,
) -> (Result<Vec<u8>, EncodeError>, u64) {
    let mut charged = 0;
    loop {
        let mut budget = Budget::new(slice);
        let step = state.run(arena, atoms, &mut budget);
        charged += slice - budget.left() + budget.overdrawn();
        match step {
            Ok(Step::Done(bytes)) => return (Ok(bytes), charged),
            Ok(Step::Paused) => assert!(budget.is_spent(), "paused with budget left"),
            Err(error) => return (Err(error), charged),
        }
    }
}

/// Decodes in slices of `slice` reductions.
fn decode(
    input: &[u8],
    arena: &mut Arena,
    atoms: &mut AtomTable,
    mut state: Decode,
    slice: u64,
) -> (Result<Word, DecodeFailure>, u64) {
    let mut charged = 0;
    loop {
        let mut budget = Budget::new(slice);
        let step = state.run(input, arena, atoms, &mut budget);
        charged += slice - budget.left() + budget.overdrawn();
        match step {
            Ok(Step::Done(word)) => return (Ok(word), charged),
            Ok(Step::Paused) => assert!(budget.is_spent(), "paused with budget left"),
            Err(error) => return (Err(error), charged),
        }
    }
}

/// What the one-call encoder says, in the arena encoder's words.
fn expected(term: &Term, context: Context, limit: usize) -> Result<Vec<u8>, EncodeError> {
    rtf::encode_document(term, context, limit).map_err(|error| match error {
        rtf::EncodeError::ForbiddenType => EncodeError::ForbiddenType,
        rtf::EncodeError::TooLarge => EncodeError::TooLarge,
    })
}

/// Decodes `input` with both decoders, in every slicing, and requires the
/// same answer. A rejection must leave the arena and the table untouched.
fn agree(input: &[u8], context: Context, limit: usize, table: &AtomTable, document: bool) {
    let options = DecodeOptions::new(context, limit).with_atoms(table);
    let reference = if document {
        rtf::decode_document(input, &options)
    } else {
        rtf::decode_term(input, &options)
    };
    let mut charges = Vec::new();
    for slice in SLICES {
        let mut arena = Arena::new(SHARD, ROOM);
        let mut atoms = table.clone();
        // Something of the owner's is in the arena already.
        let kept = arena.tuple(&[Word::NIL]).expect("room");
        let used = arena.used();
        let state = if document {
            Decode::document(context, limit)
        } else {
            Decode::term(context, limit)
        };
        let (result, charged) = decode(input, &mut arena, &mut atoms, state, slice);
        charges.push(charged);
        match (&reference, result) {
            (Ok(term), Ok(word)) => {
                assert_eq!(arena.export(word, &atoms).as_ref(), Some(term));
                // Nothing of a document's atoms is left in a temporary
                // form: the term encodes to the input again.
                let state = if document {
                    Encode::document(word, context, limit)
                } else {
                    Encode::term(word, context, limit)
                };
                let (bytes, _) = encode(&arena, &atoms, state, slice);
                assert_eq!(bytes.as_deref(), Ok(input));
            }
            (Err(error), Err(failure)) => {
                assert_eq!(failure, DecodeFailure::Rejected(*error), "{input:02X?}");
                assert_eq!(arena.used(), used, "a rejected document left words");
                assert_eq!(atoms.len(), table.len(), "a rejected document left atoms");
            }
            (reference, result) => {
                panic!("{context:?} {input:02X?}: {reference:?} against {result:?}")
            }
        }
        assert!(arena.export(kept, &atoms).is_some());
    }
    // Where the work is cut changes what is charged only by what a cut
    // step pays again: never less than the uncut run.
    let uncut = charges[SLICES.len() - 1];
    assert!(
        charges.iter().all(|charged| *charged >= uncut),
        "{charges:?}"
    );
}

#[test]
fn conformance_vectors_encode_and_decode() {
    for (term, document) in conformance::vectors() {
        let mut atoms = AtomTable::default();
        let mut arena = Arena::new(SHARD, ROOM);
        let word = arena.import(&term, &mut atoms).expect("room");
        for slice in SLICES {
            let state = Encode::document(word, Context::Storage, LIMIT);
            let (bytes, _) = encode(&arena, &atoms, state, slice);
            assert_eq!(bytes.as_ref(), Ok(&document), "{term:?}");
        }
        agree(
            &document,
            Context::Storage,
            LIMIT,
            &AtomTable::default(),
            true,
        );
    }
}

#[test]
fn each_error_has_its_witness() {
    for (document, error) in conformance::REJECTED {
        let mut arena = Arena::new(SHARD, ROOM);
        let mut atoms = AtomTable::default();
        let state = Decode::document(Context::Storage, LIMIT);
        let (result, _) = decode(document, &mut arena, &mut atoms, state, u64::MAX);
        assert_eq!(
            result,
            Err(DecodeFailure::Rejected(*error)),
            "{document:02X?}"
        );
        agree(
            document,
            Context::Storage,
            LIMIT,
            &AtomTable::default(),
            true,
        );
    }
}

#[test]
fn a_new_atom_is_added_only_when_the_document_is_accepted() {
    let before = AtomTable::default().len();
    // {fresh, fresh, other} and then a byte too many.
    let good = [
        0x01, 0x08, 0x03, 0x03, 0x05, b'f', b'r', b'e', b's', b'h', 0x03, 0x05, b'f', b'r', b'e',
        b's', b'h', 0x03, 0x01, b'z',
    ];
    let mut bad = good.to_vec();
    bad.push(0x09);
    for slice in SLICES {
        let mut arena = Arena::new(SHARD, ROOM);
        let mut atoms = AtomTable::default();
        let state = Decode::document(Context::Storage, LIMIT);
        let (result, _) = decode(&bad, &mut arena, &mut atoms, state, slice);
        assert_eq!(
            result,
            Err(DecodeFailure::Rejected(DecodeError::TrailingBytes))
        );
        assert_eq!(atoms.len(), before);
        assert_eq!(atoms.lookup("fresh"), None);

        let state = Decode::document(Context::Storage, LIMIT);
        let (result, _) = decode(&good, &mut arena, &mut atoms, state, slice);
        let word = result.expect("accepted");
        assert_eq!(atoms.len(), before + 2);
        let fresh = Term::atom("fresh").expect("atom");
        let other = Term::atom("z").expect("atom");
        let term = Term::tuple(vec![fresh.clone(), fresh, other]).expect("tuple");
        assert_eq!(arena.export(word, &atoms), Some(term));
    }
}

#[test]
fn a_document_that_is_one_new_atom() {
    let document = [0x01, 0x03, 0x03, b'n', b'e', b'w'];
    for slice in SLICES {
        let mut arena = Arena::new(SHARD, ROOM);
        let mut atoms = AtomTable::default();
        let state = Decode::document(Context::Channel, LIMIT);
        let (result, _) = decode(&document, &mut arena, &mut atoms, state, slice);
        let word = result.expect("accepted");
        assert_eq!(Some(word), atoms.lookup("new").map(Word::atom));
    }
}

#[test]
fn outside_input_cannot_add_an_atom_and_a_full_table_takes_none() {
    let fresh = [0x01, 0x03, 0x03, b'n', b'e', b'w'];
    let known = [0x01, 0x03, 0x02, b'o', b'k'];
    agree(
        &fresh,
        Context::External,
        LIMIT,
        &AtomTable::default(),
        true,
    );
    agree(
        &known,
        Context::External,
        LIMIT,
        &AtomTable::default(),
        true,
    );
    // Room for one atom more, and the document has two.
    let table = AtomTable::new(PRE_REGISTERED.len() + 1);
    let two = [0x01, 0x08, 0x02, 0x03, 0x01, b'p', 0x03, 0x01, b'q'];
    let same = [0x01, 0x08, 0x02, 0x03, 0x01, b'p', 0x03, 0x01, b'p'];
    for context in [Context::Storage, Context::Channel] {
        agree(&fresh, context, LIMIT, &table, true);
        agree(&two, context, LIMIT, &table, true);
        agree(&same, context, LIMIT, &table, true);
    }
    let mut arena = Arena::new(SHARD, ROOM);
    let mut atoms = table.clone();
    let state = Decode::document(Context::Storage, LIMIT);
    let (result, _) = decode(&two, &mut arena, &mut atoms, state, 1);
    assert_eq!(result, Err(DecodeFailure::Rejected(DecodeError::AtomLimit)));
}

#[test]
fn a_term_that_does_not_fit_the_arena_is_not_a_bad_document() {
    // A list of 300 integers needs 600 words.
    let mut document = vec![0x01, 0x0A, 0xAC, 0x02];
    for _ in 0..300 {
        document.extend([0x01, 0x02]);
    }
    for slice in SLICES {
        let mut arena = Arena::new(SHARD, 256);
        let mut atoms = AtomTable::default();
        let state = Decode::document(Context::Storage, LIMIT);
        let (result, _) = decode(&document, &mut arena, &mut atoms, state, slice);
        assert_eq!(result, Err(DecodeFailure::HeapLimit));
        assert_eq!(arena.used(), 0);
    }
    agree(
        &document,
        Context::Storage,
        LIMIT,
        &AtomTable::default(),
        true,
    );
}

#[test]
fn a_count_reserves_nothing() {
    // A map that announces 2^32 - 1 pairs and a list that announces 2^63
    // elements, with one byte behind them.
    let map = [0x01, 0x0B, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F, 0x09];
    let list = [
        0x01, 0x0A, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01, 0x09,
    ];
    for document in [&map[..], &list[..]] {
        let mut arena = Arena::new(SHARD, ROOM);
        let mut atoms = AtomTable::default();
        let state = Decode::document(Context::Storage, LIMIT);
        let (result, charged) = decode(document, &mut arena, &mut atoms, state, 1);
        assert_eq!(result, Err(DecodeFailure::Rejected(DecodeError::Truncated)));
        assert!(charged <= 2, "{charged}");
    }
}

#[test]
fn a_decoder_that_has_ended_does_not_run_again() {
    let mut arena = Arena::new(SHARD, ROOM);
    let mut atoms = AtomTable::default();
    let mut state = Decode::document(Context::Storage, LIMIT);
    let mut budget = Budget::new(100);
    let first = state.run(&[0x01, 0x09], &mut arena, &mut atoms, &mut budget);
    assert!(matches!(first, Ok(Step::Done(word)) if word.is_nil()));
    let again = state.run(&[0x01, 0x09], &mut arena, &mut atoms, &mut budget);
    assert_eq!(again.err(), Some(DecodeFailure::Fault));
}

#[test]
fn an_encoder_that_has_ended_does_not_run_again() {
    let mut atoms = AtomTable::default();
    let mut arena = Arena::new(SHARD, ROOM);
    let pid = Term::Pid(ravm_format::term::Id::new(2, 9).expect("serial"));
    let term = Term::tuple(vec![Term::Nil, pid, Term::Nil]).expect("tuple");
    let word = arena.import(&term, &mut atoms).expect("room");
    let mut budget = Budget::new(100);
    let mut state = Encode::document(word, Context::External, LIMIT);
    let first = state.run(&arena, &atoms, &mut budget);
    assert_eq!(first.err(), Some(EncodeError::ForbiddenType));
    let again = state.run(&arena, &atoms, &mut budget);
    assert_eq!(again.err(), Some(EncodeError::ForbiddenType));
    let mut state = Encode::document(word, Context::Storage, LIMIT);
    assert!(matches!(
        state.run(&arena, &atoms, &mut budget),
        Ok(Step::Done(_))
    ));
    let again = state.run(&arena, &atoms, &mut budget);
    assert_eq!(again.err(), Some(EncodeError::NotATerm));
}

#[test]
fn deep_nesting_is_paid_for_on_the_way_out_and_held_to_the_arena() {
    // 50,000 lists of one element, one inside the other, around Nil.
    let depth = 50_000;
    let mut document = vec![0x01];
    for _ in 0..depth {
        document.extend([0x0A, 0x01]);
    }
    document.push(0x09);
    let mut atoms = AtomTable::default();
    let mut arena = Arena::new(SHARD, ROOM);
    // No slice does much more than it was given, in either direction.
    let mut state = Decode::document(Context::Storage, 1 << 20);
    let word = loop {
        let mut budget = Budget::new(100);
        let step = state.run(&document, &mut arena, &mut atoms, &mut budget);
        assert!(budget.overdrawn() <= 2, "{}", budget.overdrawn());
        if let Step::Done(word) = step.expect("decodes") {
            break word;
        }
    };
    let mut state = Encode::document(word, Context::Storage, 1 << 20);
    loop {
        let mut budget = Budget::new(100);
        let step = state.run(&arena, &atoms, &mut budget).expect("encodes");
        assert!(budget.overdrawn() <= 2, "{}", budget.overdrawn());
        if let Step::Done(bytes) = step {
            assert_eq!(bytes, document);
            break;
        }
    }
    // An arena too small for the term refuses it before the decoder's own
    // lists have grown past the arena's limit.
    let mut small = Arena::new(SHARD, 1_000);
    let state = Decode::document(Context::Storage, 1 << 20);
    let (result, charged) = decode(&document, &mut small, &mut atoms, state, 100);
    assert_eq!(result, Err(DecodeFailure::HeapLimit));
    assert!(charged < 3_000, "{charged}");
}

/// Decodes `{p, q}` one reduction at a time into a table with room for two
/// atoms; as soon as `p` is in the table, another actor adds `rival`.
fn with_a_rival(rival: &str) -> (Result<Word, DecodeFailure>, Arena, AtomTable) {
    let two = [0x01, 0x08, 0x02, 0x03, 0x01, b'p', 0x03, 0x01, b'q'];
    let mut arena = Arena::new(SHARD, ROOM);
    let mut atoms = AtomTable::new(PRE_REGISTERED.len() + 2);
    let mut state = Decode::document(Context::Storage, LIMIT);
    let mut added = false;
    loop {
        let mut budget = Budget::new(1);
        match state.run(&two, &mut arena, &mut atoms, &mut budget) {
            Ok(Step::Paused) => {
                if !added && atoms.lookup("p").is_some() {
                    atoms.intern(rival).expect("room for one");
                    added = true;
                }
            }
            Ok(Step::Done(word)) => {
                assert!(added);
                return (Ok(word), arena, atoms);
            }
            Err(failure) => {
                assert!(added);
                return (Err(failure), arena, atoms);
            }
        }
    }
}

#[test]
fn a_table_that_others_fill_while_atoms_are_added_ends_the_document() {
    let (result, arena, atoms) = with_a_rival("other");
    assert_eq!(result, Err(DecodeFailure::Rejected(DecodeError::AtomLimit)));
    assert_eq!(arena.used(), 0);
    // What was added before the cut stays, and nothing else was.
    let first = u32::try_from(PRE_REGISTERED.len()).expect("small");
    assert_eq!(atoms.lookup("p"), Some(first));
    assert_eq!(atoms.lookup("other"), Some(first + 1));
    assert_eq!(atoms.lookup("q"), None);
}

#[test]
fn an_atom_that_others_added_meanwhile_is_used() {
    let (result, arena, atoms) = with_a_rival("q");
    let term = Term::tuple(vec![
        Term::atom("p").expect("atom"),
        Term::atom("q").expect("atom"),
    ])
    .expect("tuple");
    assert_eq!(arena.export(result.expect("accepted"), &atoms), Some(term));
    assert_eq!(atoms.len(), PRE_REGISTERED.len() + 2);
}

#[test]
fn a_name_that_others_added_needs_no_place_of_its_own() {
    // Room for two; the document needs `a` and `b`. While it is cut after
    // reading `a`, another actor adds `a`: `b` still fits.
    let document = [0x01, 0x08, 0x02, 0x03, 0x01, b'a', 0x03, 0x01, b'b'];
    let mut arena = Arena::new(SHARD, ROOM);
    let mut atoms = AtomTable::new(PRE_REGISTERED.len() + 2);
    let mut state = Decode::document(Context::Storage, LIMIT);
    // The tuple's head and the first atom, and no more.
    let mut budget = Budget::new(3);
    let step = state.run(&document, &mut arena, &mut atoms, &mut budget);
    assert!(matches!(step, Ok(Step::Paused)));
    assert_eq!(atoms.lookup("a"), None);
    atoms.intern("a").expect("room");
    let (result, _) = decode(&document, &mut arena, &mut atoms, state, 1);
    let term = Term::tuple(vec![
        Term::atom("a").expect("atom"),
        Term::atom("b").expect("atom"),
    ])
    .expect("tuple");
    assert_eq!(arena.export(result.expect("accepted"), &atoms), Some(term));
}

#[test]
fn looking_at_what_others_added_can_be_cut() {
    // Room for 1,002; the document needs `a` and `b`. While it is cut after
    // reading `a`, another actor adds 1,001 names, none of them `b`.
    let document = [0x01, 0x08, 0x02, 0x03, 0x01, b'a', 0x03, 0x01, b'b'];
    let mut arena = Arena::new(SHARD, ROOM);
    let mut atoms = AtomTable::new(PRE_REGISTERED.len() + 1_002);
    let mut state = Decode::document(Context::Storage, LIMIT);
    let mut budget = Budget::new(3);
    let step = state.run(&document, &mut arena, &mut atoms, &mut budget);
    assert!(matches!(step, Ok(Step::Paused)));
    for n in 0..1_001 {
        atoms.intern(&format!("other{n}")).expect("room");
    }
    let mut calls = 0;
    let result = loop {
        let mut budget = Budget::new(10);
        let step = state.run(&document, &mut arena, &mut atoms, &mut budget);
        assert!(budget.overdrawn() <= 30, "{}", budget.overdrawn());
        calls += 1;
        match step {
            Ok(Step::Paused) => {}
            other => break other,
        }
    };
    // `a` is still not in the table, so there is no place for `b`.
    assert_eq!(
        result.err(),
        Some(DecodeFailure::Rejected(DecodeError::AtomLimit))
    );
    assert!(calls >= 100, "{calls}");
    assert_eq!(atoms.lookup("a"), None);
    assert_eq!(arena.used(), 0);
}

#[test]
fn the_charge_follows_the_bytes() {
    // A binary of 64,000 bytes: 1 reduction per 32 bytes, each way.
    let bytes = vec![7u8; 64_000];
    let term = Term::binary(bytes).expect("binary");
    let document = rtf::encode_document(&term, Context::Storage, 1 << 20).expect("fits");
    let mut atoms = AtomTable::default();
    let mut arena = Arena::new(SHARD, ROOM);
    let state = Decode::document(Context::Storage, 1 << 20);
    let (word, charged) = decode(&document, &mut arena, &mut atoms, state, u64::MAX);
    assert!((2_000..2_200).contains(&charged), "{charged}");
    let state = Encode::document(word.expect("decodes"), Context::Storage, 1 << 20);
    let (bytes, charged) = encode(&arena, &atoms, state, u64::MAX);
    assert_eq!(bytes, Ok(document));
    assert!((2_000..2_200).contains(&charged), "{charged}");
}

/// Bytes that are often nearly a document: an encoding with some bytes
/// changed, cut short or added to.
fn nearly() -> impl Strategy<Value = Vec<u8>> {
    let encoded = term().prop_map(|term| {
        rtf::encode_document(&term, Context::Storage, usize::MAX).expect("no limit")
    });
    prop_oneof![
        vec(any::<u8>(), 0..40),
        (
            encoded,
            vec((any::<prop::sample::Index>(), any::<u8>()), 0..3),
            0usize..3
        )
            .prop_map(|(mut bytes, changes, kind)| {
                for (at, byte) in changes {
                    let at = at.index(bytes.len());
                    match kind {
                        0 => bytes[at] = byte,
                        1 => bytes.truncate(at.max(1)),
                        _ => bytes.insert(at, byte),
                    }
                }
                bytes
            }),
    ]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn encoding_is_that_of_the_one_call_encoder(term in term(), limit in 0usize..400) {
        let mut atoms = AtomTable::default();
        let mut arena = Arena::new(SHARD, ROOM);
        let word = arena.import(&term, &mut atoms).expect("room");
        for context in CONTEXTS {
            for limit in [limit, LIMIT] {
                let reference = expected(&term, context, limit);
                let mut charges = Vec::new();
                for slice in SLICES {
                    let state = Encode::document(word, context, limit);
                    let (bytes, charged) = encode(&arena, &atoms, state, slice);
                    prop_assert_eq!(&bytes, &reference, "{:?} limit {}", context, limit);
                    charges.push(charged);
                }
                let uncut = charges[SLICES.len() - 1];
                prop_assert!(charges.iter().all(|charged| *charged >= uncut));
                // A bare term is the document without its first byte.
                let state = Encode::term(word, context, limit);
                let (bytes, _) = encode(&arena, &atoms, state, 3);
                let bare = reference.map(|bytes| bytes[1..].to_vec());
                prop_assert_eq!(bytes, bare);
            }
        }
    }

    #[test]
    fn decoding_is_that_of_the_one_call_decoder(term in term()) {
        let document = rtf::encode_document(&term, Context::Storage, usize::MAX).expect("no limit");
        for context in CONTEXTS {
            agree(&document, context, LIMIT, &AtomTable::default(), true);
            agree(&document[1..], context, LIMIT, &AtomTable::default(), false);
            agree(&document, context, document.len() / 2, &AtomTable::default(), true);
        }
        // A table with room for two atoms more.
        let small = AtomTable::new(PRE_REGISTERED.len() + 2);
        agree(&document, Context::Storage, LIMIT, &small, true);
    }

    #[test]
    fn what_is_nearly_a_document_gets_the_same_answer(bytes in nearly()) {
        for context in CONTEXTS {
            agree(&bytes, context, LIMIT, &AtomTable::default(), true);
            agree(&bytes, context, LIMIT, &AtomTable::default(), false);
        }
    }
}
