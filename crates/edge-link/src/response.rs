//! What the gateway answers (contract C6 §3.2), as far as it can without a
//! twin: no goal, no messages, and no state or events taken.

use crate::{Error, request::document};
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
    /// Reads the payload of a response. What a device does not deal with
    /// yet is not looked at.
    ///
    /// # Errors
    ///
    /// If it is not one of version 1.
    pub fn decode(payload: &[u8]) -> Result<Self, Error> {
        document(payload)
            .and_then(|response| Self::of(&response))
            .ok_or(Error::Response)
    }

    fn of(response: &Value) -> Option<Self> {
        let int = |value: &Value| match value {
            &Value::Int(n) if n >= 0 => Some(n),
            _ => None,
        };
        if response.get("v") != Some(&Value::Int(1)) {
            return None;
        }
        let Value::Bytes(req_hash) = response.get("req_hash")? else {
            return None;
        };
        let error = match response.get("error") {
            None => None,
            Some(Value::Array(error)) => match error.as_slice() {
                [code, Value::Text(text)] => Some((int(code)?.try_into().ok()?, text.clone())),
                _ => return None,
            },
            Some(_) => return None,
        };
        Some(Self {
            req_hash: req_hash.as_slice().try_into().ok()?,
            now_ms: int(response.get("now_ms")?)?,
            up_ack: match response.get("up_ack") {
                None => None,
                Some(ack) => Some(int(ack)?),
            },
            error,
        })
    }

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
