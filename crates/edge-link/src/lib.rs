//! The requests and responses of the cloud link as bytes (contract C6 §2,
//! §3). Nothing here signs or verifies: the caller is given the bytes that
//! a signature is over, and does it with what its platform has.

mod envelope;
mod request;
mod response;

pub use envelope::{Envelope, Kid, SIGNATURE, Unsigned, open, seal};
pub use request::{DeviceId, Message, Request, device};
pub use response::Response;

/// The content type of a request.
pub const REQUEST: &str = "edge-link-req";
/// The content type of a response.
pub const RESPONSE: &str = "edge-link-res";

/// Why bytes are refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not an envelope of the type that was asked for (C5 §3.3).
    Envelope,
    /// Not a request of version 1 (C6 §3.1).
    Request,
}
