//! Byte-level primitives shared by RTF and the module format
//! (contract 02 §2): `u8`, minimal unsigned LEB128 and zigzag integers.

use alloc::vec::Vec;

/// Why a primitive could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// The input ends before the value is complete.
    #[error("truncated")]
    Truncated,
    /// A `uleb` that is not in its minimal form.
    #[error("non_canonical")]
    NonCanonical,
    /// A `uleb` whose value or length exceeds its stated width.
    #[error("out_of_range")]
    OutOfRange,
}

/// A cursor over untrusted bytes. Every read is bounds-checked.
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// Starts reading at the first byte of `input`.
    #[must_use]
    pub fn new(input: &'a [u8]) -> Self {
        Self { input, pos: 0 }
    }

    /// Number of bytes already consumed.
    #[must_use]
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Number of bytes not yet consumed.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.input.len() - self.pos
    }

    /// Reads one byte.
    pub fn u8(&mut self) -> Result<u8, ReadError> {
        let byte = *self.input.get(self.pos).ok_or(ReadError::Truncated)?;
        self.pos += 1;
        Ok(byte)
    }

    /// Reads exactly `len` bytes.
    pub fn bytes(&mut self, len: usize) -> Result<&'a [u8], ReadError> {
        let end = self.pos.checked_add(len).ok_or(ReadError::Truncated)?;
        let slice = self.input.get(self.pos..end).ok_or(ReadError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    /// Reads a fixed-size array of bytes.
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], ReadError> {
        let slice = self.bytes(N)?;
        <[u8; N]>::try_from(slice).map_err(|_| ReadError::Truncated)
    }

    /// Reads a minimal `uleb` of at most 32 bits.
    pub fn uleb32(&mut self) -> Result<u32, ReadError> {
        let value = self.uleb(32)?;
        u32::try_from(value).map_err(|_| ReadError::OutOfRange)
    }

    /// Reads a minimal `uleb` of at most 64 bits.
    pub fn uleb64(&mut self) -> Result<u64, ReadError> {
        self.uleb(64)
    }

    fn uleb(&mut self, bits: u32) -> Result<u64, ReadError> {
        let max_len = bits.div_ceil(7);
        let mut value: u64 = 0;
        for index in 0..max_len {
            let byte = self.u8()?;
            let group = u64::from(byte & 0x7F);
            let shift = 7 * index;
            // Bits of this group that still fit the stated width.
            let room = bits - shift;
            if room < 7 && (group >> room) != 0 {
                return Err(ReadError::OutOfRange);
            }
            value |= group << shift;
            if byte & 0x80 == 0 {
                if index > 0 && byte == 0 {
                    return Err(ReadError::NonCanonical);
                }
                return Ok(value);
            }
        }
        // The last byte the width allows still had its continuation bit set.
        Err(ReadError::OutOfRange)
    }
}

/// The longest `uleb` encoding (64-bit).
pub const MAX_ULEB_LEN: usize = 10;

/// Encodes `value` as a minimal `uleb`. Returns the buffer and the number of
/// bytes used.
#[must_use]
pub fn uleb(mut value: u64) -> ([u8; MAX_ULEB_LEN], usize) {
    let mut buf = [0u8; MAX_ULEB_LEN];
    let mut len = 0;
    for slot in &mut buf {
        // Truncation is the point: take the low seven bits.
        let group = (value & 0x7F) as u8;
        value >>= 7;
        len += 1;
        if value == 0 {
            *slot = group;
            break;
        }
        *slot = group | 0x80;
    }
    (buf, len)
}

/// Appends `value` as a minimal `uleb`.
pub fn write_uleb(out: &mut Vec<u8>, value: u64) {
    let (buf, len) = uleb(value);
    out.extend(buf.iter().take(len));
}

/// Maps a signed integer to the unsigned value RTF stores:
/// `(n << 1) XOR (n >> 63)`.
#[must_use]
pub fn zigzag(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)).cast_unsigned()
}

/// Inverse of [`zigzag`].
#[must_use]
pub fn unzigzag(z: u64) -> i64 {
    (z >> 1).cast_signed() ^ -((z & 1).cast_signed())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read32(bytes: &[u8]) -> Result<u32, ReadError> {
        Reader::new(bytes).uleb32()
    }

    fn read64(bytes: &[u8]) -> Result<u64, ReadError> {
        Reader::new(bytes).uleb64()
    }

    #[test]
    fn uleb_round_trips_at_the_edges() {
        for value in [
            0,
            1,
            127,
            128,
            300,
            16_383,
            16_384,
            u64::from(u32::MAX),
            u64::MAX,
        ] {
            let mut out = Vec::new();
            write_uleb(&mut out, value);
            assert_eq!(read64(&out), Ok(value));
        }
        assert_eq!(read32(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F]), Ok(u32::MAX));
    }

    #[test]
    fn uleb_rejects_non_minimal_forms() {
        assert_eq!(read32(&[0x80, 0x00]), Err(ReadError::NonCanonical));
        assert_eq!(read64(&[0x81, 0x80, 0x00]), Err(ReadError::NonCanonical));
        assert_eq!(read32(&[0x00]), Ok(0));
    }

    #[test]
    fn uleb_rejects_values_beyond_the_width() {
        assert_eq!(
            read32(&[0xFF, 0xFF, 0xFF, 0xFF, 0x10]),
            Err(ReadError::OutOfRange)
        );
        assert_eq!(
            read32(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x00]),
            Err(ReadError::OutOfRange)
        );
        let mut too_long = [0xFF; 10];
        too_long[9] = 0x02;
        assert_eq!(read64(&too_long), Err(ReadError::OutOfRange));
    }

    #[test]
    fn uleb_reports_truncation() {
        assert_eq!(read32(&[]), Err(ReadError::Truncated));
        assert_eq!(read32(&[0x80]), Err(ReadError::Truncated));
    }

    #[test]
    fn zigzag_matches_the_contract() {
        assert_eq!(zigzag(0), 0);
        assert_eq!(zigzag(-1), 1);
        assert_eq!(zigzag(1), 2);
        assert_eq!(zigzag(i64::MIN), u64::MAX);
        for n in [0, 1, -1, 150, -150, i64::MAX, i64::MIN] {
            assert_eq!(unzigzag(zigzag(n)), n);
        }
    }
}
