//! Whole numbers as bytes, and a cursor over bytes that may be wrong.

use crate::Corrupt;
use alloc::vec::Vec;

/// Seven bits a byte, the lowest first.
pub fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// Small numbers of either sign as small numbers.
pub fn zigzag(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)) as u64
}

fn unzigzag(n: u64) -> i64 {
    (n >> 1) as i64 ^ -((n & 1) as i64)
}

/// Puts a column behind its length.
pub fn put_column(out: &mut Vec<u8>, column: &[u8]) {
    put_varint(out, column.len() as u64);
    out.extend_from_slice(column);
}

/// What is left to read.
pub struct Cursor<'a>(pub &'a [u8]);

impl<'a> Cursor<'a> {
    pub fn byte(&mut self) -> Result<u8, Corrupt> {
        let (&first, rest) = self.0.split_first().ok_or(Corrupt)?;
        self.0 = rest;
        Ok(first)
    }

    pub fn take(&mut self, len: usize) -> Result<&'a [u8], Corrupt> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or(Corrupt)?;
        self.0 = rest;
        Ok(taken)
    }

    #[inline]
    pub fn varint(&mut self) -> Result<u64, Corrupt> {
        let mut n = 0;
        let mut shift = 0;
        loop {
            let byte = self.byte()?;
            // The tenth byte has one bit of the 64 left, and is the last.
            if shift == 63 && byte > 1 {
                return Err(Corrupt);
            }
            n |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(n);
            }
            shift += 7;
        }
    }

    #[inline]
    pub fn signed(&mut self) -> Result<i64, Corrupt> {
        self.varint().map(unzigzag)
    }

    pub fn column(&mut self) -> Result<Cursor<'a>, Corrupt> {
        let len = usize::try_from(self.varint()?).map_err(|_| Corrupt)?;
        self.take(len).map(Cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_varint_is_of_64_bits_at_most() {
        let read = |last: &[u8]| Cursor(&[&[0x80; 9], last].concat()).varint();
        assert_eq!(read(&[1]), Ok(1 << 63));
        assert_eq!(
            Cursor(&[&[0xff; 9][..], &[1]].concat()).varint(),
            Ok(u64::MAX)
        );
        for last in [&[2][..], &[0x7f], &[0x80, 0], &[0x81, 0]] {
            assert_eq!(read(last), Err(Corrupt), "{last:?}");
        }
    }
}
