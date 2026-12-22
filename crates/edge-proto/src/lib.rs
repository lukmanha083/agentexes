//! The development channel of the edge runtime as both of its ends see it
//! (contract C5 §8): how a request is signed and checked, and how a device
//! announces itself. The device's agent and the `edge` command line both
//! build on this crate, so the two cannot disagree about a byte.

mod announce;
mod auth;
mod container;
mod logs;
mod module;

pub use announce::Announce;
pub use auth::{AUTH_HEADER, TOKEN_LEN, Token, authorization, parse_token, sign, verify};
pub use container::{TRANSIENT, dev_id, dev_manifest, dev_manifest_name, valid_name};
pub use logs::{LOG_LINE_BYTES, LOG_LINES, LogRing, parse_log_line};
pub use module::{HOST_API, capabilities as module_capabilities, refusal as module_refusal};

/// TCP port of the development agent's HTTP API.
pub const DEV_PORT: u16 = 9000;
/// UDP port a device broadcasts its [`Announce`] to.
pub const ANNOUNCE_PORT: u16 = 1990;
/// Header that carries the runtime ABI the request was built for.
pub const ABI_HEADER: &str = "Edge-ABI";
/// The runtime ABI of this version of the channel.
pub const ABI: &str = "1.0";
/// Largest module the channel takes: the device holds the whole request
/// in RAM, next to the running containers, before it runs or stores it.
pub const MAX_MODULE: usize = 64 * 1024;

/// Whether a device of runtime ABI [`ABI`] runs what was built for
/// `requested`: the same major version, and a minor one it already has.
pub fn abi_runs(requested: &str) -> bool {
    // Decimal digits only: `parse` alone would also take a leading `+`.
    let number = |text: &str| {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse::<u32>().ok()
    };
    let version = |text: &str| {
        let (major, minor) = text.split_once('.')?;
        Some((number(major)?, number(minor)?))
    };
    match (version(requested), version(ABI)) {
        (Some((major, minor)), Some((ours, our_minor))) => major == ours && minor <= our_minor,
        _ => false,
    }
}

/// The value of `key` in a `dev.local.toml`: lines of `key = "value"`, with
/// an optional comment after the value. Not TOML: a value has no escapes.
pub fn local_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let (_, value) = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(name, _)| name.trim() == key)?;
    let value = value.trim();
    match value.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').map(|(inside, _)| inside),
        None => value.split('#').next().map(str::trim_end),
    }
}

/// Lower-case hexadecimal of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 15)] as char);
    }
    out
}

/// The bytes that `text` spells in hexadecimal, of either case.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits = text.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits
        .chunks(2)
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            u8::try_from(high << 4 | low).ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_is_matched_by_major_and_minor() {
        assert!(abi_runs("1.0"));
        for other in ["1.1", "2.0", "0.9", "1", "1.", ".0", "1.0.0", "+1.0", ""] {
            assert!(!abi_runs(other), "{other}");
        }
    }

    #[test]
    fn local_values_are_read_with_and_without_a_comment() {
        let text = "# a comment\nssid = \"my net\"\npassword = \"a=b#c\"   # kept whole\ntoken = abc # bare\nopen = \"x\n";
        assert_eq!(local_value(text, "ssid"), Some("my net"));
        assert_eq!(local_value(text, "password"), Some("a=b#c"));
        assert_eq!(local_value(text, "token"), Some("abc"));
        assert_eq!(local_value(text, "open"), None);
        assert_eq!(local_value(text, "missing"), None);
    }

    #[test]
    fn hex_round_trips() {
        let bytes = [0x00, 0x0f, 0xa5, 0xff];
        assert_eq!(hex(&bytes), "000fa5ff");
        assert_eq!(unhex("000FA5ff"), Some(bytes.to_vec()));
    }

    #[test]
    fn unhex_refuses_what_is_not_hex() {
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("zz"), None);
        assert_eq!(unhex("+1"), None);
    }
}
