//! What runs a shard outside a test: the stores of the native hosts, and
//! the native host itself.
//!
//! - [`sqlite`]: the store of a shard in a SQLite file (contract 06
//!   §2.4).
//! - [`native`]: one shard run over such a file, which goes on at the
//!   next start where it was. The program `ravm-host` is that.
//!
//! See `docs/ravm/contracts/06-persistence.md`, section 2.4.

pub mod native;
pub mod sqlite;
