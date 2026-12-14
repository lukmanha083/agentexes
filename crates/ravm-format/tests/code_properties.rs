//! Property tests for instructions and code validation (contract 04).

use proptest::collection::vec;
use proptest::prelude::*;
use ravm_format::instr::{Instr, Opcode};
use ravm_format::module::{Function, Import, ModuleParts};
use ravm_format::term::{Atom, Term};
use ravm_format::validate::validate_function;
use ravm_format::wire::Reader;

fn config() -> ProptestConfig {
    // No regression files: the Wasm test run has no file system.
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Bytes that start with an assigned opcode, so that most cases get past
/// the first byte.
fn instruction_bytes() -> impl Strategy<Value = Vec<u8>> {
    (prop::sample::select(Opcode::ALL), vec(any::<u8>(), 0..8)).prop_map(|(opcode, rest)| {
        let mut bytes = vec![opcode.byte()];
        bytes.extend(rest);
        bytes
    })
}

fn parts_with(code: Vec<u8>, max_stack: u32) -> ModuleParts {
    let function = |name, arity, code| Function {
        name,
        arity,
        exported: false,
        locals: 2,
        max_stack,
        code,
        handlers: Vec::new(),
    };
    ModuleParts {
        atoms: ["a", "b"]
            .iter()
            .filter_map(|name| Atom::new(name))
            .collect(),
        name: 0,
        abi_version: 1,
        constants: vec![Term::Nil],
        imports: vec![Import {
            module: 0,
            function: 1,
            arity: 1,
        }],
        host_calls: vec![0],
        functions: vec![function(0, 1, code), function(1, 2, vec![0x01, 0x69])],
        debug: None,
    }
}

proptest! {
    #![proptest_config(config())]

    /// One instruction has one encoding.
    #[test]
    fn an_accepted_instruction_is_canonical(bytes in instruction_bytes()) {
        let mut reader = Reader::new(&bytes);
        if let Ok(instr) = Instr::decode(&mut reader) {
            let mut out = Vec::new();
            instr.encode(&mut out);
            prop_assert_eq!(&out[..], &bytes[..reader.position()]);
        }
    }

    /// The validator judges any byte string without panicking, and what it
    /// accepts decodes completely into instructions.
    #[test]
    fn any_body_is_judged(
        chunks in vec(instruction_bytes(), 1..6),
        max_stack in 0..6u32,
    ) {
        let code: Vec<u8> = chunks.concat();
        let parts = parts_with(code.clone(), max_stack);
        if validate_function(&parts, &parts.functions[0]).is_ok() {
            let mut reader = Reader::new(&code);
            while reader.remaining() > 0 {
                prop_assert!(Instr::decode(&mut reader).is_ok());
            }
        }
    }
}
