//! What the gateway answers (contract C6 §3.2), as far as it can without a
//! twin: no goal, no messages, and no state or events taken.

use edge_core::cbor::Value;

/// An answer to a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    /// The SHA-256 of the envelope it answers.
    pub req_hash: [u8; 32],
    /// The time, by which the device sets its clock.
    pub now_ms: i64,
    /// The last message that the device may drop, if any.
    pub up_ack: Option<i64>,
    /// What was wrong: a code of the contracts, and a text for a person.
    pub error: Option<(u16, String)>,
}

impl Response {
    /// Its payload.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut entries = vec![
            ("v", Value::Int(1)),
            ("req_hash", Value::Bytes(self.req_hash.to_vec())),
            ("now_ms", Value::Int(self.now_ms)),
            ("events_ack", Value::Int(0)),
            ("down", Value::Array(Vec::new())),
        ];
        entries.extend(self.up_ack.map(|seq| ("up_ack", Value::Int(seq))));
        entries.extend(self.error.as_ref().map(|(code, text)| {
            let error = vec![Value::Int((*code).into()), Value::text(text)];
            ("error", Value::Array(error))
        }));
        let entries = entries.into_iter().map(|(k, v)| (Value::text(k), v));
        Value::Map(entries.collect()).encode()
    }
}
