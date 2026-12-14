//! Any bytes, read as one function body inside a fixed module
//! (contract 04 §3).
//!
//! Random bytes rarely get past the structure of a module file, so this
//! target hands them straight to the code validator. The first bytes choose
//! the function's shape and its handlers; the rest is the code. Validation
//! must return, never panic, and an accepted body must survive
//! disassembly.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ravm_format::module::{Function, Handler, Import, Module, ModuleParts};
use ravm_format::rasm::{assemble, disassemble};
use ravm_format::term::{Atom, Term};
use ravm_format::validate::validate_function;

const LIMIT: usize = 1 << 16;

fn parts(data: &[u8]) -> Option<ModuleParts> {
    let (&[arity, locals, max_stack, handler_count], mut rest) = data.split_first_chunk()?;
    let mut handlers = Vec::new();
    for _ in 0..handler_count % 4 {
        let (&[start, end, target], tail) = rest.split_first_chunk()?;
        handlers.push(Handler {
            start: start.into(),
            end: end.into(),
            target: target.into(),
        });
        rest = tail;
    }
    let function = |name, arity, code: &[u8], handlers| Function {
        name,
        arity,
        exported: false,
        locals: u32::from(locals % 4),
        max_stack: u32::from(max_stack % 16),
        code: code.to_vec(),
        handlers,
    };
    Some(ModuleParts {
        atoms: ["a", "b"]
            .iter()
            .filter_map(|name| Atom::new(name))
            .collect(),
        name: 0,
        abi_version: 1,
        constants: vec![Term::Nil, Term::Integer(7)],
        imports: vec![Import {
            module: 0,
            function: 1,
            arity: 1,
        }],
        host_calls: vec![0],
        functions: vec![
            function(0, arity % 4, rest, handlers),
            // NIL; RETURN: something to call.
            function(1, 2, &[0x01, 0x69], Vec::new()),
        ],
        debug: None,
    })
}

fuzz_target!(|data: &[u8]| {
    let Some(parts) = parts(data) else { return };
    // The validator on its own: the handler table has not been checked, so
    // it must cope with any bounds.
    let direct = validate_function(&parts, &parts.functions[0]);

    let Ok(module) = Module::from_parts(&parts, LIMIT) else {
        return;
    };
    assert_eq!(direct, Ok(()), "accepted as a module, rejected alone");
    let text = disassemble(&module);
    let assembled = assemble(&text, LIMIT);
    assert_eq!(
        assembled.as_ref().map(Module::as_bytes),
        Ok(module.as_bytes()),
        "{text}"
    );
});
