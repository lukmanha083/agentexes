//! The bytes of the cloud link for the gateway (`edge/gateway/`), as a Wasm
//! module without imports. The exports are in `abi.rs`; what they do is
//! here, each from the bytes of its input to those of its output. Numbers
//! are little-endian.

#[cfg(target_arch = "wasm32")]
mod abi;

use edge_link::{REQUEST, RESPONSE, Request, Response, device, open, seal};

/// Why a call gave nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Refusal {
    /// The bytes of a device are not what they have to be.
    Device = -1,
    /// The input is not that of the call, or another call is under way.
    Call = -2,
}

impl From<edge_link::Error> for Refusal {
    fn from(_: edge_link::Error) -> Self {
        Self::Device
    }
}

type Answer = Result<Vec<u8>, Refusal>;

/// The envelope of a request to `device (16), signature (64), the bytes it
/// has to be over`.
///
/// # Errors
///
/// If it is no envelope of a request, or its `kid` is not that of the device
/// it is from.
pub fn envelope(input: &[u8]) -> Answer {
    let envelope = open(input, REQUEST)?;
    let device = device(&envelope.payload)?;
    if !device.starts_with(&envelope.kid) {
        return Err(Refusal::Device);
    }
    Ok([&device[..], &envelope.signature, &envelope.signed].concat())
}

/// The envelope of a request to its messages, each as `seq: u64, length of
/// the topic: u32, length of the payload: u32, topic, payload`. For after
/// its signature was verified.
///
/// # Errors
///
/// If it is no request of version 1.
pub fn messages(input: &[u8]) -> Answer {
    let mut out = Vec::new();
    for message in Request::decode(&open(input, REQUEST)?.payload)?.up {
        out.extend(message.seq.to_le_bytes());
        out.extend((message.topic.len() as u32).to_le_bytes());
        out.extend((message.payload.len() as u32).to_le_bytes());
        out.extend(message.topic.as_bytes());
        out.extend(message.payload);
    }
    Ok(out)
}

/// `req_hash (32), kid (8), now: i64, up_ack: i64 or -1, code: u16 or 0,
/// text` to `length: u32, the envelope of the response, the bytes to sign`.
/// The envelope is that long and ends with room for the signature.
///
/// # Errors
///
/// If the input is not that.
pub fn response(input: &[u8]) -> Answer {
    let mut rest = input;
    let req_hash = take(&mut rest)?;
    let kid = take(&mut rest)?;
    let now_ms = i64::from_le_bytes(take(&mut rest)?);
    let up_ack = i64::from_le_bytes(take(&mut rest)?);
    let code = u16::from_le_bytes(take(&mut rest)?);
    let text = std::str::from_utf8(rest).map_err(|_| Refusal::Call)?;
    let response = Response {
        req_hash,
        now_ms,
        up_ack: (up_ack >= 0).then_some(up_ack),
        error: (code != 0).then(|| (code, text.to_owned())),
    };
    let unsigned = seal(RESPONSE, kid, response.encode());
    let length = (unsigned.envelope.len() as u32).to_le_bytes();
    Ok([&length[..], &unsigned.envelope, &unsigned.signed].concat())
}

fn take<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N], Refusal> {
    let (taken, left) = rest.split_first_chunk().ok_or(Refusal::Call)?;
    *rest = left;
    Ok(*taken)
}
