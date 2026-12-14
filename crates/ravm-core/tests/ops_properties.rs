//! Property tests for the operations that walk terms (contract 01 §2, §3
//! and §5; specification §9.4).

mod common;

use core::cmp::Ordering;

use common::{config, term};
use proptest::prelude::*;
use ravm_core::arena::{Arena, BuildError};
use ravm_core::atoms::AtomTable;
use ravm_core::budget::{Budget, Step};
use ravm_core::ops::{Compare, Copy};
use ravm_core::word::Word;
use ravm_format::term::{Term, compare};

const SHARD: u32 = 1;
const ROOM: usize = 1 << 20;

/// Runs a comparison in slices of `slice` reductions and returns the result
/// with the number of slices it took.
fn compare_in_slices(
    left: (&Arena, Word),
    right: (&Arena, Word),
    atoms: &AtomTable,
    slice: u64,
) -> (Ordering, u64) {
    let mut state = Compare::new(left.1, right.1);
    for slices in 1.. {
        let mut budget = Budget::new(slice);
        match state
            .run(left.0, right.0, atoms, &mut budget)
            .expect("terms are valid")
        {
            Step::Done(order) => return (order, slices),
            Step::Paused => assert!(budget.is_spent(), "paused with budget left"),
        }
    }
    unreachable!()
}

/// Runs a copy in slices of `slice` reductions.
fn copy_in_slices(
    source: &Arena,
    term: Word,
    destination: &mut Arena,
    atoms: &AtomTable,
    slice: u64,
) -> Result<Word, BuildError> {
    let mut state = Copy::new(term);
    loop {
        let mut budget = Budget::new(slice);
        if let Step::Done(copy) = state.run(source, destination, atoms, &mut budget)? {
            return Ok(copy);
        }
    }
}

/// Two terms that are often close to each other: independent, the same, or
/// the same with something appended.
fn pair() -> impl Strategy<Value = (Term, Term)> {
    prop_oneof![
        (term(), term()),
        term().prop_map(|t| (t.clone(), t)),
        (term(), term()).prop_map(|(a, b)| {
            let longer = Term::list(vec![a.clone(), b]);
            (Term::list(vec![a]), longer)
        }),
        (term(), term(), term()).prop_map(|(a, b, c)| {
            (
                Term::tuple(vec![a.clone(), b]).expect("small"),
                Term::tuple(vec![a, c]).expect("small"),
            )
        }),
    ]
}

proptest! {
    #![proptest_config(config())]

    /// The order in an arena is the order of contract 01, as `ravm-format`
    /// implements it, whether the two terms share an arena or not and
    /// however the work is cut into slices.
    #[test]
    fn comparison_agrees_with_the_owned_terms((a, b) in pair(), slice in 1u64..40) {
        let expected = compare(&a, &b);
        let mut atoms = AtomTable::default();
        let mut one = Arena::new(SHARD, ROOM);
        let mut other = Arena::new(SHARD, ROOM);
        let a1 = one.import(&a, &mut atoms).expect("room");
        let b1 = one.import(&b, &mut atoms).expect("room");
        let b2 = other.import(&b, &mut atoms).expect("room");

        let (whole, slices) = compare_in_slices((&one, a1), (&one, b1), &atoms, u64::MAX);
        prop_assert_eq!(whole, expected);
        prop_assert_eq!(slices, 1);
        prop_assert_eq!(compare_in_slices((&one, a1), (&one, b1), &atoms, slice).0, expected);
        prop_assert_eq!(compare_in_slices((&one, a1), (&one, b1), &atoms, 1).0, expected);
        // Across arenas, and the other way round.
        prop_assert_eq!(compare_in_slices((&one, a1), (&other, b2), &atoms, slice).0, expected);
        prop_assert_eq!(
            compare_in_slices((&other, b2), (&one, a1), &atoms, slice).0,
            expected.reverse()
        );
    }

    /// A term equals itself, and that costs one reduction however large it
    /// is, because in one arena the same word is the same term.
    #[test]
    fn a_term_equals_itself_at_once(a in term()) {
        let mut atoms = AtomTable::default();
        let mut arena = Arena::new(SHARD, ROOM);
        let word = arena.import(&a, &mut atoms).expect("room");
        // Exactly one reduction is charged: neither none nor two.
        let mut budget = Budget::new(1);
        let run = Compare::new(word, word).run(&arena, &arena, &atoms, &mut budget);
        prop_assert_eq!(run, Ok(Step::Done(Ordering::Equal)));
        prop_assert_eq!(budget.left(), 0);
        let mut ample = Budget::new(100);
        let run = Compare::new(word, word).run(&arena, &arena, &atoms, &mut ample);
        prop_assert_eq!(run, Ok(Step::Done(Ordering::Equal)));
        prop_assert_eq!(ample.left(), 99);
    }

    /// A copy is equal to its source, however the work is cut into slices,
    /// and the source is not changed.
    #[test]
    fn a_copy_equals_its_source(a in term(), slice in 1u64..40) {
        let mut atoms = AtomTable::default();
        let mut source = Arena::new(SHARD, ROOM);
        let word = source.import(&a, &mut atoms).expect("room");
        let used = source.used();
        for slice in [slice, 1, u64::MAX] {
            let mut destination = Arena::new(SHARD, ROOM);
            // Something already there, so that indices differ from the source's.
            destination.tuple(&[Word::NIL; 3]).expect("room");
            let copy = copy_in_slices(&source, word, &mut destination, &atoms, slice).expect("room");
            let exported = destination.export(copy, &atoms);
            prop_assert_eq!(exported.as_ref(), Some(&a));
            let order = compare_in_slices((&source, word), (&destination, copy), &atoms, slice).0;
            prop_assert_eq!(order, Ordering::Equal);
        }
        prop_assert_eq!(source.used(), used);
        prop_assert_eq!(source.export(word, &atoms), Some(a));
    }

    /// A copy into an arena that is too small reports `heap_limit` and
    /// never exceeds the limit.
    #[test]
    fn a_copy_respects_the_destinations_limit(a in term(), limit in 0usize..120) {
        let mut atoms = AtomTable::default();
        let mut source = Arena::new(SHARD, ROOM);
        let word = source.import(&a, &mut atoms).expect("room");
        let mut destination = Arena::new(SHARD, limit);
        // The source holds only this term, built as a tree, which is what a
        // copy builds too: the copy fits exactly when that many words fit.
        let needed = source.used();
        match copy_in_slices(&source, word, &mut destination, &atoms, 3) {
            Ok(copy) => {
                prop_assert!(limit >= needed, "fitted {} words into {}", needed, limit);
                prop_assert_eq!(destination.used(), needed);
                prop_assert_eq!(destination.export(copy, &atoms), Some(a));
            }
            Err(error) => {
                prop_assert_eq!(error, BuildError::HeapLimit);
                prop_assert!(limit < needed, "{} words did not fit into {}", needed, limit);
            }
        }
        prop_assert!(destination.used() <= limit);
    }

    /// No slice does much more work than its budget: the reductions charged
    /// in a slice exceed the budget by at most one step's charge.
    #[test]
    fn the_number_of_slices_follows_the_budget((a, b) in pair()) {
        let mut atoms = AtomTable::default();
        let mut one = Arena::new(SHARD, ROOM);
        let mut other = Arena::new(SHARD, ROOM);
        let a1 = one.import(&a, &mut atoms).expect("room");
        let b2 = other.import(&b, &mut atoms).expect("room");
        let (_, by_one) = compare_in_slices((&one, a1), (&other, b2), &atoms, 1);
        let (_, by_ten) = compare_in_slices((&one, a1), (&other, b2), &atoms, 10);
        // Every step of a comparison charges exactly one reduction.
        prop_assert_eq!(by_ten, by_one.div_ceil(10));
    }
}
