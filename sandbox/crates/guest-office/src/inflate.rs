//! Decompression of DEFLATE data (RFC 1951), as a `.zip` archive holds it.
//!
//! The output is handed on in pieces, so that a sheet of hundreds of
//! megabytes of XML is never in memory whole.

/// Why data could not be decompressed.
#[derive(Debug, PartialEq, Eq)]
pub struct Corrupt;

/// Bits of a code looked up in one step; longer codes are found bit by bit.
const FAST: u32 = 10;
/// Output kept back for copies: the format's window.
const WINDOW: usize = 32 * 1024;

pub(crate) const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
pub(crate) const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
pub(crate) const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
pub(crate) const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    hold: u64,
    held: u32,
}

impl Bits<'_> {
    /// Makes at least `n` bits (at most 32) available; past the end they are zeros.
    fn need(&mut self, n: u32) -> Result<(), Corrupt> {
        while self.held < n {
            let byte = self.data.get(self.at).copied().unwrap_or(0);
            // A few bytes past the end are looked at, never used; more is an error.
            if self.at > self.data.len() + 8 {
                return Err(Corrupt);
            }
            self.at += 1;
            self.hold |= u64::from(byte) << self.held;
            self.held += 8;
        }
        Ok(())
    }

    fn drop(&mut self, n: u32) {
        self.hold >>= n;
        self.held -= n;
    }

    /// Whether bits past the end were used, not only looked at: the zeros
    /// are the last that were taken in.
    fn past(&self) -> bool {
        self.at > self.data.len() && (self.at - self.data.len()) as u64 * 8 > u64::from(self.held)
    }

    fn take(&mut self, n: u32) -> Result<u32, Corrupt> {
        if n == 0 {
            return Ok(0);
        }
        self.need(n)?;
        let v = (self.hold & ((1u64 << n) - 1)) as u32;
        self.drop(n);
        Ok(v)
    }
}

/// A Huffman code: a table for short codes, and the canonical form for the rest.
struct Code {
    fast: Vec<u16>,
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Self, Corrupt> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[usize::from(l & 15)] += 1;
        }
        counts[0] = 0;
        // More codes of a length than the length has: not a code.
        let mut left = 1i32;
        for &count in &counts[1..] {
            left = (left << 1) - i32::from(count);
            if left < 0 {
                return Err(Corrupt);
            }
        }
        let mut offsets = [0u16; 16];
        for l in 1..15 {
            offsets[l + 1] = offsets[l] + counts[l];
        }
        let mut symbols = vec![0u16; lengths.len()];
        let mut next = [0u16; 16];
        let mut code = 0u16;
        for l in 1..16 {
            code = (code + counts[l - 1]) << 1;
            next[l] = code;
        }
        let mut fast = vec![0u16; 1 << FAST];
        let mut place = offsets;
        for (symbol, &l) in lengths.iter().enumerate() {
            let l = usize::from(l & 15);
            if l == 0 {
                continue;
            }
            if let Some(slot) = symbols.get_mut(usize::from(place[l])) {
                *slot = symbol as u16;
            }
            place[l] += 1;
            let code = next[l];
            next[l] += 1;
            if l as u32 <= FAST {
                // The stream has a code's first bit lowest: the table is
                // indexed by the code reversed.
                let reversed = usize::from(code.reverse_bits() >> (16 - l));
                let entry = ((l as u16) << 12) | symbol as u16;
                let mut at = reversed;
                while at < fast.len() {
                    fast[at] = entry;
                    at += 1 << l;
                }
            }
        }
        Ok(Code {
            fast,
            counts,
            symbols,
        })
    }

    fn decode(&self, bits: &mut Bits) -> Result<u16, Corrupt> {
        bits.need(15)?;
        let entry = self.fast[(bits.hold & ((1 << FAST) - 1)) as usize];
        if entry != 0 {
            bits.drop(u32::from(entry >> 12));
            return Ok(entry & 0x0fff);
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for l in 1..16u32 {
            code |= ((bits.hold >> (l - 1)) & 1) as i32;
            let count = i32::from(self.counts[l as usize]);
            if code - count < first {
                bits.drop(l);
                return self
                    .symbols
                    .get((index + (code - first)) as usize)
                    .copied()
                    .ok_or(Corrupt);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Corrupt)
    }
}

fn fixed() -> Result<(Code, Code), Corrupt> {
    let mut lengths = [8u8; 288];
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    Ok((Code::new(&lengths)?, Code::new(&[5u8; 30])?))
}

fn dynamic(bits: &mut Bits) -> Result<(Code, Code), Corrupt> {
    let literals = bits.take(5)? as usize + 257;
    let distances = bits.take(5)? as usize + 1;
    let count = bits.take(4)? as usize + 4;
    if literals > 286 || distances > 30 {
        return Err(Corrupt);
    }
    let mut lengths = [0u8; 19];
    for &at in ORDER.iter().take(count) {
        lengths[at] = bits.take(3)? as u8;
    }
    let code = Code::new(&lengths)?;
    let mut all = vec![0u8; literals + distances];
    let mut at = 0;
    while at < all.len() {
        let symbol = code.decode(bits)?;
        let (value, repeat) = match symbol {
            0..=15 => (symbol as u8, 1),
            16 => {
                let last = at.checked_sub(1).and_then(|i| all.get(i)).copied();
                (last.ok_or(Corrupt)?, 3 + bits.take(2)? as usize)
            }
            17 => (0, 3 + bits.take(3)? as usize),
            _ => (0, 11 + bits.take(7)? as usize),
        };
        let end = at + repeat;
        all.get_mut(at..end).ok_or(Corrupt)?.fill(value);
        at = end;
    }
    let (l, d) = all.split_at(literals);
    Ok((Code::new(l)?, Code::new(d)?))
}

/// Decompresses `data` and hands the output to `sink`, in order, in pieces
/// of some tens of kilobytes. `E` is the sink's own error.
pub fn inflate<E: From<Corrupt>>(
    data: &[u8],
    sink: &mut dyn FnMut(&[u8]) -> Result<(), E>,
) -> Result<(), E> {
    let mut bits = Bits {
        data,
        at: 0,
        hold: 0,
        held: 0,
    };
    let mut out: Vec<u8> = Vec::with_capacity(4 * WINDOW);
    let mut sent = 0;
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                bits.drop(bits.held % 8);
                let len = bits.take(16)?;
                if bits.take(16)? != len ^ 0xffff {
                    return Err(Corrupt.into());
                }
                for _ in 0..len {
                    out.push(bits.take(8)? as u8);
                    if bits.past() {
                        return Err(Corrupt.into());
                    }
                }
            }
            kind @ (1 | 2) => {
                let (lengths, distances) = if kind == 1 {
                    fixed()?
                } else {
                    dynamic(&mut bits)?
                };
                loop {
                    let symbol = usize::from(lengths.decode(&mut bits)?);
                    if symbol < 256 {
                        out.push(symbol as u8);
                    } else if symbol == 256 {
                        break;
                    } else {
                        let i = symbol - 257;
                        let base = LENGTH_BASE.get(i).ok_or(Corrupt)?;
                        let len =
                            usize::from(*base) + bits.take(u32::from(LENGTH_EXTRA[i]))? as usize;
                        let i = usize::from(distances.decode(&mut bits)?);
                        let base = DISTANCE_BASE.get(i).ok_or(Corrupt)?;
                        let distance =
                            usize::from(*base) + bits.take(u32::from(DISTANCE_EXTRA[i]))? as usize;
                        let from = out.len().checked_sub(distance).ok_or(Corrupt)?;
                        if distance >= len {
                            // The common case, copied in one piece.
                            out.extend_from_within(from..from + len);
                        } else {
                            // The copy overlaps what it writes: a pattern repeated.
                            for k in 0..len {
                                out.push(out[from + k]);
                            }
                        }
                    }
                    if out.len() >= 3 * WINDOW {
                        sink(&out[sent..])?;
                        out.drain(..out.len() - WINDOW);
                        sent = WINDOW;
                    }
                    // Compressed data that never ends: the input is used up.
                    if bits.past() {
                        return Err(Corrupt.into());
                    }
                }
            }
            _ => return Err(Corrupt.into()),
        }
        // A block that was cut short ended in the zeros.
        if bits.past() {
            return Err(Corrupt.into());
        }
        if out.len() >= 3 * WINDOW {
            sink(&out[sent..])?;
            out.drain(..out.len() - WINDOW);
            sent = WINDOW;
        }
        if last {
            break;
        }
    }
    sink(&out[sent..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deflate::deflate;

    fn inflated(data: &[u8]) -> Result<Vec<u8>, Corrupt> {
        let mut out = Vec::new();
        inflate(data, &mut |piece: &[u8]| -> Result<(), Corrupt> {
            out.extend_from_slice(piece);
            Ok(())
        })?;
        Ok(out)
    }

    #[test]
    fn a_stored_block_has_the_bytes_it_says() {
        assert_eq!(inflated(&[1, 1, 0, 0xfe, 0xff, 7]), Ok(vec![7]));
        assert_eq!(inflated(&[1, 1, 0, 0xfe, 0xff]), Err(Corrupt));
        assert_eq!(inflated(&[1, 0, 0, 0xff, 0xff]), Ok(vec![]));
        assert_eq!(inflated(&[1, 0, 0, 0xff]), Err(Corrupt));
    }

    #[test]
    fn data_cut_short_is_damaged_wherever_it_is_cut() {
        let text: Vec<u8> = (0..4000u32)
            .flat_map(|n| (n * n % 251).to_le_bytes())
            .collect();
        // A block with its own codes, and one with the fixed codes.
        for text in [&text[..], b"aaaaaaaaaa"] {
            let packed = deflate(text);
            assert_eq!(inflated(&packed).as_deref(), Ok(text));
            for cut in 0..packed.len() {
                assert_eq!(inflated(&packed[..cut]), Err(Corrupt), "cut at {cut}");
            }
        }
    }
}
