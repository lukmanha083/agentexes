//! Any bytes, read as a module file (contracts 03 and 04).
//!
//! Decoding and validation must return, never panic. A module that is
//! accepted must come back byte for byte from its own tables, and from its
//! disassembly.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ravm_format::module::{Module, ModuleParts};
use ravm_format::rasm::{assemble, disassemble};

const LIMIT: usize = 1 << 16;

fuzz_target!(|data: &[u8]| {
    // Structural validation alone, then with the code validator.
    let parts = ModuleParts::decode(data, LIMIT);
    let Ok(module) = Module::decode(data, LIMIT) else {
        return;
    };
    assert_eq!(parts.as_ref(), Ok(module.parts()));

    // The format has one encoding per module.
    let rebuilt = Module::from_parts(module.parts(), LIMIT).expect("accepted parts encode");
    assert_eq!(rebuilt.as_bytes(), data);

    let text = disassemble(&module);
    let assembled = assemble(&text, LIMIT);
    assert_eq!(assembled.as_ref().map(Module::as_bytes), Ok(data), "{text}");
});
