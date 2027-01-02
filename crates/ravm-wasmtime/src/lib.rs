//! The runtime as a Wasm module, run in Wasmtime (specification §12.4).
//!
//! This is the host that confirms that the Wasm build does what the
//! native one does, before Cloudflare is in the way, and the first user
//! of the boundary of contract 07 from outside it.
//!
//! - [`backing`] is what the module imports, over any store
//!   (`ravm_core::store::Store`): the SQLite file of `ravm-host`, or
//!   memory.
//! - [`wasm`] loads the module of `ravm-cf` and calls its exports.
//! - [`native`] is the same runtime without Wasm, over the same imports:
//!   what a run through the module is held against.
//!
//! Both sides are a [`Boundary`], so that whatever drives one drives the
//! other.

pub mod backing;
pub mod native;
pub mod wasm;

/// Why a call of the boundary gave nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The module answered with a negative result (contract 07 §3.7).
    #[error("the call was refused: {0}")]
    Refused(i32),
    /// The instance is to be dropped (contract 07 §6.4): the module
    /// trapped, or did what the contract does not allow.
    #[error("the instance failed: {0}")]
    Failed(String),
    /// The bytes are no module of this boundary.
    #[error("not a module of the boundary: {0}")]
    Module(String),
}

/// The result of a call of the boundary.
pub type Result<T> = core::result::Result<T, Error>;

/// The exports of the module (contract 07 §3, §5), as a host calls
/// them: the bytes of an input, and the bytes a call gives.
///
/// A negative result of the module is [`Error::Refused`] with its
/// number.
pub trait Boundary {
    /// `ravm_load`.
    ///
    /// # Errors
    ///
    /// As every call: what the module refused, or that the instance
    /// failed.
    fn load(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_hold`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn hold(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_release`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn release(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_fetching` (contract 07 §3.10).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn fetching(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_absent` (contract 07 §3.10).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn absent(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_retire` (contract 07 §3.10).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn retire(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_resources` (contract 09 §9.1).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn resources(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_open`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn open(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_advance`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn advance(&mut self, now: i64) -> Result<i32>;
    /// `ravm_run`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn run(&mut self) -> Result<i32>;
    /// `ravm_persist`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn persist(&mut self) -> Result<i32>;
    /// `ravm_next_timer`: the time, or `None` for −1.
    ///
    /// # Errors
    ///
    /// [`Error::Failed`].
    fn next_timer(&mut self) -> Result<Option<i64>>;
    /// `ravm_spawn`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn spawn(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_start` (contract 09 §9.1).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn start(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_begun` (contract 09 §9.3).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn begun(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_result` (contract 09 §9.3).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn result(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_send`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn send(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_whereis`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn whereis(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_status`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn status(&mut self) -> Result<Vec<u8>>;
    /// `ravm_take`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn take(&mut self) -> Result<Vec<u8>>;
    /// `ravm_channels` (contract 08 §10.1).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn channels(&mut self) -> Result<Vec<u8>>;
    /// `ravm_levels`: the levels the build runs at (contract 10 §6.2).
    ///
    /// # Errors
    ///
    /// None of the runtime's.
    fn levels(&mut self) -> Result<Vec<u8>>;

    /// `ravm_busy`: what the shard says of its load (contract 10 §3.1).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn busy(&mut self) -> Result<Vec<u8>>;
    /// `ravm_inspect`: what an actor of the shard, or with the serial 0
    /// the shard, is (contract 10 §4.5).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn inspect(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_tracing`: turns the trace on and off (contract 10 §5.1).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn tracing(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_trace`: the records of the trace since the last call
    /// (contract 10 §5.2).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn trace(&mut self) -> Result<Vec<u8>>;
    /// `ravm_batch`: the batch for the shard `peer`, or no bytes.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn batch(&mut self, peer: u32) -> Result<Vec<u8>>;
    /// `ravm_acked`.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn acked(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_deliver` (contract 08 §10.2).
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn deliver(&mut self, input: &[u8]) -> Result<Vec<u8>>;
    /// `ravm_check_store`: nothing if the checks hold, and what does not
    /// hold otherwise.
    ///
    /// # Errors
    ///
    /// As [`Boundary::load`].
    fn check_store(&mut self) -> Result<Vec<u8>>;
    /// What the imports were asked for so far.
    fn asked(&self) -> backing::Asked;
}
