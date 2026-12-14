//! RAVM opcodes, module format, canonical term format, validator and assembler.
//!
//! The bytecode toolchain of milestone M1:
//!
//! - [`term`]: terms, their equality and total order (contract 01).
//! - [`rtf`]: the canonical term format (contract 02).
//! - [`module`]: the module file format, its structural validation and
//!   identity (contract 03).
//! - [`instr`]: the instruction table and the encoding of one instruction
//!   (contract 04 §1–§2).
//! - [`validate`]: code validation (contract 04 §3).
//! - [`rasm`]: the assembler and disassembler for the text form of a module.
//! - [`wire`]: the byte-level primitives both formats share.
//!
//! The contracts are in `docs/ravm/contracts/`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod instr;
pub mod module;
pub mod rasm;
pub mod rtf;
pub mod term;
pub mod validate;
pub mod wire;
