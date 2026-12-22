//! The image store (contract C4 §2): where a device keeps the modules and
//! assets of its installed containers, in a flash partition of its own.
//!
//! An image is valid only once its magic is written, and the magic is
//! written last, so a power cut at any byte leaves no half-valid image.
//! [`Store::open`] puts right whatever a cut left behind.

#[cfg(test)]
mod tests;

use sha2::{Digest, Sha256};

/// Bytes of a flash erase unit. An image starts on one and takes whole ones.
pub const PAGE: u32 = 4096;
/// Bytes of the header an image starts with.
pub const HEADER: u32 = 64;
/// Most bytes of a manifest with its signature (C1 §1).
pub const MAX_MANIFEST: usize = 4096;

/// First bytes of a committed image.
const MAGIC: [u8; 4] = *b"EDG1";
/// Flag bit that is set while an image is staged; promotion clears it.
const STAGED: u8 = 0x02;
/// Offset of the flags byte in the header.
const FLAGS: usize = 9;

/// The flash did not do what it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashError;

/// The flash the store lives in, as the platform supplies it: NOR flash,
/// in which a write can only clear bits and only an erase sets them.
pub trait Flash {
    /// Erase units ([`PAGE`] bytes each) the store may use.
    fn pages(&self) -> u32;
    /// Fills `buf` with the bytes from `offset` on.
    fn read(&self, offset: u32, buf: &mut [u8]) -> Result<(), FlashError>;
    /// Writes `data` at `offset`, over bytes that are erased, or to clear
    /// more of their bits.
    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), FlashError>;
    /// Sets every bit of one erase unit.
    fn erase(&mut self, page: u32) -> Result<(), FlashError>;
}

/// What an image holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A WebAssembly module, bytecode or AOT.
    Module = 1,
    /// A container's asset.
    Asset = 2,
}

/// Identity of a container (C1 §2).
pub type Id = [u8; 16];

/// A committed image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// First page of the image.
    pub page: u32,
    /// Pages it takes, the header included.
    pub pages: u32,
    /// What it holds.
    pub kind: Kind,
    /// Whether it is a new version waiting for its swap (C4 §2.4).
    pub staged: bool,
    /// The container it belongs to.
    pub id: Id,
    /// SHA-256 of the module or asset.
    pub digest: [u8; 32],
    /// Bytes of the manifest.
    pub manifest_len: u16,
    /// Bytes of the module or asset.
    pub len: u32,
}

/// An image to install.
#[derive(Debug, Clone, Copy)]
pub struct Spec<'a> {
    /// What it holds.
    pub kind: Kind,
    /// Whether to install it beside the installed version, for a swap.
    pub staged: bool,
    /// The container it belongs to.
    pub id: Id,
    /// SHA-256 the module or asset must have.
    pub digest: [u8; 32],
    /// The manifest with its signature, at most [`MAX_MANIFEST`] bytes.
    pub manifest: &'a [u8],
    /// Bytes of the module or asset that will be written.
    pub len: u32,
}

/// Why the store did not do what it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The flash failed.
    Flash,
    /// No run of free pages is long enough.
    NoSpace {
        /// Pages the image needs.
        pages: u32,
        /// Pages of the longest free run.
        largest: u32,
    },
    /// The container already has an image of that state.
    Exists,
    /// The manifest is longer than [`MAX_MANIFEST`].
    Manifest,
    /// What was written is not what the [`Spec`] announced: another length
    /// or another digest.
    Mismatch,
    /// The container has no such image.
    NotFound,
}

impl From<FlashError> for Error {
    fn from(_: FlashError) -> Error {
        Error::Flash
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Flash => write!(f, "the flash failed"),
            Error::NoSpace { pages, largest } => write!(
                f,
                "the image needs {pages} pages in a row and the store has {largest}"
            ),
            Error::Exists => write!(f, "the container already has such an image"),
            Error::Manifest => write!(f, "the manifest is over {MAX_MANIFEST} bytes"),
            Error::Mismatch => write!(f, "the bytes written are not the ones announced"),
            Error::NotFound => write!(f, "the container has no such image"),
        }
    }
}

/// What [`Store::open`] put right.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Repairs {
    /// Pages erased: of installs and deletions that a power cut ended.
    pub erased: u32,
    /// Images dropped because their bytes no longer have their digest.
    pub corrupt: u32,
    /// Staged images made the installed one: swaps that a power cut ended
    /// after the old version was deleted.
    pub promoted: u32,
}

/// The image store over a flash.
#[derive(Debug)]
pub struct Store<F> {
    flash: F,
    /// Committed images, by page.
    images: Vec<Image>,
    /// Runs of pages (first, count) that hold what is left of an image and
    /// are neither free nor valid until they are erased.
    dead: Vec<(u32, u32)>,
}

/// SHA-256 of `bytes`: the digest an image carries of its module or asset.
pub fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// CRC-32 (IEEE 802.3) of `bytes`.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// The checksum a header carries: over its bytes 8 to 63, with the flags
/// byte taken as all ones, so that clearing a flag leaves it valid.
fn header_crc(header: &[u8; HEADER as usize]) -> u32 {
    let mut fields = [0u8; HEADER as usize - 8];
    fields.copy_from_slice(&header[8..]);
    fields[FLAGS - 8] = 0xff;
    crc32(&fields)
}

/// Bytes from the start of an image to its module or asset: the header and
/// the manifest, padded to 64 bytes.
fn body_offset(manifest_len: u16) -> u32 {
    HEADER + u32::from(manifest_len).next_multiple_of(64)
}

/// Pages an image takes, if its length can be one at all.
fn span(manifest_len: u16, len: u32) -> Option<u32> {
    Some(body_offset(manifest_len).checked_add(len)?.div_ceil(PAGE))
}

fn le16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// The header of an image that is not committed yet: its magic is still
/// erased.
fn header(spec: &Spec<'_>, manifest_len: u16) -> [u8; HEADER as usize] {
    let mut header = [0xff; HEADER as usize];
    header[8] = spec.kind as u8;
    header[FLAGS] = if spec.staged { 0xff } else { !STAGED };
    header[10..12].copy_from_slice(&manifest_len.to_le_bytes());
    header[12..16].copy_from_slice(&spec.len.to_le_bytes());
    header[16..32].copy_from_slice(&spec.id);
    header[32..64].copy_from_slice(&spec.digest);
    let crc = header_crc(&header);
    header[4..8].copy_from_slice(&crc.to_le_bytes());
    header
}

/// What the first bytes of a page say.
enum Found {
    /// A committed image.
    Image(Image),
    /// What is left of an image of so many pages: one not committed, or
    /// one deleted.
    Dead(u32),
    /// No header.
    Nothing,
}

/// Reads a header at `page`, of a store with `left` pages from there on.
fn parse(header: &[u8; HEADER as usize], page: u32, left: u32) -> Found {
    if le32(&header[4..8]) != header_crc(header) {
        return Found::Nothing;
    }
    let kind = match header[8] {
        1 => Kind::Module,
        2 => Kind::Asset,
        _ => return Found::Nothing,
    };
    let (manifest_len, len) = (le16(&header[10..12]), le32(&header[12..16]));
    let pages = match span(manifest_len, len) {
        Some(pages) if pages <= left && usize::from(manifest_len) <= MAX_MANIFEST => pages,
        _ => return Found::Nothing,
    };
    if header[..4] != MAGIC {
        return Found::Dead(pages);
    }
    let (mut id, mut digest) = ([0; 16], [0; 32]);
    id.copy_from_slice(&header[16..32]);
    digest.copy_from_slice(&header[32..64]);
    Found::Image(Image {
        page,
        pages,
        kind,
        staged: header[FLAGS] & STAGED != 0,
        id,
        digest,
        manifest_len,
        len,
    })
}

impl<F: Flash> Store<F> {
    /// Reads the store as the last boot left it and puts it right: erases
    /// what a power cut left of an install or a deletion, drops images
    /// whose bytes no longer have their digest, and finishes a swap that
    /// was cut after the old version was deleted.
    pub fn open(flash: F) -> Result<(Store<F>, Repairs), Error> {
        let mut store = Store {
            flash,
            images: Vec::new(),
            dead: Vec::new(),
        };
        let mut repairs = Repairs::default();
        let total = store.flash.pages();
        let mut page = 0;
        // On the heap: a device opens the store on a small stack.
        let mut bytes = vec![0u8; PAGE as usize];
        while page < total {
            store.flash.read(page * PAGE, &mut bytes)?;
            let mut header = [0u8; HEADER as usize];
            header.copy_from_slice(&bytes[..HEADER as usize]);
            page += match parse(&header, page, total - page) {
                Found::Image(image) => {
                    let pages = image.pages;
                    // The first of two images of one container and state
                    // stands. The store never writes a second.
                    let twice = store
                        .images
                        .iter()
                        .any(|other| other.id == image.id && other.staged == image.staged);
                    if twice || !store.verify(&image)? {
                        repairs.corrupt += 1;
                        store.kill(image.page)?;
                        store.dead.push((image.page, pages));
                    } else {
                        store.images.push(image);
                    }
                    pages
                }
                Found::Dead(pages) => {
                    store.dead.push((page, pages));
                    pages
                }
                // A page that is not blank and under no header: what a cut
                // left of a header, or of the erase of one. The pages of
                // its image after it are blank by then (see `reclaim`).
                Found::Nothing => {
                    if bytes.iter().any(|&byte| byte != 0xff) {
                        store.dead.push((page, 1));
                    }
                    1
                }
            };
        }
        repairs.erased = store.dead.iter().map(|&(_, pages)| pages).sum();
        store.reclaim()?;
        let alone: Vec<Id> = store
            .images
            .iter()
            .filter(|image| image.staged && store.find(&image.id, false).is_none())
            .map(|image| image.id)
            .collect();
        for id in alone {
            store.promote(&id)?;
            repairs.promoted += 1;
        }
        Ok((store, repairs))
    }

    /// The committed images, by page.
    pub fn images(&self) -> &[Image] {
        &self.images
    }

    /// The image of container `id` that is installed, or the staged one.
    pub fn find(&self, id: &Id, staged: bool) -> Option<&Image> {
        self.images
            .iter()
            .find(|image| image.id == *id && image.staged == staged)
    }

    /// Pages of the store.
    pub fn pages(&self) -> u32 {
        self.flash.pages()
    }

    /// Free pages, and how many of them the longest run has: an image
    /// needs its pages in a row.
    pub fn free(&self) -> (u32, u32) {
        let (mut free, mut largest) = (0, 0);
        for (_, pages) in self.gaps() {
            free += pages;
            largest = largest.max(pages);
        }
        (free, largest)
    }

    /// The runs of free pages (first, count), by page.
    fn gaps(&self) -> Vec<(u32, u32)> {
        let mut taken: Vec<(u32, u32)> = self
            .images
            .iter()
            .map(|image| (image.page, image.pages))
            .chain(self.dead.iter().copied())
            .collect();
        taken.sort_unstable();
        taken.push((self.flash.pages(), 0));
        let mut gaps = Vec::new();
        let mut at = 0;
        for (page, pages) in taken {
            if page > at {
                gaps.push((at, page - at));
            }
            at = page + pages;
        }
        gaps
    }

    /// Whether the module or asset of `image` still has its digest.
    fn verify(&self, image: &Image) -> Result<bool, Error> {
        let mut hash = Sha256::new();
        let mut chunk = [0u8; 256];
        let mut at = 0;
        while at < image.len {
            let n = (image.len - at).min(chunk.len() as u32);
            self.read(image, at, &mut chunk[..n as usize])?;
            hash.update(&chunk[..n as usize]);
            at += n;
        }
        Ok(<[u8; 32]>::from(hash.finalize()) == image.digest)
    }

    /// Fills `buf` with the bytes of the module or asset of `image` from
    /// `at` on.
    pub fn read(&self, image: &Image, at: u32, buf: &mut [u8]) -> Result<(), Error> {
        let end = u32::try_from(buf.len())
            .ok()
            .and_then(|len| at.checked_add(len));
        if end.is_none_or(|end| end > image.len) {
            return Err(Error::Mismatch);
        }
        let offset = image.page * PAGE + body_offset(image.manifest_len) + at;
        Ok(self.flash.read(offset, buf)?)
    }

    /// The manifest of `image`, with its signature.
    pub fn manifest(&self, image: &Image) -> Result<Vec<u8>, Error> {
        let mut manifest = vec![0; usize::from(image.manifest_len)];
        self.flash.read(image.page * PAGE + HEADER, &mut manifest)?;
        Ok(manifest)
    }

    /// Begins an install: takes the pages and writes the header, but for
    /// its magic, and the manifest. The image is there once the module or
    /// asset is written and [`Writer::commit`] returned; a writer that is
    /// dropped before leaves nothing.
    pub fn install(&mut self, spec: &Spec<'_>) -> Result<Writer<'_, F>, Error> {
        let manifest_len = u16::try_from(spec.manifest.len())
            .ok()
            .filter(|&len| usize::from(len) <= MAX_MANIFEST)
            .ok_or(Error::Manifest)?;
        if self.find(&spec.id, spec.staged).is_some() {
            return Err(Error::Exists);
        }
        let gaps = self.gaps();
        let largest = gaps.iter().map(|&(_, pages)| pages).max().unwrap_or(0);
        let pages = span(manifest_len, spec.len).unwrap_or(u32::MAX);
        let Some(&(page, _)) = gaps.iter().find(|&&(_, free)| free >= pages) else {
            return Err(Error::NoSpace { pages, largest });
        };
        // From here the pages are no longer blank. They count as dead until
        // the commit, also when a write fails here.
        self.dead.push((page, pages));
        let writer = Writer {
            store: self,
            image: Some(Image {
                page,
                pages,
                kind: spec.kind,
                staged: spec.staged,
                id: spec.id,
                digest: spec.digest,
                manifest_len,
                len: spec.len,
            }),
            written: 0,
            hash: Sha256::new(),
            failed: false,
        };
        // The header before anything the sender chose: until the pages are
        // erased again, the scan steps over them by the length it gives,
        // and never takes bytes of a module for a header.
        let header = header(spec, manifest_len);
        let flash = &mut writer.store.flash;
        flash.write(page * PAGE + 4, &header[4..])?;
        flash.write(page * PAGE + HEADER, spec.manifest)?;
        Ok(writer)
    }

    /// Deletes the installed image of container `id`, or the staged one.
    pub fn delete(&mut self, id: &Id, staged: bool) -> Result<(), Error> {
        let at = self
            .images
            .iter()
            .position(|image| image.id == *id && image.staged == staged)
            .ok_or(Error::NotFound)?;
        // Dead on flash before it is forgotten here: if the flash refuses,
        // the image is still listed, and no other takes its place.
        self.kill(self.images[at].page)?;
        let image = self.images.remove(at);
        self.dead.push((image.page, image.pages));
        self.reclaim()
    }

    /// Makes the staged image of container `id` the installed one, and
    /// deletes the one that was. A power cut in between leaves the old
    /// version, or the new one staged and alone, which [`Store::open`]
    /// promotes.
    pub fn promote(&mut self, id: &Id) -> Result<(), Error> {
        let page = self.find(id, true).ok_or(Error::NotFound)?.page;
        match self.delete(id, false) {
            Ok(()) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        self.flash.write(page * PAGE + FLAGS as u32, &[!STAGED])?;
        if let Some(image) = self.images.iter_mut().find(|image| image.page == page) {
            image.staged = false;
        }
        Ok(())
    }

    /// Overwrites the magic of the image at `page`: it is deleted.
    fn kill(&mut self, page: u32) -> Result<(), Error> {
        Ok(self.flash.write(page * PAGE, &[0; 4])?)
    }

    /// Erases the dead runs. Each from its last page to its first: the
    /// header that gives a run its length goes last, so a cut leaves a run
    /// the scan still steps over whole, or nothing.
    fn reclaim(&mut self) -> Result<(), Error> {
        while let Some(&(first, pages)) = self.dead.last() {
            for page in (first..first + pages).rev() {
                self.flash.erase(page)?;
            }
            self.dead.pop();
        }
        Ok(())
    }
}

/// An install in progress.
#[derive(Debug)]
pub struct Writer<'a, F: Flash> {
    store: &'a mut Store<F>,
    /// The image being written, until it is committed.
    image: Option<Image>,
    written: u32,
    hash: Sha256,
    /// Set when the flash refused a write: what is on flash is then not
    /// known, and nothing more is written or committed.
    failed: bool,
}

impl<F: Flash> Writer<'_, F> {
    /// Writes the next bytes of the module or asset.
    pub fn write(&mut self, chunk: &[u8]) -> Result<(), Error> {
        let Some(image) = &self.image else {
            return Err(Error::Mismatch);
        };
        if self.failed {
            return Err(Error::Flash);
        }
        let len = u32::try_from(chunk.len()).map_err(|_| Error::Mismatch)?;
        if len > image.len - self.written {
            return Err(Error::Mismatch);
        }
        let offset = image.page * PAGE + body_offset(image.manifest_len) + self.written;
        if self.store.flash.write(offset, chunk).is_err() {
            self.failed = true;
            return Err(Error::Flash);
        }
        self.hash.update(chunk);
        self.written += len;
        Ok(())
    }

    /// Makes the image valid, if what was written has the length and the
    /// digest that were announced.
    pub fn commit(mut self) -> Result<Image, Error> {
        let Some(image) = self.image.clone() else {
            return Err(Error::Mismatch);
        };
        if self.failed {
            return Err(Error::Flash);
        }
        let digest = <[u8; 32]>::from(core::mem::take(&mut self.hash).finalize());
        if self.written != image.len || digest != image.digest {
            return Err(Error::Mismatch);
        }
        self.store.flash.write(image.page * PAGE, &MAGIC)?;
        self.image = None;
        let store = &mut *self.store;
        store.dead.retain(|&(page, _)| page != image.page);
        let at = store
            .images
            .partition_point(|other| other.page < image.page);
        store.images.insert(at, image.clone());
        Ok(image)
    }
}

impl<F: Flash> Drop for Writer<'_, F> {
    fn drop(&mut self) {
        if self.image.is_some() {
            // Not committed. If the flash fails here too, the pages stay
            // dead, and the next `open` erases them.
            let _ = self.store.reclaim();
        }
    }
}
