//! The requests and responses of the cloud link as bytes (contract C6 §2,
//! §3). Nothing here signs or verifies: the caller is given the bytes that
//! a signature is over, and does it with what its platform has.
//!
//! [`Link`] is the device's side: what waits, what a request carries and
//! what an answer changes. [`Pace`] says when to send. Both are without
//! clock, flash and network, which the device has.

mod client;
mod envelope;
mod pace;
mod request;
mod response;

pub use client::{
    Answer, BLOCK, Link, Marks, QUEUE_BYTES, QUEUE_MESSAGES, REQUEST_BYTES, Sent, Status, Unsent,
};
pub use envelope::{Envelope, Kid, SIGNATURE, Unsigned, open, seal};
pub use pace::Pace;
pub use request::{DeviceId, Message, Request, TOPIC, device};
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
    /// Not a response of version 1 (C6 §3.2).
    Response,
    /// Not signed by the server's key.
    Signature,
    /// The answer to another request.
    Other,
}
