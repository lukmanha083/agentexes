//! Reading the members of a `.zip` archive that is in memory, and writing
//! an archive.

use crate::Error;
use crate::deflate::{Deflater, deflate};
use crate::inflate::inflate;

/// A member of an archive.
pub struct Member<'a> {
    /// Its path in the archive.
    pub name: &'a [u8],
    method: u16,
    packed: &'a [u8],
    flags: u16,
    stamp: u32,
    crc: u32,
    size: u32,
}

fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(
        data.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The members of the archive `data`, from its central directory.
pub fn members(data: &[u8]) -> Result<Vec<Member<'_>>, Error> {
    let not = || Error::new("not a .zip archive, which an .xlsx or .docx file is");
    // The end record is the last thing in the file, before at most 64 KiB of comment.
    let floor = data.len().saturating_sub(22 + 65_535);
    let end = (floor..=data.len().saturating_sub(22))
        .rev()
        .find(|&at| data.get(at..at + 4) == Some(b"PK\x05\x06"))
        .ok_or_else(not)?;
    let count = u16_at(data, end + 10).ok_or_else(not)?;
    let mut at = u32_at(data, end + 16).ok_or_else(not)?;
    if count == 0xffff || at == 0xffff_ffff {
        return Err(Error::new(
            "archives of more than 4 GiB (zip64) are not read",
        ));
    }
    let mut found = Vec::with_capacity(count);
    for _ in 0..count {
        if data.get(at..at + 4) != Some(b"PK\x01\x02") {
            return Err(not());
        }
        let flags = u16_at(data, at + 8).ok_or_else(not)? as u16;
        let method = u16_at(data, at + 10).ok_or_else(not)? as u16;
        let stamp = u32_at(data, at + 12).ok_or_else(not)? as u32;
        let crc = u32_at(data, at + 16).ok_or_else(not)? as u32;
        let size = u32_at(data, at + 24).ok_or_else(not)? as u32;
        let packed = u32_at(data, at + 20).ok_or_else(not)?;
        let name_len = u16_at(data, at + 28).ok_or_else(not)?;
        let extra = u16_at(data, at + 30).ok_or_else(not)?;
        let comment = u16_at(data, at + 32).ok_or_else(not)?;
        let local = u32_at(data, at + 42).ok_or_else(not)?;
        let name = data.get(at + 46..at + 46 + name_len).ok_or_else(not)?;
        at += 46 + name_len + extra + comment;
        // The local header has lengths of its own for the name and the extra field.
        if data.get(local..local + 4) != Some(b"PK\x03\x04") {
            return Err(not());
        }
        let start = local
            + 30
            + u16_at(data, local + 26).ok_or_else(not)?
            + u16_at(data, local + 28).ok_or_else(not)?;
        let packed = data.get(start..start + packed).ok_or_else(not)?;
        found.push(Member {
            name,
            method,
            packed,
            flags,
            stamp,
            crc,
            size,
        });
    }
    Ok(found)
}

impl Member<'_> {
    /// Hands the member's content to `sink`, in order, in pieces.
    pub fn read(&self, sink: &mut dyn FnMut(&[u8]) -> Result<(), Error>) -> Result<(), Error> {
        match self.method {
            0 => sink(self.packed),
            8 => inflate(self.packed, sink),
            other => Err(Error::new(format!(
                "{}: compression method {other} is not read",
                String::from_utf8_lossy(self.name)
            ))),
        }
    }
}

impl Member<'_> {
    /// The checksum of the content, by the archive's directory.
    pub fn checksum(&self) -> u32 {
        self.crc
    }

    /// How long the content is, by the archive's directory.
    pub fn size(&self) -> usize {
        self.size as usize
    }

    /// The member's content, whole. `limit` bounds it: an archive can hold
    /// gigabytes in kilobytes.
    pub fn bytes(&self, limit: usize) -> Result<Vec<u8>, Error> {
        let mut all = Vec::new();
        self.read(&mut |piece| {
            if all.len() + piece.len() > limit {
                return Err(Error::new(format!(
                    "{}: more than {} MiB",
                    String::from_utf8_lossy(self.name),
                    limit >> 20
                )));
            }
            all.extend_from_slice(piece);
            Ok(())
        })?;
        Ok(all)
    }
}

/// Tables for the checksum: the first for a byte at a time, the others for
/// eight bytes in one step.
const CRC: [[u32; 256]; 8] = {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        tables[0][i] = c;
        i += 1;
    }
    let mut t = 1;
    while t < 8 {
        let mut i = 0;
        while i < 256 {
            let before = tables[t - 1][i];
            tables[t][i] = (before >> 8) ^ tables[0][(before & 0xff) as usize];
            i += 1;
        }
        t += 1;
    }
    tables
};

fn crc_more(mut crc: u32, data: &[u8]) -> u32 {
    let (words, rest) = data.as_chunks::<8>();
    for word in words {
        let low = u32::from_le_bytes([word[0], word[1], word[2], word[3]]) ^ crc;
        crc = CRC[7][(low & 0xff) as usize]
            ^ CRC[6][((low >> 8) & 0xff) as usize]
            ^ CRC[5][((low >> 16) & 0xff) as usize]
            ^ CRC[4][(low >> 24) as usize]
            ^ CRC[3][usize::from(word[4])]
            ^ CRC[2][usize::from(word[5])]
            ^ CRC[1][usize::from(word[6])]
            ^ CRC[0][usize::from(word[7])];
    }
    rest.iter().fold(crc, |crc, &b| {
        CRC[0][usize::from((crc as u8) ^ b)] ^ (crc >> 8)
    })
}

/// The checksum a `.zip` archive keeps of every member (CRC-32).
pub fn crc32(data: &[u8]) -> u32 {
    !crc_more(!0, data)
}

/// The time of a member that has none: the first day the format knows.
const NO_TIME: u32 = 0x0021_0000;
/// A member that is written in pieces is compressed in blocks of this size.
const BLOCK: usize = 1 << 20;

/// A member that is being written in pieces.
struct Open {
    name: Vec<u8>,
    header: usize,
    crc: u32,
    size: u64,
    deflater: Deflater,
    pending: Vec<u8>,
}

/// Builds an archive in memory.
#[derive(Default)]
pub struct Writer {
    out: Vec<u8>,
    directory: Vec<u8>,
    count: u16,
    open: Option<Open>,
}

fn too_large() -> Error {
    Error::new("the archive would be larger than 4 GiB or hold 65,535 members")
}

impl Writer {
    /// Writes the header before a member's content, and returns where.
    fn local(&mut self, name: &[u8], shared: &[u8; 22]) -> Result<usize, Error> {
        let at = self.out.len();
        let name_len = u16::try_from(name.len()).map_err(|_| too_large())?;
        self.out.extend_from_slice(b"PK\x03\x04");
        self.out.extend_from_slice(shared);
        self.out.extend_from_slice(&name_len.to_le_bytes());
        self.out.extend_from_slice(&0u16.to_le_bytes());
        self.out.extend_from_slice(name);
        Ok(at)
    }

    /// Notes a member in the directory.
    fn central(&mut self, name: &[u8], shared: &[u8; 22], at: usize) -> Result<(), Error> {
        let offset = u32::try_from(at).map_err(|_| too_large())?;
        let name_len = u16::try_from(name.len()).map_err(|_| too_large())?;
        self.count = self
            .count
            .checked_add(1)
            .filter(|&c| c < 0xffff)
            .ok_or_else(too_large)?;
        self.directory.extend_from_slice(b"PK\x01\x02");
        self.directory.extend_from_slice(&20u16.to_le_bytes());
        self.directory.extend_from_slice(shared);
        self.directory.extend_from_slice(&name_len.to_le_bytes());
        // No extra field, no comment, disk 0, no attributes.
        self.directory.extend_from_slice(&[0; 12]);
        self.directory.extend_from_slice(&offset.to_le_bytes());
        self.directory.extend_from_slice(name);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn member(
        &mut self,
        name: &[u8],
        flags: u16,
        method: u16,
        stamp: u32,
        crc: u32,
        packed: &[u8],
        size: u32,
    ) -> Result<(), Error> {
        let packed_len = u32::try_from(packed.len()).map_err(|_| too_large())?;
        let shared = shared(flags, method, stamp, crc, packed_len, size);
        let at = self.local(name, &shared)?;
        self.out.extend_from_slice(packed);
        self.central(name, &shared, at)
    }

    /// Adds a member of another archive as it is there, without unpacking it.
    pub fn copy(&mut self, member: &Member) -> Result<(), Error> {
        // Bit 3 says that the sizes follow the content; here they precede it.
        self.member(
            member.name,
            member.flags & !8,
            member.method,
            member.stamp,
            member.crc,
            member.packed,
            member.size,
        )
    }

    /// Adds a member with the content `data`, compressed; `like` gives its
    /// name and its time.
    pub fn put(&mut self, like: &Member, data: &[u8]) -> Result<(), Error> {
        let size =
            u32::try_from(data.len()).map_err(|_| Error::new("a member of more than 4 GiB"))?;
        // The flags keep only the bit that says the name is UTF-8.
        self.member(
            like.name,
            like.flags & 0x800,
            8,
            like.stamp,
            crc32(data),
            &deflate(data),
            size,
        )
    }

    /// Adds a member named `name` with the content `data` as it is, not
    /// compressed: for what is compressed already, as a picture is.
    pub fn store(&mut self, name: &str, data: &[u8]) -> Result<(), Error> {
        self.end()?;
        let size =
            u32::try_from(data.len()).map_err(|_| Error::new("a member of more than 4 GiB"))?;
        self.member(name.as_bytes(), 0x800, 0, NO_TIME, crc32(data), data, size)
    }

    /// Begins a member named `name` whose content comes in pieces, by
    /// [`Writer::write`], until [`Writer::end`].
    pub fn begin(&mut self, name: &str) -> Result<(), Error> {
        self.end()?;
        let header = self.local(name.as_bytes(), &shared(0x800, 8, NO_TIME, 0, 0, 0))?;
        self.open = Some(Open {
            name: name.as_bytes().to_vec(),
            header,
            crc: !0,
            size: 0,
            deflater: Deflater::default(),
            pending: Vec::with_capacity(BLOCK + (64 << 10)),
        });
        Ok(())
    }

    /// The buffer of the member that was begun: what is put there is its
    /// content. Call [`Writer::flush`] now and then.
    pub fn buffer(&mut self) -> Option<&mut Vec<u8>> {
        self.open.as_mut().map(|open| &mut open.pending)
    }

    /// Compresses what the buffer holds, once it is a block's worth.
    pub fn flush(&mut self) {
        if let Some(open) = self.open.as_mut().filter(|o| o.pending.len() >= BLOCK) {
            open.crc = crc_more(open.crc, &open.pending);
            open.size += open.pending.len() as u64;
            open.deflater.block(&open.pending, false);
            open.pending.clear();
            self.out.append(&mut open.deflater.take());
        }
    }

    /// Ends the member that was begun, if one was.
    pub fn end(&mut self) -> Result<(), Error> {
        let Some(mut open) = self.open.take() else {
            return Ok(());
        };
        open.crc = crc_more(open.crc, &open.pending);
        open.size += open.pending.len() as u64;
        open.deflater.block(&open.pending, true);
        self.out.append(&mut open.deflater.take());
        let start = open.header + 30 + open.name.len();
        let packed = u32::try_from(self.out.len() - start).map_err(|_| too_large())?;
        let size = u32::try_from(open.size).map_err(|_| too_large())?;
        let shared = shared(0x800, 8, NO_TIME, !open.crc, packed, size);
        // The header was written before these were known.
        self.out[open.header + 4..open.header + 26].copy_from_slice(&shared);
        self.central(&open.name, &shared, open.header)
    }

    /// Adds a member named `name` with the content `data`.
    pub fn add(&mut self, name: &str, data: &[u8]) -> Result<(), Error> {
        self.begin(name)?;
        if let Some(buffer) = self.buffer() {
            buffer.extend_from_slice(data);
        }
        self.end()
    }

    /// The archive.
    pub fn finish(mut self) -> Result<Vec<u8>, Error> {
        self.end()?;
        let offset = u32::try_from(self.out.len()).map_err(|_| too_large())?;
        let length = u32::try_from(self.directory.len()).map_err(|_| too_large())?;
        self.out.append(&mut self.directory);
        self.out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        self.out.extend_from_slice(&self.count.to_le_bytes());
        self.out.extend_from_slice(&self.count.to_le_bytes());
        self.out.extend_from_slice(&length.to_le_bytes());
        self.out.extend_from_slice(&offset.to_le_bytes());
        self.out.extend_from_slice(&0u16.to_le_bytes());
        Ok(self.out)
    }
}

/// What the two headers of a member share, from the version needed to the
/// length of the content.
fn shared(flags: u16, method: u16, stamp: u32, crc: u32, packed: u32, size: u32) -> [u8; 22] {
    let mut all = [0u8; 22];
    all[0..2].copy_from_slice(&20u16.to_le_bytes());
    all[2..4].copy_from_slice(&flags.to_le_bytes());
    all[4..6].copy_from_slice(&method.to_le_bytes());
    all[6..10].copy_from_slice(&stamp.to_le_bytes());
    all[10..14].copy_from_slice(&crc.to_le_bytes());
    all[14..18].copy_from_slice(&packed.to_le_bytes());
    all[18..22].copy_from_slice(&size.to_le_bytes());
    all
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn the_checksum_is_the_one_of_the_format() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(
            crc32(b"The quick brown fox jumps over the lazy dog"),
            0x414f_a339
        );
    }
}
