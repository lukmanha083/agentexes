//! The parts of the edge runtime that do not depend on a chip, so that they
//! run, and are tested, on a laptop: the firmware supplies the flash, the
//! clock and the WebAssembly runtime, and is otherwise glue (edge/README.md).

pub mod cbor;
pub mod exit;
pub mod grants;
pub mod handles;
pub mod instance;
pub mod ipc;
pub mod manifest;
pub mod store;

/// An error of the host API, by its code in the shared table of the
/// contracts' README. A host function returns the negated code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Errno {
    /// The caller's grants do not allow this.
    PermissionDenied = 1,
    /// An argument is malformed or out of range.
    InvalidArgument = 2,
    /// A handle, key or name does not exist, or is stale.
    NoSuchResource = 3,
    /// An exclusive resource is held by another container.
    AlreadyInUse = 4,
    /// A limit of the caller would be passed.
    QuotaExceeded = 5,
    /// Nothing is ready now; wait for an event.
    WouldBlock = 6,
    /// The pid does not exist or has ended.
    NoSuchProcess = 8,
    /// This device or firmware does not have it.
    NotSupported = 9,
    /// The hardware failed.
    IoError = 10,
    /// The result does not fit the buffer it was to be written to.
    BufferTooSmall = 11,
    /// Flash or storage is full.
    NoSpace = 15,
    /// The receiver cannot take more now.
    Busy = 17,
}

impl Errno {
    /// What a host function returns for this error.
    pub fn status(self) -> i32 {
        -(self as i32)
    }
}
