//! Property tests for the module format (contract 03): the decoder never
//! panics, and whatever it accepts is the one encoding of what it returned.

use proptest::collection::vec;
use proptest::prelude::*;
use ravm_format::module::{Function, Handler, Import, Module, ModuleParts};
use ravm_format::term::{Atom, Term};

const LIMIT: usize = 1 << 20;

fn atom_names() -> impl Strategy<Value = Vec<Atom>> {
    proptest::collection::btree_set("[a-d]{1,3}", 1..6).prop_map(|names| {
        // A BTreeSet of strings iterates in byte order, as the table needs.
        names.iter().filter_map(|name| Atom::new(name)).collect()
    })
}

fn constant() -> impl Strategy<Value = Term> {
    prop_oneof![
        any::<i64>().prop_map(Term::Integer),
        Just(Term::Nil),
        vec(any::<i64>().prop_map(Term::Integer), 0..4).prop_map(Term::list),
        vec(any::<u8>(), 0..5).prop_filter_map("binary", Term::binary),
    ]
}

/// Handlers that satisfy the nesting rules: a chain of ranges, each inside
/// the next, innermost first.
fn handlers(code_length: u32) -> impl Strategy<Value = Vec<Handler>> {
    (0..=code_length / 2, 0..code_length).prop_map(move |(depth, target)| {
        (0..depth)
            .rev()
            .map(|inset| Handler {
                start: inset,
                end: code_length - inset,
                target,
            })
            .collect()
    })
}

fn function(atoms: usize) -> impl Strategy<Value = Function> {
    (
        0..atoms as u32,
        any::<u8>(),
        any::<bool>(),
        0..200u32,
        0..200u32,
        vec(any::<u8>(), 1..12),
    )
        .prop_flat_map(|(name, arity, exported, locals, max_stack, code)| {
            let code_length = code.len() as u32;
            handlers(code_length).prop_map(move |handlers| Function {
                name,
                arity,
                exported,
                locals,
                max_stack,
                code: code.clone(),
                handlers,
            })
        })
}

fn parts() -> impl Strategy<Value = ModuleParts> {
    atom_names().prop_flat_map(|atoms| {
        let n = atoms.len();
        let index = 0..n as u32;
        (
            index.clone(),
            0..4u32,
            vec(constant(), 0..4),
            vec((index.clone(), index.clone(), any::<u8>()), 0..4),
            proptest::collection::btree_set(index, 0..3),
            vec(function(n), 0..4),
            proptest::option::of(vec(any::<u8>(), 0..6)),
        )
            .prop_map(
                move |(name, abi_version, constants, imports, hosts, functions, debug)| {
                    let mut imports: Vec<Import> = imports
                        .into_iter()
                        .map(|(module, function, arity)| Import {
                            module,
                            function,
                            arity,
                        })
                        .collect();
                    imports.sort();
                    imports.dedup();
                    let mut functions = functions;
                    functions.sort_by_key(|f| (f.name, f.arity));
                    functions.dedup_by_key(|f| (f.name, f.arity));
                    ModuleParts {
                        atoms: atoms.clone(),
                        name,
                        abi_version,
                        constants,
                        imports,
                        host_calls: hosts.into_iter().collect(),
                        functions,
                        debug,
                    }
                },
            )
    })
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
    fn valid_parts_round_trip(parts in parts()) {
        let module = Module::from_parts(&parts, LIMIT).expect("generated parts are valid");
        prop_assert_eq!(module.parts(), &parts);
        let decoded = Module::decode(module.as_bytes(), LIMIT).expect("own bytes");
        prop_assert_eq!(decoded, module);
    }

    /// Strict: an accepted file re-encodes to itself. Mutated valid modules
    /// reach far more of the decoder than random bytes would.
    #[test]
    fn accepted_files_are_canonical(
        parts in parts(),
        edits in vec((any::<prop::sample::Index>(), any::<u8>()), 0..3),
        cut in any::<prop::sample::Index>(),
        truncate in any::<bool>(),
    ) {
        let mut bytes = Module::from_parts(&parts, LIMIT).expect("valid").as_bytes().to_vec();
        for (position, value) in edits {
            let position = position.index(bytes.len());
            bytes[position] = value;
        }
        if truncate {
            bytes.truncate(cut.index(bytes.len() + 1));
        }
        if let Ok(module) = Module::decode(&bytes, LIMIT) {
            let again = Module::from_parts(module.parts(), LIMIT).expect("accepted parts");
            prop_assert_eq!(again.as_bytes(), &bytes[..]);
        }
    }

    #[test]
    fn arbitrary_bytes_never_panic(body in vec(any::<u8>(), 0..80)) {
        let mut bytes = b"RAVM\x01".to_vec();
        bytes.extend(body);
        if let Ok(module) = Module::decode(&bytes, LIMIT) {
            let again = Module::from_parts(module.parts(), LIMIT).expect("accepted parts");
            prop_assert_eq!(again.as_bytes(), &bytes[..]);
        }
    }
}
