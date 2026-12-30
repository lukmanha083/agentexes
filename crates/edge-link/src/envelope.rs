//! COSE_Sign1 (RFC 9052) as contract C5 §3.3 has it: an array without a
//! tag, `alg`, the content type and `kid` protected, nothing unprotected.

use crate::Error;
use edge_core::cbor::{Value, decode, head};

/// The bytes of an Ed25519 signature.
pub const SIGNATURE: usize = 64;
/// The bytes that say which key signed.
pub type Kid = [u8; 8];

/// Labels of the protected header (RFC 9052 §3.1), and EdDSA.
const ALG: i64 = 1;
const CONTENT_TYPE: i64 = 3;
const KID: i64 = 4;
const EDDSA: i64 = -8;
/// What a `Sig_structure` begins with.
const CONTEXT: &str = "Signature1";

/// What came, its signature not verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    /// The key it says it is signed by.
    pub kid: Kid,
    /// What was signed for.
    pub payload: Vec<u8>,
    /// The signature.
    pub signature: [u8; SIGNATURE],
    /// The bytes the signature has to be over.
    pub signed: Vec<u8>,
}

/// An envelope that waits for its signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsigned {
    /// The bytes to sign.
    pub signed: Vec<u8>,
    /// The envelope. Its last [`SIGNATURE`] bytes are those of the
    /// signature, and zero.
    pub envelope: Vec<u8>,
}

fn header(content_type: &str, kid: Kid) -> Vec<u8> {
    let entries = vec![
        (Value::Int(ALG), Value::Int(EDDSA)),
        (Value::Int(CONTENT_TYPE), Value::text(content_type)),
        (Value::Int(KID), Value::Bytes(kid.to_vec())),
    ];
    Value::Map(entries).encode()
}

/// The `Sig_structure` of RFC 9052 §4.4.
fn to_sign(protected: Vec<u8>, payload: Vec<u8>) -> Vec<u8> {
    Value::Array(vec![
        Value::text(CONTEXT),
        Value::Bytes(protected),
        Value::Bytes(Vec::new()),
        Value::Bytes(payload),
    ])
    .encode()
}

fn parts(bytes: &[u8]) -> Option<[Value; 4]> {
    let (value, taken) = decode(bytes, true).ok()?;
    match value {
        Value::Array(parts) if taken == bytes.len() => parts.try_into().ok(),
        _ => None,
    }
}

/// Reads an envelope of `content_type`.
///
/// # Errors
///
/// If it is none, or says anything the contract does not have it say.
pub fn open(bytes: &[u8], content_type: &str) -> Result<Envelope, Error> {
    let Some(
        [
            Value::Bytes(protected),
            Value::Map(unprotected),
            Value::Bytes(payload),
            Value::Bytes(signature),
        ],
    ) = parts(bytes)
    else {
        return Err(Error::Envelope);
    };
    // The one header there may be ends with the id of the key.
    let kid: Kid = *protected.last_chunk().ok_or(Error::Envelope)?;
    if !unprotected.is_empty() || protected != header(content_type, kid) {
        return Err(Error::Envelope);
    }
    Ok(Envelope {
        kid,
        signature: signature.try_into().map_err(|_| Error::Envelope)?,
        signed: to_sign(protected, payload.clone()),
        payload,
    })
}

/// Puts `payload` in an envelope of `content_type`, to be signed by the
/// key `kid`.
#[must_use]
pub fn seal(content_type: &str, kid: Kid, payload: Vec<u8>) -> Unsigned {
    let protected = header(content_type, kid);
    let envelope = Value::Array(vec![
        Value::Bytes(protected.clone()),
        Value::Map(Vec::new()),
        Value::Bytes(payload.clone()),
        Value::Bytes(vec![0; SIGNATURE]),
    ]);
    Unsigned {
        envelope: envelope.encode(),
        signed: to_sign(protected, payload),
    }
}

/// An envelope that is written in one buffer: `Sig_structure` and envelope
/// end alike up to the signature, so the first becomes the second by
/// writing over where it begins.
pub(crate) struct InPlace {
    bytes: Vec<u8>,
    /// Where the envelope begins, once it is one.
    start: usize,
    /// The one byte between header and payload that differs.
    unprotected: usize,
}

impl InPlace {
    /// Begins one whose payload has `length` bytes, which the caller then
    /// writes with [`InPlace::extend`].
    pub(crate) fn new(content_type: &str, kid: Kid, length: usize) -> Self {
        let mut bytes = vec![0x84];
        bytes.extend(Value::text(CONTEXT).encode());
        let start = bytes.len() - 1;
        bytes.extend(Value::Bytes(header(content_type, kid)).encode());
        let unprotected = bytes.len();
        bytes.push(0x40);
        head(&mut bytes, 2, length as u64);
        bytes.reserve_exact(length + 2 + SIGNATURE);
        Self {
            bytes,
            start,
            unprotected,
        }
    }

    pub(crate) fn extend(&mut self, payload: &[u8]) {
        self.bytes.extend_from_slice(payload);
    }

    /// The bytes to sign.
    pub(crate) fn signed(&self) -> &[u8] {
        &self.bytes
    }

    /// Makes it the envelope with `signature`.
    pub(crate) fn finish(&mut self, signature: &[u8; SIGNATURE]) {
        self.bytes[self.start] = 0x84;
        self.bytes[self.unprotected] = 0xa0;
        head(&mut self.bytes, 2, SIGNATURE as u64);
        self.bytes.extend_from_slice(signature);
    }

    /// The envelope, after [`InPlace::finish`].
    pub(crate) fn envelope(&self) -> &[u8] {
        &self.bytes[self.start..]
    }
}
