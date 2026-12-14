//! Any text, read as RASM (docs/ravm/rasm.md).
//!
//! The assembler must return, never panic. Whatever it accepts is a valid
//! module, so it must decode again and survive disassembly byte for byte.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ravm_format::module::Module;
use ravm_format::rasm::{assemble, disassemble};

const LIMIT: usize = 1 << 16;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    let Ok(module) = assemble(text, LIMIT) else {
        return;
    };
    assert_eq!(
        Module::decode(module.as_bytes(), LIMIT).as_ref(),
        Ok(&module)
    );

    let listing = disassemble(&module);
    let assembled = assemble(&listing, LIMIT);
    assert_eq!(
        assembled.as_ref().map(Module::as_bytes),
        Ok(module.as_bytes()),
        "{listing}"
    );
});
