//! RAVM terms, arenas, interpreter, actors and scheduler. No I/O and no platform types.
//!
//! Built up since milestone M2. So far:
//!
//! - [`word`]: the 64-bit word a term is held in (contract 01 §6.1).
//! - [`atoms`]: a shard's atom table and the pre-registered atoms.
//! - [`arena`]: an actor's memory, and building and reading terms in it.
//! - [`budget`]: reductions, the unit work is counted in.
//! - [`ops`]: equality, order and copying of terms, each able to stop and
//!   continue.
//! - [`code`]: modules made ready to run, and the set an actor runs against.
//! - [`interp`]: the interpreter, and a process between its memory and
//!   the bytes it is stored as (contract 06 §4).
//! - [`shard`]: the actors of a shard and their scheduler, and what the
//!   shard writes to its store.
//! - [`store`]: the store a shard keeps its durable actors in (contract 06
//!   §2), and one that holds everything in memory.
//! - [`channel`]: the records two shards send each other, and the batch
//!   they cross in (contract 08).
//! - [`conformance`]: what every store must do, to be run against each
//!   adapter.
//!
//! See `docs/ravm/specification.md`, sections 5 to 9, and the contracts in
//! `docs/ravm/contracts/`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod arena;
pub mod atoms;
pub mod budget;
pub mod channel;
pub mod code;
pub mod conformance;
mod gc;
pub mod host;
pub mod interp;
pub mod ops;
pub mod pending;
pub mod rtf;
pub mod shard;
pub mod store;
pub mod trace;
mod walk;
pub mod word;
