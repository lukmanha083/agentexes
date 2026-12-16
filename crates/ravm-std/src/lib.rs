//! The RAVM standard library: modules of bytecode, and their build.
//!
//! The library is written in RASM (specification §14, decision D17). Its
//! sources are in `rasm/`, one file for each module, and are assembled
//! and validated when this crate is built: [`MODULES`] holds the modules
//! as the bytes of contract 03, ready to be decoded and loaded into a
//! release under their names. What the functions take and give follows
//! `docs/ravm/library-conventions.md`.
//!
//! | Module | What it holds |
//! |---|---|
//! | `lists` | Functions over lists |
//! | `maps` | Functions over maps |
//! | `binary` | Functions over binaries |
//! | `call` | A request to an actor that is answered, and the answer |
//! | `server` | An actor that keeps a state and handles its messages |
//! | `supervisor` | An actor that starts others, and starts them again when they end |
//! | `task` | Work done by an actor of its own, and its result |
//! | `timer` | A message sent after a time, or again and again |
//!
//! The functions of a module, with their types, are listed at the head of
//! its source. `examples/` holds programs that use the library: a
//! supervised server and a pool of tasks.
#![no_std]

/// A module of the library.
#[derive(Debug, Clone, Copy)]
pub struct Module {
    /// The name it is loaded and called under.
    pub name: &'static str,
    /// The module file (contract 03).
    pub bytes: &'static [u8],
}

/// The modules of the library, in the order of their names.
pub static MODULES: &[Module] = include!(concat!(env!("OUT_DIR"), "/modules.rs"));
