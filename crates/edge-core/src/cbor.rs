//! The Edge Data Model of contract C3 §2: the part of CBOR in which
//! manifests, goals and messages are written, and its deterministic
//! encoding (RFC 8949 §4.2.1).

use core::fmt;

/// Deepest nesting a decoder follows (C3 §2.2).
pub const MAX_DEPTH: usize = 16;
/// Most entries of one array or map (C3 §2.2).
pub const MAX_ENTRIES: u64 = 4096;

/// Most values of one document, the nested ones counted, that
/// [`decode`] reads: what a message of the largest size could hold.
pub const MAX_VALUES: usize = 65_536;

/// A value of the Edge Data Model.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// An integer of 64 bits.
    Int(i64),
    /// A float: finite, and not −0.0.
    Float(f64),
    /// A bool.
    Bool(bool),
    /// Null.
    Null,
    /// Bytes.
    Bytes(Vec<u8>),
    /// Text.
    Text(String),
    /// An array.
    Array(Vec<Value>),
    /// A map, in the order of the encoding: for a deterministic document,
    /// sorted by the encoded keys.
    Map(Vec<(Value, Value)>),
}

/// Why bytes are not a value of the Edge Data Model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The bytes end inside a value.
    Truncated,
    /// A length or an integer is not in its shortest form, or the keys of
    /// a map are not sorted, where the document must be deterministic.
    NotDeterministic,
    /// A map has the same key twice.
    DuplicateKey,
    /// A map has a key that is not an integer, bytes or text, or has both
    /// a text key and a bytes key.
    Key,
    /// An integer outside i64.
    Range,
    /// A float that is not 64 bits wide, not finite, or −0.0.
    Float,
    /// A text that is not UTF-8.
    Text,
    /// Nested deeper than [`MAX_DEPTH`].
    Depth,
    /// An array or a map with more than [`MAX_ENTRIES`] entries.
    Entries,
    /// A tag, an indefinite length, `undefined` or another simple value.
    Unsupported,
    /// More values than the reader was allowed to read.
    Values,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Truncated => "it ends inside a value",
            Error::NotDeterministic => "its encoding is not the deterministic one",
            Error::DuplicateKey => "a map has a key twice",
            Error::Key => "a map has a key that may not be one",
            Error::Range => "an integer is outside 64 bits",
            Error::Float => "a float is not a finite 64-bit one",
            Error::Text => "a text is not UTF-8",
            Error::Depth => "it is nested too deep",
            Error::Entries => "an array or a map has too many entries",
            Error::Unsupported => "it uses a part of CBOR that is not allowed",
            Error::Values => "it has too many values",
        })
    }
}

/// Decodes the one value at the start of `bytes`, and says how many bytes
/// it took. With `deterministic`, refuses what a deterministic encoder
/// would not have written (C3 §2.3).
pub fn decode(bytes: &[u8], deterministic: bool) -> Result<(Value, usize), Error> {
    decode_within(bytes, deterministic, MAX_VALUES)
}

/// As [`decode`], and refuses a document of more than `values` values,
/// the nested ones counted: what bounds the memory the decoded document
/// takes, whatever its bytes claim.
pub fn decode_within(
    bytes: &[u8],
    deterministic: bool,
    values: usize,
) -> Result<(Value, usize), Error> {
    let mut reader = Reader {
        bytes,
        at: 0,
        deterministic,
        values,
    };
    let value = reader.value(0)?;
    Ok((value, reader.at))
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    deterministic: bool,
    /// Values that may still be read.
    values: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let end = self.at.checked_add(len).ok_or(Error::Truncated)?;
        let taken = self.bytes.get(self.at..end).ok_or(Error::Truncated)?;
        self.at = end;
        Ok(taken)
    }

    /// The argument of a head whose low five bits are `info`.
    fn argument(&mut self, info: u8) -> Result<u64, Error> {
        let (value, least) = match info {
            0..=23 => return Ok(u64::from(info)),
            24 => (u64::from(self.take(1)?[0]), 24),
            25 => {
                let b = self.take(2)?;
                (u64::from(u16::from_be_bytes([b[0], b[1]])), 1 << 8)
            }
            26 => {
                let b = self.take(4)?;
                (
                    u64::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]])),
                    1 << 16,
                )
            }
            27 => {
                let mut wide = [0; 8];
                wide.copy_from_slice(self.take(8)?);
                (u64::from_be_bytes(wide), 1 << 32)
            }
            // 28 to 30 are reserved, 31 is an indefinite length.
            _ => return Err(Error::Unsupported),
        };
        if self.deterministic && value < least {
            return Err(Error::NotDeterministic);
        }
        Ok(value)
    }

    fn entries(&mut self, info: u8) -> Result<usize, Error> {
        let entries = self.argument(info)?;
        if entries > MAX_ENTRIES {
            return Err(Error::Entries);
        }
        Ok(entries as usize)
    }

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        self.values = self.values.checked_sub(1).ok_or(Error::Values)?;
        let head = self.take(1)?[0];
        let (major, info) = (head >> 5, head & 0x1f);
        Ok(match major {
            0 => Value::Int(i64::try_from(self.argument(info)?).map_err(|_| Error::Range)?),
            1 => {
                let n = i64::try_from(self.argument(info)?).map_err(|_| Error::Range)?;
                Value::Int(-1 - n)
            }
            2 | 3 => {
                let len = usize::try_from(self.argument(info)?).map_err(|_| Error::Truncated)?;
                let bytes = self.take(len)?;
                if major == 2 {
                    Value::Bytes(bytes.to_vec())
                } else {
                    Value::Text(
                        core::str::from_utf8(bytes)
                            .map_err(|_| Error::Text)?
                            .to_string(),
                    )
                }
            }
            4 | 5 if depth >= MAX_DEPTH => return Err(Error::Depth),
            4 => {
                let entries = self.entries(info)?;
                let mut array = Vec::new();
                for _ in 0..entries {
                    array.push(self.value(depth + 1)?);
                }
                Value::Array(array)
            }
            5 => self.map(info, depth)?,
            6 => return Err(Error::Unsupported),
            _ => match info {
                20 => Value::Bool(false),
                21 => Value::Bool(true),
                22 => Value::Null,
                27 => {
                    let mut wide = [0; 8];
                    wide.copy_from_slice(self.take(8)?);
                    let float = f64::from_bits(u64::from_be_bytes(wide));
                    if !float.is_finite() || (float == 0.0 && float.is_sign_negative()) {
                        return Err(Error::Float);
                    }
                    Value::Float(float)
                }
                25 | 26 => return Err(Error::Float),
                _ => return Err(Error::Unsupported),
            },
        })
    }

    fn map(&mut self, info: u8, depth: usize) -> Result<Value, Error> {
        let entries = self.entries(info)?;
        let mut map: Vec<(Value, Value)> = Vec::new();
        // The encoded keys, to compare them as the encoding sorts them.
        let mut keys: Vec<&[u8]> = Vec::new();
        let (mut text, mut bytes) = (false, false);
        for _ in 0..entries {
            let from = self.at;
            let key = self.value(depth + 1)?;
            match key {
                Value::Int(_) => {}
                Value::Text(_) => text = true,
                Value::Bytes(_) => bytes = true,
                _ => return Err(Error::Key),
            }
            let encoded = &self.bytes[from..self.at];
            match keys.last().map(|last| (*last).cmp(encoded)) {
                Some(core::cmp::Ordering::Equal) => return Err(Error::DuplicateKey),
                Some(core::cmp::Ordering::Greater) if self.deterministic => {
                    return Err(Error::NotDeterministic);
                }
                _ => {}
            }
            // Sorted keys in their shortest form differ when their bytes
            // do; elsewhere one key may be written in two ways.
            if !self.deterministic && map.iter().any(|(other, _)| *other == key) {
                return Err(Error::DuplicateKey);
            }
            keys.push(encoded);
            map.push((key, self.value(depth + 1)?));
        }
        if text && bytes {
            return Err(Error::Key);
        }
        Ok(Value::Map(map))
    }
}

/// Writes the head of an item in its shortest form: its major type and its
/// argument, which for bytes and text is their length and for arrays and
/// maps the number of their entries. For who writes an item larger than
/// what should be copied.
pub fn head(out: &mut Vec<u8>, major: u8, argument: u64) {
    let major = major << 5;
    match argument {
        0..=23 => out.push(major | argument as u8),
        24..=0xff => out.extend([major | 24, argument as u8]),
        0x100..=0xffff => {
            out.push(major | 25);
            out.extend((argument as u16).to_be_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(major | 26);
            out.extend((argument as u32).to_be_bytes());
        }
        _ => {
            out.push(major | 27);
            out.extend(argument.to_be_bytes());
        }
    }
}

impl Value {
    /// The deterministic encoding of the value (C3 §2.3): shortest forms,
    /// and the keys of every map sorted by their encoded bytes, whatever
    /// their order here.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(&mut out);
        out
    }

    fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Value::Int(n) if *n >= 0 => head(out, 0, *n as u64),
            Value::Int(n) => head(out, 1, !*n as u64),
            Value::Float(float) => {
                out.push(0xfb);
                out.extend(float.to_bits().to_be_bytes());
            }
            Value::Bool(false) => out.push(0xf4),
            Value::Bool(true) => out.push(0xf5),
            Value::Null => out.push(0xf6),
            Value::Bytes(bytes) => {
                head(out, 2, bytes.len() as u64);
                out.extend(bytes);
            }
            Value::Text(text) => {
                head(out, 3, text.len() as u64);
                out.extend(text.as_bytes());
            }
            Value::Array(array) => {
                head(out, 4, array.len() as u64);
                for value in array {
                    value.encode_into(out);
                }
            }
            Value::Map(map) => {
                let mut entries: Vec<(Vec<u8>, &Value)> = map
                    .iter()
                    .map(|(key, value)| (key.encode(), value))
                    .collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                head(out, 5, entries.len() as u64);
                for (key, value) in entries {
                    out.extend(key);
                    value.encode_into(out);
                }
            }
        }
    }

    /// The value under the text key `key`, if this is a map that has it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(map) => map
                .iter()
                .find_map(|(k, v)| matches!(k, Value::Text(text) if text == key).then_some(v)),
            _ => None,
        }
    }

    /// A map of text keys.
    pub fn map<const N: usize>(entries: [(&str, Value); N]) -> Value {
        Value::Map(
            entries
                .into_iter()
                .map(|(key, value)| (Value::Text(key.to_string()), value))
                .collect(),
        )
    }

    /// A text.
    pub fn text(text: &str) -> Value {
        Value::Text(text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strict(bytes: &[u8]) -> Result<Value, Error> {
        decode(bytes, true).map(|(value, _)| value)
    }

    #[test]
    fn values_round_trip_through_their_shortest_encoding() {
        let value = Value::map([
            ("name", Value::text("blink")),
            ("seq", Value::Int(14)),
            ("neg", Value::Int(-500)),
            ("big", Value::Int(i64::MAX)),
            ("low", Value::Int(i64::MIN)),
            ("id", Value::Bytes(vec![7; 16])),
            ("on", Value::Bool(true)),
            ("none", Value::Null),
            ("half", Value::Float(0.5)),
            (
                "list",
                Value::Array(vec![Value::Int(23), Value::Int(24), Value::Int(65_536)]),
            ),
        ]);
        let bytes = value.encode();
        let (back, taken) = decode(&bytes, true).expect("deterministic");
        assert_eq!(taken, bytes.len());
        assert_eq!(back.encode(), bytes);
        assert_eq!(back.get("seq"), Some(&Value::Int(14)));
        assert_eq!(back.get("low"), Some(&Value::Int(i64::MIN)));
        assert_eq!(back.get("missing"), None);
    }

    #[test]
    fn the_encoding_is_the_cbor_of_rfc_8949() {
        // Appendix A of the RFC.
        assert_eq!(Value::Int(0).encode(), [0x00]);
        assert_eq!(Value::Int(23).encode(), [0x17]);
        assert_eq!(Value::Int(24).encode(), [0x18, 0x18]);
        assert_eq!(Value::Int(1000).encode(), [0x19, 0x03, 0xe8]);
        assert_eq!(
            Value::Int(1_000_000).encode(),
            [0x1a, 0x00, 0x0f, 0x42, 0x40]
        );
        assert_eq!(Value::Int(-1).encode(), [0x20]);
        assert_eq!(Value::Int(-1000).encode(), [0x39, 0x03, 0xe7]);
        assert_eq!(Value::text("IETF").encode(), b"\x64IETF");
        assert_eq!(
            Value::Float(1.1).encode(),
            [0xfb, 0x3f, 0xf1, 0x99, 0x99, 0x99, 0x99, 0x99, 0x9a]
        );
        assert_eq!(
            Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)]).encode(),
            [0x83, 1, 2, 3]
        );
    }

    #[test]
    fn a_map_is_written_with_its_keys_sorted_by_their_bytes() {
        let map = Value::map([
            ("bb", Value::Int(1)),
            ("a", Value::Int(2)),
            ("c", Value::Int(3)),
        ]);
        // The shorter key first: its head byte is the smaller.
        assert_eq!(map.encode(), b"\xa3\x61a\x02\x61c\x03\x62bb\x01");
        assert_eq!(
            strict(b"\xa2\x61c\x03\x61a\x02"),
            Err(Error::NotDeterministic)
        );
        // Where no one hashes the bytes, the order is free.
        assert!(decode(b"\xa2\x61c\x03\x61a\x02", false).is_ok());
    }

    #[test]
    fn what_a_deterministic_encoder_would_not_write_is_refused() {
        for long in [
            &[0x18, 0x17][..],
            &[0x19, 0x00, 0xff],
            &[0x1a, 0x00, 0x00, 0xff, 0xff],
            &[0x1b, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff],
            &[0x58, 0x01, 0x00],
        ] {
            assert_eq!(strict(long), Err(Error::NotDeterministic), "{long:x?}");
            assert!(decode(long, false).is_ok(), "{long:x?}");
        }
    }

    #[test]
    fn what_the_data_model_leaves_out_is_refused() {
        let cases: [(&[u8], Error); 16] = [
            (&[], Error::Truncated),
            (&[0x62, b'a'], Error::Truncated),
            (&[0x82, 0x01], Error::Truncated),
            (&[0xc0, 0x00], Error::Unsupported),
            (&[0x9f, 0xff], Error::Unsupported),
            (&[0xf7], Error::Unsupported),
            (&[0xf0], Error::Unsupported),
            (&[0xf9, 0x3c, 0x00], Error::Float),
            (&[0xfa, 0x3f, 0x80, 0, 0], Error::Float),
            (&[0xfb, 0x7f, 0xf8, 0, 0, 0, 0, 0, 0], Error::Float),
            (&[0xfb, 0x80, 0, 0, 0, 0, 0, 0, 0], Error::Float),
            (&[0x1b, 0x80, 0, 0, 0, 0, 0, 0, 0], Error::Range),
            (&[0x3b, 0x80, 0, 0, 0, 0, 0, 0, 0], Error::Range),
            (&[0x62, 0xff, 0xfe], Error::Text),
            (&[0xa1, 0xf5, 0x00], Error::Key),
            (&[0xa2, 0x41, 0x00, 0x00, 0x61, b'a', 0x00], Error::Key),
        ];
        for (bytes, error) in cases {
            assert_eq!(strict(bytes), Err(error), "{bytes:x?}");
        }
        assert_eq!(strict(b"\xa2\x61a\x01\x61a\x02"), Err(Error::DuplicateKey));
        assert_eq!(
            decode(b"\xa3\x61a\x01\x61b\x02\x61a\x03", false).map(|_| ()),
            Err(Error::DuplicateKey)
        );
        // The same key, once in its shortest form and once not.
        assert_eq!(
            decode(&[0xa2, 0x01, 0x00, 0x18, 0x01, 0x01], false).map(|_| ()),
            Err(Error::DuplicateKey)
        );
        // i64::MIN is the lowest integer there is.
        assert_eq!(
            strict(&[0x3b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]),
            Ok(Value::Int(i64::MIN))
        );
    }

    #[test]
    fn nesting_and_sizes_have_their_limits() {
        let nested = |depth: usize| {
            let mut bytes = vec![0x81; depth];
            bytes.push(0x00);
            bytes
        };
        assert!(strict(&nested(MAX_DEPTH)).is_ok());
        assert_eq!(strict(&nested(MAX_DEPTH + 1)), Err(Error::Depth));
        // An array that claims more entries than are allowed, or than there
        // are bytes, takes no memory before it is refused.
        assert_eq!(strict(&[0x99, 0x10, 0x01]), Err(Error::Entries));
        assert_eq!(strict(&[0x99, 0x10, 0x00]), Err(Error::Truncated));
        assert_eq!(
            strict(&[0x5b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]),
            Err(Error::Truncated)
        );
    }

    #[test]
    fn a_reader_reads_no_more_values_than_it_is_allowed() {
        // An array of 3,500 nulls in 3,503 bytes.
        let mut bytes = vec![0x99, 0x0d, 0xac];
        bytes.extend([0xf6; 3500]);
        assert!(decode(&bytes, true).is_ok());
        assert_eq!(decode_within(&bytes, true, 3500), Err(Error::Values));
        assert!(decode_within(&bytes, true, 3501).is_ok());
        // Nested values count as well.
        let nested = Value::map([("a", Value::Array(vec![Value::Int(1)]))]).encode();
        assert_eq!(decode_within(&nested, true, 3), Err(Error::Values));
        assert!(decode_within(&nested, true, 4).is_ok());
    }

    #[test]
    fn decoding_says_where_the_value_ends() {
        let mut bytes = Value::map([("name", Value::text("a"))]).encode();
        let len = bytes.len();
        bytes.extend(b"\0asm");
        assert_eq!(decode(&bytes, true).map(|(_, taken)| taken), Ok(len));
    }
}
