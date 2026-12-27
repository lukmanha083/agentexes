//! COSE_Sign1 (RFC 9052) as contract C5 §3.3 has it: an array without a
//! tag, `alg`, the content type and `kid` protected, nothing unprotected.

use crate::Error;
use edge_core::cbor::{Value, decode};

/// The bytes of an Ed25519 signature.
pub const SIGNATURE: usize = 64;
/// The bytes that say which key signed.
pub type Kid = [u8; 8];

/// Labels of the protected header (RFC 9052 §3.1), and EdDSA.
const ALG: i64 = 1;
const CONTENT_TYPE: i64 = 3;
const KID: i64 = 4;
const EDDSA: i64 = -8;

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
        Value::text("Signature1"),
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
