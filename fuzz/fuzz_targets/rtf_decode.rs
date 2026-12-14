//! Any bytes, read as an RTF document in each context (contract 02).
//!
//! The decoder must return, never panic. RTF has one encoding per term, so
//! a document that decodes must encode back to exactly the bytes it came
//! from, in the same context and under the same limit.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ravm_format::rtf::{Context, DecodeOptions, decode_document, decode_term, encode_document};

const LIMIT: usize = 1 << 16;

fuzz_target!(|data: &[u8]| {
    for context in [
        Context::Storage,
        Context::Channel,
        Context::External,
        Context::Constant,
    ] {
        let options = DecodeOptions::new(context, LIMIT);
        if let Ok(term) = decode_document(data, &options) {
            let encoded = encode_document(&term, context, LIMIT);
            assert_eq!(encoded.as_deref(), Ok(data), "{context:?}: {term:?}");
        }
        // A bare term, as a module constant is stored.
        let _ = decode_term(data, &options);
        // A limit below the input's size is decided before anything else.
        let _ = decode_document(data, &DecodeOptions::new(context, data.len() / 2));
    }
});
