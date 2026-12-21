//! Request authentication (C5 §8.3): an HMAC-SHA256 under the pairing token,
//! over the request and a nonce that only ever grows.

use sha2::{Digest, Sha256};

use crate::{hex, unhex};

/// Header that carries `<nonce>.<hmac>`.
pub const AUTH_HEADER: &str = "Edge-Auth";
/// Bytes in a pairing token.
pub const TOKEN_LEN: usize = 32;
/// A pairing token: the secret a device and its developer share.
pub type Token = [u8; TOKEN_LEN];

const BLOCK: usize = 64;

/// A token from its 64 hexadecimal digits.
pub fn parse_token(text: &str) -> Option<Token> {
    unhex(text.trim())?.try_into().ok()
}

fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

/// HMAC-SHA256 (RFC 2104). The key is a token, shorter than a block, so it
/// is padded and never hashed first.
fn hmac(key: &Token, parts: &[&[u8]]) -> [u8; 32] {
    let (mut inner, mut outer) = ([0x36u8; BLOCK], [0x5cu8; BLOCK]);
    for (i, k) in key.iter().enumerate() {
        inner[i] ^= k;
        outer[i] ^= k;
    }
    let mut message: Vec<&[u8]> = vec![&inner];
    message.extend_from_slice(parts);
    let digest = sha256(&message);
    sha256(&[&outer, &digest])
}

/// The signature of one request: HMAC-SHA256 under `token` of
/// `method "\n" target "\n" nonce "\n"` followed by the 32 bytes of
/// SHA-256(`body`). `target` is the request target as sent, query included;
/// the nonce is in decimal.
pub fn sign(token: &Token, method: &str, target: &str, nonce: u64, body: &[u8]) -> [u8; 32] {
    let nonce = nonce.to_string();
    hmac(
        token,
        &[
            method.as_bytes(),
            b"\n",
            target.as_bytes(),
            b"\n",
            nonce.as_bytes(),
            b"\n",
            &sha256(&[body]),
        ],
    )
}

/// The value of the [`AUTH_HEADER`] for one request.
pub fn authorization(token: &Token, method: &str, target: &str, nonce: u64, body: &[u8]) -> String {
    format!("{nonce}.{}", hex(&sign(token, method, target, nonce, body)))
}

/// Checks the [`AUTH_HEADER`] of a request against `token`, and gives the
/// request's nonce when the signature is right. Whether that nonce is new
/// is for the caller to decide: this function keeps no state.
pub fn verify(token: &Token, method: &str, target: &str, body: &[u8], header: &str) -> Option<u64> {
    let (nonce, mac) = header.trim().split_once('.')?;
    // Decimal digits only: `parse` alone would also take a leading `+`,
    // and two spellings of one nonce must not both be valid.
    if nonce.is_empty() || !nonce.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let nonce: u64 = nonce.parse().ok()?;
    let given: [u8; 32] = unhex(mac)?.try_into().ok()?;
    let expected = sign(token, method, target, nonce, body);
    // Every byte is compared, so that the time taken does not tell how
    // many leading bytes of a forged signature were right.
    let differing = given
        .iter()
        .zip(&expected)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    (differing == 0).then_some(nonce)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4231, test case 1, with its 20-byte key padded with zeros to a
    /// token: HMAC pads a short key with zeros itself, so the result is the
    /// same.
    #[test]
    fn hmac_matches_rfc_4231() {
        let mut key = [0u8; TOKEN_LEN];
        key[..20].fill(0x0b);
        assert_eq!(
            hex(&hmac(&key, &[b"Hi ", b"There"])),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn a_signed_request_verifies() {
        let token = [7u8; TOKEN_LEN];
        let header = authorization(&token, "PUT", "/v1/run", 42, b"module");
        assert_eq!(
            verify(&token, "PUT", "/v1/run", b"module", &header),
            Some(42)
        );
    }

    #[test]
    fn any_change_to_the_request_is_refused() {
        let token = [7u8; TOKEN_LEN];
        let header = authorization(&token, "PUT", "/v1/run", 42, b"module");
        let other = [8u8; TOKEN_LEN];
        assert_eq!(verify(&other, "PUT", "/v1/run", b"module", &header), None);
        assert_eq!(verify(&token, "GET", "/v1/run", b"module", &header), None);
        assert_eq!(verify(&token, "PUT", "/v1/info", b"module", &header), None);
        assert_eq!(verify(&token, "PUT", "/v1/run", b"modulf", &header), None);
        let moved = header.replacen("42.", "43.", 1);
        assert_eq!(verify(&token, "PUT", "/v1/run", b"module", &moved), None);
    }

    /// Without the separators, a digit could move between the target and
    /// the nonce and leave the signed bytes unchanged.
    #[test]
    fn target_and_nonce_cannot_trade_digits() {
        let token = [7u8; TOKEN_LEN];
        assert_ne!(
            sign(&token, "GET", "/v1/logs?after=1", 23, b""),
            sign(&token, "GET", "/v1/logs?after=12", 3, b"")
        );
    }

    #[test]
    fn malformed_headers_are_refused() {
        let token = [7u8; TOKEN_LEN];
        let mac = hex(&sign(&token, "GET", "/", 1, b""));
        for header in [
            String::new(),
            mac.clone(),
            format!(".{mac}"),
            format!("+1.{mac}"),
            format!("1.{}", &mac[..62]),
            "1.zz".to_string(),
        ] {
            assert_eq!(verify(&token, "GET", "/", b"", &header), None, "{header}");
        }
        assert_eq!(
            verify(&token, "GET", "/", b"", &format!("1.{mac}")),
            Some(1)
        );
    }

    #[test]
    fn tokens_parse_from_hex() {
        assert_eq!(parse_token(&"ab".repeat(32)), Some([0xab; TOKEN_LEN]));
        assert_eq!(parse_token(&"ab".repeat(31)), None);
        assert_eq!(parse_token(""), None);
    }
}
