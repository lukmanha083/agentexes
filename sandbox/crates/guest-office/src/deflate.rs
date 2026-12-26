//! Compression to DEFLATE data (RFC 1951), for the members of an archive
//! that a program writes. One block with the format's fixed codes and a
//! simple search for repetitions: XML shrinks to a quarter or less, which is
//! less than a spreadsheet program achieves and enough for a sandbox.

use crate::inflate::{DISTANCE_BASE, DISTANCE_EXTRA, LENGTH_BASE, LENGTH_EXTRA};

/// The format's window: how far back a copy may reach.
const WINDOW: usize = 32 * 1024;
/// The longest copy.
const LONGEST: usize = 258;
/// Earlier places tried for one position.
const TRIES: usize = 4;
/// A copy of this length is taken without looking for a longer one.
const GOOD: usize = 32;
/// The places of a copy that are noted for later copies.
const NOTED: usize = 2;

struct Bits {
    out: Vec<u8>,
    hold: u64,
    held: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.hold |= u64::from(value) << self.held;
        self.held += count;
        if self.held >= 32 {
            self.out
                .extend_from_slice(&(self.hold as u32).to_le_bytes());
            self.hold >>= 32;
            self.held -= 32;
        }
    }

    /// Hands the whole bytes that are held to the output.
    fn settle(&mut self) {
        while self.held >= 8 {
            self.out.push(self.hold as u8);
            self.hold >>= 8;
            self.held -= 8;
        }
    }

    fn symbol(&mut self, symbol: usize) {
        let (code, count) = SYMBOLS[symbol];
        self.put(u32::from(code), u32::from(count));
    }

    fn copy(&mut self, len: usize, distance: usize) {
        // A length and a distance are each a code for a group, and bits
        // that say where in the group.
        let code = usize::from(LENGTH_CODE[len]);
        self.symbol(257 + code);
        self.put(
            (len - usize::from(LENGTH_BASE[code])) as u32,
            u32::from(LENGTH_EXTRA[code]),
        );
        let d = distance - 1;
        let code = usize::from(if d < 256 {
            DISTANCE_CODE[d]
        } else {
            DISTANCE_CODE[256 + (d >> 7)]
        });
        self.put(u32::from(DISTANCE_WRITTEN[code]), 5);
        self.put(
            (distance - usize::from(DISTANCE_BASE[code])) as u32,
            u32::from(DISTANCE_EXTRA[code]),
        );
    }
}

/// The fixed code of every symbol, as it is written (from its highest bit),
/// and its length.
const SYMBOLS: [(u16, u8); 288] = {
    let mut table = [(0u16, 0u8); 288];
    let mut symbol = 0;
    while symbol < 288 {
        let (code, count) = match symbol {
            0..=143 => (0x30 + symbol, 8),
            144..=255 => (0x190 + symbol - 144, 9),
            256..=279 => (symbol - 256, 7),
            _ => (0xc0 + symbol - 280, 8),
        };
        table[symbol] = (
            ((code as u32).reverse_bits() >> (32 - count)) as u16,
            count as u8,
        );
        symbol += 1;
    }
    table
};

/// The group of every distance less one: of the first 256 by themselves,
/// of the others by their bits above the seventh, at 256 and after.
const DISTANCE_CODE: [u8; 512] = {
    let mut table = [0u8; 512];
    let mut code = 0;
    while code < 30 {
        let mut d = DISTANCE_BASE[code] as usize - 1;
        let end = if code == 29 {
            32_768
        } else {
            DISTANCE_BASE[code + 1] as usize - 1
        };
        while d < end {
            if d < 256 {
                table[d] = code as u8;
                d += 1;
            } else {
                table[256 + (d >> 7)] = code as u8;
                d += 128;
            }
        }
        code += 1;
    }
    table
};

/// The five bits of every distance code, as they are written: from the highest.
const DISTANCE_WRITTEN: [u8; 30] = {
    let mut table = [0u8; 30];
    let mut code = 0;
    while code < 30 {
        table[code] = ((code as u32).reverse_bits() >> 27) as u8;
        code += 1;
    }
    table
};

/// The group of every length.
const LENGTH_CODE: [u8; 259] = {
    let mut table = [0u8; 259];
    let mut code = 0;
    while code < 29 {
        let mut len = LENGTH_BASE[code] as usize;
        let end = if code == 28 {
            259
        } else {
            LENGTH_BASE[code + 1] as usize
        };
        while len < end {
            table[len] = code as u8;
            len += 1;
        }
        code += 1;
    }
    // 258 has a group of its own, the last.
    table[258] = 28;
    table
};

/// How many bytes `a` and `b` begin with alike, eight at a step. The
/// sandbox's machine has no instruction that counts bits, so the place in
/// the step that differs is found byte by byte.
fn same(a: &[u8], b: &[u8]) -> usize {
    let (words_a, _) = a.as_chunks::<8>();
    let (words_b, _) = b.as_chunks::<8>();
    let mut len = 0;
    for (x, y) in words_a.iter().zip(words_b) {
        if u64::from_le_bytes(*x) != u64::from_le_bytes(*y) {
            break;
        }
        len += 8;
    }
    len + a[len..]
        .iter()
        .zip(&b[len..])
        .take_while(|(x, y)| x == y)
        .count()
}

fn hash(data: &[u8], at: usize) -> usize {
    let three = u32::from(data[at]) | u32::from(data[at + 1]) << 8 | u32::from(data[at + 2]) << 16;
    (three.wrapping_mul(0x9e37_79b1) >> 17) as usize
}

/// Compresses data that comes in pieces: each piece is a block of its
/// own, which does not copy from the pieces before it.
pub struct Deflater {
    bits: Bits,
    head: Vec<u32>,
    before: Vec<u32>,
}

impl Default for Deflater {
    fn default() -> Self {
        Deflater {
            bits: Bits {
                out: Vec::new(),
                hold: 0,
                held: 0,
            },
            head: vec![0; 1 << 15],
            before: vec![0; WINDOW],
        }
    }
}

impl Deflater {
    /// Compresses `data` as the next block; `last` says that none follows.
    pub fn block(&mut self, data: &[u8], last: bool) {
        // A block with the fixed codes.
        self.bits.put(u32::from(last), 1);
        self.bits.put(1, 2);
        // For every hash of three bytes the last place it was seen, and for
        // every place of the window the one before it with the same hash;
        // places count from 1. An entry of a place that left the window is
        // stale, and is known by not lying before the place that led to it.
        self.head.fill(0);
        let (head, before, bits) = (&mut self.head, &mut self.before, &mut self.bits);
        let mut at = 0;
        while at < data.len() {
            let mut best = (0usize, 0usize);
            if at + 3 <= data.len() {
                let limit = LONGEST.min(data.len() - at);
                let mut candidate = head[hash(data, at)] as usize;
                for _ in 0..TRIES {
                    if candidate == 0 || at - (candidate - 1) > WINDOW {
                        break;
                    }
                    let from = candidate - 1;
                    // A candidate that is no longer than the best differs
                    // from it where the best ends: most are left there.
                    if best.0 > 0 && data[from + best.0] != data[at + best.0] {
                        candidate = before[from % WINDOW] as usize;
                        if candidate > from {
                            break;
                        }
                        continue;
                    }
                    let len = same(&data[from..], &data[at..at + limit]);
                    if len > best.0 {
                        best = (len, at - from);
                        if len >= GOOD.min(limit) {
                            break;
                        }
                    }
                    candidate = before[from % WINDOW] as usize;
                    if candidate > from {
                        break;
                    }
                }
            }
            let step = if best.0 >= 3 {
                bits.copy(best.0, best.1);
                best.0
            } else {
                bits.symbol(usize::from(data[at]));
                1
            };
            // Of a long copy only the beginning is noted: its inside is
            // found again from there.
            for place in at..at + step.min(NOTED) {
                if place + 3 <= data.len() {
                    let h = hash(data, place);
                    before[place % WINDOW] = head[h];
                    head[h] = place as u32 + 1;
                }
            }
            at += step;
        }
        bits.symbol(256);
        if last {
            bits.put(0, 7);
        }
    }

    /// What is compressed so far, in whole bytes; it is not given again.
    pub fn take(&mut self) -> Vec<u8> {
        self.bits.settle();
        std::mem::take(&mut self.bits.out)
    }
}

/// `data` compressed.
pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut deflater = Deflater::default();
    deflater.block(data, true);
    deflater.take()
}

#[cfg(test)]
mod tests {
    use super::deflate;
    use crate::inflate::{Corrupt, inflate};

    fn back(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        inflate(&deflate(data), &mut |piece: &[u8]| -> Result<(), Corrupt> {
            out.extend_from_slice(piece);
            Ok(())
        })
        .expect("inflate");
        out
    }

    #[test]
    fn blocks_follow_one_another() {
        let mut deflater = super::Deflater::default();
        let mut packed = Vec::new();
        let mut whole = Vec::new();
        for i in 0..50u32 {
            let piece = format!("<row r=\"{i}\"><c r=\"A{i}\"><v>{}</v></c></row>", i * 7)
                .repeat(i as usize % 7);
            whole.extend_from_slice(piece.as_bytes());
            deflater.block(piece.as_bytes(), i == 49);
            packed.extend(deflater.take());
        }
        let mut out = Vec::new();
        inflate(&packed, &mut |piece: &[u8]| -> Result<(), Corrupt> {
            out.extend_from_slice(piece);
            Ok(())
        })
        .expect("inflate");
        assert!(out == whole);
    }

    #[test]
    fn what_is_compressed_comes_back() {
        let mut cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"a".to_vec(),
            b"ab".to_vec(),
            b"abc".to_vec(),
            vec![b'x'; 100_000],
            (0..=255u8).cycle().take(70_000).collect(),
        ];
        // Text that repeats at every distance and length, and bytes that do not.
        let mut text = Vec::new();
        let mut noise = Vec::new();
        let mut seed = 12345u32;
        for i in 0..40_000u32 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            noise.push((seed >> 16) as u8);
            text.extend_from_slice(format!("<w:r><w:t>clause {}</w:t></w:r>", i % 977).as_bytes());
        }
        cases.push(text);
        cases.push(noise);
        for case in &cases {
            assert!(back(case) == *case, "{} bytes", case.len());
        }
        let xml = &cases[6];
        assert!(deflate(xml).len() * 4 < xml.len());
    }
}
