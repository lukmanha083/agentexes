//! A module added to the release of a shard that runs (contract 07 §3.1).

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadError, Release};
use ravm_core::shard::{Config, Shard};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;

/// A module named `name` whose function `f` returns each of `atoms` in
/// turn: one new atom in the table for each, and for its name and `f`.
fn module(name: &str, atoms: &[&str]) -> ravm_format::module::Module {
    let mut source = format!("module {name} abi 1\nfunc f/0 export locals 0 stack 1\n");
    for atom in atoms {
        source.push_str(&format!("    ATOM {atom}\n    POP\n"));
    }
    source.push_str("    NIL\n    RETURN\nend\n");
    assemble(&source, DEFAULT_MAX_MODULE_BYTES).expect("assembles")
}

#[test]
fn a_module_that_is_refused_leaves_the_atoms_as_they_were() {
    let base = AtomTable::new(0).len();
    // Room for two atoms more.
    let mut shard = Shard::new(
        1,
        Config::default(),
        AtomTable::new(base + 2),
        Release::new(),
    );
    assert_eq!(
        shard
            .add_module(&module("big", &["one", "two", "three"]))
            .err(),
        Some(LoadError::AtomLimit)
    );
    assert_eq!(shard.atoms().len(), base, "no atom of it is left");
    // So a module of two new atoms has the room.
    assert_eq!(shard.add_module(&module("q", &[])).ok(), Some(0));
    assert_eq!(shard.atoms().len(), base + 2);
    // One of a name the release has is refused, whatever its bytes.
    assert_eq!(
        shard.add_module(&module("q", &["other"])).err(),
        Some(LoadError::Duplicate)
    );
}
