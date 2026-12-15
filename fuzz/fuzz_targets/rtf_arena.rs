//! Any bytes, given to both decoders of RTF: the one-call decoder of
//! `ravm-format` and the resumable arena decoder of `ravm-core`
//! (contract 02 §7.3).
//!
//! They must accept and reject the same input with the same error, in
//! every context, however the arena decoder's work is cut. An accepted
//! term must encode from the arena to the bytes it came from; a rejected
//! document must leave neither words in the arena nor atoms in the table.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ravm_core::arena::Arena;
use ravm_core::atoms::{AtomTable, PRE_REGISTERED};
use ravm_core::budget::{Budget, Step};
use ravm_core::rtf::{Decode, DecodeFailure, Encode};
use ravm_format::rtf::{Context, DecodeOptions, decode_document};

const LIMIT: usize = 1 << 16;
const ROOM: usize = 1 << 20;

fuzz_target!(|data: &[u8]| {
    // The first byte chooses how the work is cut and how full the atom
    // table is.
    let Some((choice, input)) = data.split_first() else {
        return;
    };
    let slice = match choice & 3 {
        0 => 1,
        1 => 3,
        2 => 40,
        _ => u64::MAX,
    };
    let table = if choice & 4 == 0 {
        AtomTable::default()
    } else {
        AtomTable::new(PRE_REGISTERED.len() + 2)
    };
    for context in [
        Context::Storage,
        Context::Channel,
        Context::External,
        Context::Constant,
    ] {
        let options = DecodeOptions::new(context, LIMIT).with_atoms(&table);
        let reference = decode_document(input, &options);

        let mut atoms = table.clone();
        let mut arena = Arena::new(1, ROOM);
        let mut state = Decode::document(context, LIMIT);
        let result = loop {
            let mut budget = Budget::new(slice);
            match state.run(input, &mut arena, &mut atoms, &mut budget) {
                Ok(Step::Done(word)) => break Ok(word),
                Ok(Step::Paused) => assert!(budget.is_spent()),
                Err(failure) => break Err(failure),
            }
        };
        match (reference, result) {
            (Ok(term), Ok(word)) => {
                assert_eq!(arena.export(word, &atoms), Some(term), "{context:?}");
                let mut state = Encode::document(word, context, LIMIT);
                let bytes = loop {
                    let mut budget = Budget::new(slice);
                    match state.run(&arena, &atoms, &mut budget) {
                        Ok(Step::Done(bytes)) => break bytes,
                        Ok(Step::Paused) => assert!(budget.is_spent()),
                        Err(error) => panic!("{context:?}: {error}"),
                    }
                };
                assert_eq!(bytes, input, "{context:?}");
            }
            (Err(error), Err(failure)) => {
                assert_eq!(failure, DecodeFailure::Rejected(error), "{context:?}");
                assert_eq!(arena.used(), 0, "{context:?}");
                assert_eq!(atoms.len(), table.len(), "{context:?}");
            }
            (reference, result) => panic!("{context:?}: {reference:?} against {result:?}"),
        }
    }
});
