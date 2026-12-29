//! What a device sends (contract C6 §3.1).

use crate::Error;
use edge_core::cbor::{Value, decode};

/// The id of a device, a UUID.
pub type DeviceId = [u8; 16];

/// The most bytes of a topic (C6 §6.1).
pub const TOPIC: usize = 128;
/// The most levels of a topic (C6 §6.1).
const LEVELS: usize = 8;

/// A message of a device to the cloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// Its number, by which it is acknowledged.
    pub seq: u64,
    /// What it is about.
    pub topic: String,
    /// What the container published.
    pub payload: Vec<u8>,
}

/// The parts of a request that the gateway deals with. The others are the
/// twin's, and are not looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// Who sends it.
    pub device: DeviceId,
    /// The messages, their numbers rising.
    pub up: Vec<Message>,
}

pub(crate) fn document(payload: &[u8]) -> Option<Value> {
    let (value, taken) = decode(payload, true).ok()?;
    (taken == payload.len()).then_some(value)
}

fn device_of(request: &Value) -> Option<DeviceId> {
    match request.get("device")? {
        Value::Bytes(id) => id.as_slice().try_into().ok(),
        _ => None,
    }
}

/// The device a payload says it is from: all that may be read of it
/// before its signature is verified.
///
/// # Errors
///
/// If it does not say so.
pub fn device(payload: &[u8]) -> Result<DeviceId, Error> {
    document(payload)
        .and_then(|request| device_of(&request))
        .ok_or(Error::Request)
}

fn number(value: &Value) -> Option<u64> {
    match value {
        &Value::Int(n) => n.try_into().ok(),
        _ => None,
    }
}

/// Whether a message may have this topic (C6 §6.1).
pub(crate) fn is_topic(topic: &str) -> bool {
    (1..=TOPIC).contains(&topic.len()) && topic.split('/').count() <= LEVELS
}

fn message(value: &Value) -> Option<Message> {
    let Value::Array(parts) = value else {
        return None;
    };
    let [seq, Value::Text(topic), Value::Bytes(payload), flags] = parts.as_slice() else {
        return None;
    };
    number(flags)?;
    is_topic(topic).then_some(Message {
        seq: number(seq)?,
        topic: topic.clone(),
        payload: payload.clone(),
    })
}

impl Request {
    /// Reads the payload of a request.
    ///
    /// # Errors
    ///
    /// If it is not one of version 1.
    pub fn decode(payload: &[u8]) -> Result<Self, Error> {
        document(payload)
            .and_then(|request| Self::of(&request))
            .ok_or(Error::Request)
    }

    fn of(request: &Value) -> Option<Self> {
        if request.get("v") != Some(&Value::Int(1)) {
            return None;
        }
        number(request.get("ctr")?)?;
        let Value::Array(up) = request.get("up")? else {
            return None;
        };
        let up: Vec<Message> = up.iter().map(message).collect::<Option<_>>()?;
        up.is_sorted_by(|a, b| a.seq < b.seq).then_some(Self {
            device: device_of(request)?,
            up,
        })
    }
}
