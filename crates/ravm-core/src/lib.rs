//! RAVM terms, arenas, interpreter, actors and scheduler. No I/O and no platform types.
//!
//! Built up during milestones M2 and M3. So far:
//!
//! - [`word`]: the 64-bit word a term is held in (contract 01 §6.1).
//! - [`atoms`]: a shard's atom table and the pre-registered atoms.
//! - [`arena`]: an actor's memory, and building and reading terms in it.
//! - [`budget`]: reductions, the unit work is counted in.
//! - [`ops`]: equality, order and copying of terms, each able to stop and
//!   continue.
//! - [`code`]: modules made ready to run, and the set an actor runs against.
//! - [`interp`]: the interpreter.
//! - [`shard`]: the actors of a shard and their scheduler.
//!
//! See `docs/ravm/specification.md`, sections 5 to 9, and the contracts in
//! `docs/ravm/contracts/`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod arena;
pub mod atoms;
pub mod budget;
pub mod code;
mod gc;
pub mod interp;
pub mod ops;
pub mod rtf;
pub mod shard;
mod walk;
pub mod word;
