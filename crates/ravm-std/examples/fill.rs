//! Takes memory until no more is given: a program for
//! `wasm32-unknown-unknown` that the experiments Worker runs to see what
//! a runtime in Wasm meets near the limit of an isolate (specification
//! §18, fact 9; `docs/ravm/platform.md`).
//!
//! ```sh
//! cargo build --profile wasm-release --target wasm32-unknown-unknown \
//!     -p ravm-std --example fill
//! ```
//!
//! It asks for a mebibyte at a time, in a way that can be refused, writes
//! to all of it, and ends with the number of mebibytes it was given, or
//! with 255 for that many and more. It lets go of them all at its end,
//! which gives nothing back to the host: the memory of a Wasm program
//! does not shrink.

use std::process::ExitCode;

const MIB: usize = 1024 * 1024;

fn main() -> ExitCode {
    let mut held: Vec<Vec<u8>> = Vec::new();
    while held.len() < 255 {
        let mut piece = Vec::new();
        if piece.try_reserve_exact(MIB).is_err() || held.try_reserve(1).is_err() {
            break;
        }
        // Written to, so that the host must have it.
        piece.resize(MIB, 0xa5);
        held.push(piece);
    }
    ExitCode::from(u8::try_from(held.len()).unwrap_or(u8::MAX))
}
