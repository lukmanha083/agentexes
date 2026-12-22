//! How the development channel names a container it installs, until the
//! manifest of contract C1 gives a container its name and identity.

use sha2::{Digest, Sha256};

use crate::announce::{MAP, put_text, take_text};

/// Name of the one transient container, which `PUT /v1/run` replaces.
pub const TRANSIENT: &str = "run";

/// Whether `name` may name an installed container (C1 §2): 1 to 31 bytes,
/// a lower-case letter, then lower-case letters, digits and hyphens. Not
/// [`TRANSIENT`], which is taken.
pub fn valid_name(name: &str) -> bool {
    let rest = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=31).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name.bytes().all(rest)
        && name != TRANSIENT
}

/// The identity of the container the development channel installs as
/// `name`: the same at every install, so that a new module replaces the old.
pub fn dev_id(name: &str) -> [u8; 16] {
    let mut hash = Sha256::new();
    hash.update(b"edge-dev\n");
    hash.update(name.as_bytes());
    let mut id = [0; 16];
    id.copy_from_slice(&hash.finalize()[..16]);
    id
}

/// What the development channel stores as a container's manifest for now:
/// a CBOR map with the one key `name`.
pub fn dev_manifest(name: &str) -> Vec<u8> {
    let mut manifest = vec![MAP | 1];
    put_text(&mut manifest, "name");
    put_text(&mut manifest, name);
    manifest
}

/// The name in a manifest made by [`dev_manifest`].
pub fn dev_manifest_name(mut manifest: &[u8]) -> Option<&str> {
    let (&head, rest) = manifest.split_first()?;
    manifest = rest;
    if head != MAP | 1 || take_text(&mut manifest)? != "name" {
        return None;
    }
    let name = take_text(&mut manifest)?;
    (manifest.is_empty() && valid_name(name)).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_manifest_s_rule() {
        for good in ["a", "blink", "gas-sensor-2", &"a".repeat(31)] {
            assert!(valid_name(good), "{good}");
        }
        for bad in [
            "",
            "2fast",
            "-a",
            "Blink",
            "a_b",
            "a/b",
            "a b",
            "run",
            &"a".repeat(32),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_name_has_one_identity() {
        assert_eq!(dev_id("blink"), dev_id("blink"));
        assert_ne!(dev_id("blink"), dev_id("blink2"));
    }

    #[test]
    fn the_stored_manifest_gives_the_name_back() {
        let manifest = dev_manifest("gas-sensor");
        assert_eq!(manifest[0], 0xa1);
        assert_eq!(dev_manifest_name(&manifest), Some("gas-sensor"));
        assert_eq!(dev_manifest_name(&manifest[..5]), None);
        assert_eq!(dev_manifest_name(&dev_manifest("Not A Name")), None);
        assert_eq!(dev_manifest_name(&[]), None);
        let mut longer = manifest.clone();
        longer.push(0);
        assert_eq!(dev_manifest_name(&longer), None);
    }
}
