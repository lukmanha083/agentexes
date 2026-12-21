//! The announcement a device in development mode broadcasts (C5 §8.2): a
//! CBOR map of four text fields. It carries no secret.

/// What a device says about itself. The address to reach it at is the one
/// the datagram came from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Announce {
    /// Device identity (C5 §2).
    pub id: String,
    /// A name for people.
    pub name: String,
    /// Runtime ABI the device runs.
    pub abi: String,
    /// Chip family, such as `esp32`.
    pub chip: String,
}

/// CBOR major type 3 (text) and 5 (map), in the top three bits.
const TEXT: u8 = 0x60;
pub(crate) const MAP: u8 = 0xa0;

pub(crate) fn put_text(out: &mut Vec<u8>, text: &str) {
    // A field longer than 255 bytes is cut: none is meant to be.
    let mut len = text.len().min(255);
    while !text.is_char_boundary(len) {
        len -= 1;
    }
    match u8::try_from(len) {
        Ok(short @ 0..24) => out.push(TEXT | short),
        Ok(long) => out.extend_from_slice(&[TEXT | 24, long]),
        Err(_) => unreachable!("len is at most 255"),
    }
    out.extend_from_slice(&text.as_bytes()[..len]);
}

/// Reads one text string of at most 255 bytes from the front of `input`.
pub(crate) fn take_text<'a>(input: &mut &'a [u8]) -> Option<&'a str> {
    let (&head, rest) = input.split_first()?;
    let (len, rest) = match head {
        short if short & 0xe0 == TEXT && short & 0x1f < 24 => (usize::from(short & 0x1f), rest),
        long if long == TEXT | 24 => {
            let (&len, rest) = rest.split_first()?;
            (usize::from(len), rest)
        }
        _ => return None,
    };
    let (text, rest) = rest.split_at_checked(len)?;
    *input = rest;
    core::str::from_utf8(text).ok()
}

impl Announce {
    /// The datagram for this announcement.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![MAP | 4];
        for (key, value) in [
            ("id", &self.id),
            ("name", &self.name),
            ("abi", &self.abi),
            ("chip", &self.chip),
        ] {
            put_text(&mut out, key);
            put_text(&mut out, value);
        }
        out
    }

    /// An announcement from a datagram. A field this version does not know
    /// is skipped, so a later version may add one; a datagram that is not a
    /// small map of text to text, or that lacks an `id`, is not an
    /// announcement.
    pub fn decode(mut datagram: &[u8]) -> Option<Announce> {
        let (&head, rest) = datagram.split_first()?;
        if head & 0xe0 != MAP || head & 0x1f >= 24 {
            return None;
        }
        datagram = rest;
        let mut announce = Announce::default();
        for _ in 0..head & 0x1f {
            let key = take_text(&mut datagram)?;
            let value = take_text(&mut datagram)?.to_string();
            match key {
                "id" => announce.id = value,
                "name" => announce.name = value,
                "abi" => announce.abi = value,
                "chip" => announce.chip = value,
                _ => {}
            }
        }
        (datagram.is_empty() && !announce.id.is_empty()).then_some(announce)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Announce {
        Announce {
            id: "a842e3ab1a88".into(),
            name: "edge-ab1a88".into(),
            abi: "1.0".into(),
            chip: "esp32".into(),
        }
    }

    #[test]
    fn round_trips() {
        assert_eq!(Announce::decode(&sample().encode()), Some(sample()));
    }

    #[test]
    fn the_encoding_is_the_cbor_it_claims_to_be() {
        let announce = Announce {
            id: "ab".into(),
            ..Announce::default()
        };
        assert_eq!(
            announce.encode(),
            [
                0xa4, 0x62, b'i', b'd', 0x62, b'a', b'b', 0x64, b'n', b'a', b'm', b'e', 0x60, 0x63,
                b'a', b'b', b'i', 0x60, 0x64, b'c', b'h', b'i', b'p', 0x60,
            ]
        );
    }

    #[test]
    fn long_fields_use_a_length_byte_and_are_cut_at_255() {
        let mut announce = sample();
        announce.name = "n".repeat(40);
        assert_eq!(Announce::decode(&announce.encode()), Some(announce.clone()));
        announce.name = "é".repeat(200);
        let decoded = Announce::decode(&announce.encode()).expect("decodes");
        assert_eq!(decoded.name, "é".repeat(127));
    }

    #[test]
    fn unknown_fields_are_skipped() {
        let mut datagram = vec![MAP | 2];
        put_text(&mut datagram, "future");
        put_text(&mut datagram, "field");
        put_text(&mut datagram, "id");
        put_text(&mut datagram, "x");
        assert_eq!(
            Announce::decode(&datagram).map(|a| a.id),
            Some("x".to_string())
        );
    }

    #[test]
    fn what_is_not_an_announcement_is_refused() {
        let good = sample().encode();
        assert_eq!(Announce::decode(&[]), None);
        assert_eq!(Announce::decode(&good[..good.len() - 1]), None);
        let mut trailing = good.clone();
        trailing.push(0);
        assert_eq!(Announce::decode(&trailing), None);
        // A map of integers.
        assert_eq!(Announce::decode(&[0xa1, 0x01, 0x02]), None);
        // No id.
        let mut no_id = vec![MAP | 1];
        put_text(&mut no_id, "name");
        put_text(&mut no_id, "x");
        assert_eq!(Announce::decode(&no_id), None);
        // Every prefix of a good datagram, and every single-byte change,
        // is handled without a panic.
        for cut in 0..good.len() {
            let _ = Announce::decode(&good[..cut]);
            let mut changed = good.clone();
            changed[cut] ^= 0xff;
            let _ = Announce::decode(&changed);
        }
    }
}
