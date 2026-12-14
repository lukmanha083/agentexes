//! Property tests for terms in an arena (contract 01 §6).

mod common;

use common::{config, term};
use proptest::prelude::*;
use ravm_core::arena::{Arena, BuildError};
use ravm_core::atoms::AtomTable;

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
