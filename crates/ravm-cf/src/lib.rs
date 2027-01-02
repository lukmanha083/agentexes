//! The runtime as a Wasm module (contract 07): one shard of `ravm-core`
//! with the modules of `ravm-std`, behind plain exports, over a store
//! whose operations are imports.
//!
//! - [`runtime`]: what the exports do, over bytes: a [`runtime::Runtime`]
//!   is one instance of the module, without the module around it. It is
//!   what the tests run natively.
//! - [`host`]: the imports as a trait ([`host::Host`]), and the store
//!   that is made of them ([`host::HostStore`]). The shard uses it under
//!   `ravm_core::pending`, which keeps the open transaction in memory
//!   and gives it to the host whole (contract 07 §4.3). The two imports
//!   that are not a store's are what an immediate host call reaches
//!   (contract 09 §9.2).
//! - `abi`, for `wasm32-unknown-unknown` only: the exports and imports
//!   themselves, the two buffers, and the one instance. It is the only
//!   place of the workspace where `unsafe` is written: a function is
//!   exported under its name, and an imported one is declared, by
//!   nothing else. No pointer is read or written through there.
//!
//! Built for a host with
//! `cargo build --profile wasm-release --target wasm32-unknown-unknown -p ravm-cf`.

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod abi;
pub mod host;
pub mod runtime;

/// The number of the boundary (contract 07 §1.2).
pub const ABI: i32 = 16;
