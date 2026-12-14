//! RAVM opcodes, module format, canonical term format, validator and assembler.
//!
//! Built up during milestone M1. So far:
//!
//! - [`term`]: terms, their equality and total order (contract 01).
//! - [`rtf`]: the canonical term format (contract 02).
//! - [`module`]: the module file format, its structural validation and
//!   identity (contract 03).
//! - [`wire`]: the byte-level primitives both formats share.
//!
//! The contracts are in `docs/ravm/contracts/`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod module;
pub mod rtf;
pub mod term;
pub mod wire;
