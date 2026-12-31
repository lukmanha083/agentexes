//! A sandbox for running shell commands: a user-mode RISC-V emulator with a
//! small Linux system call layer and an in-memory file system.
//!
//! There is no guest kernel. Unmodified static RISC-V Linux programs run on
//! an interpreter ([`cpu`]), and the system calls they make are answered here
//! ([`Sandbox`]). The crate has no I/O and no platform types: it runs
//! natively, under Wasmtime and in a Cloudflare Durable Object.

#![no_std]

extern crate alloc;

pub mod cpu;
mod elf;
pub mod fs;
pub mod image;
mod kernel;
pub mod mem;
mod sys;

pub use fs::{Errno, Fs};
pub use kernel::{
    CODE_PAGES, ExecRequest, ExecResult, ExitStatus, HostCall, Limits, Sandbox, Step,
};
