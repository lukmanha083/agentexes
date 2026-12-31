//! The sandbox's file system: a tree of inodes held in memory.
//!
//! It records which inodes changed, and an inode can be encoded to bytes and
//! back, so a host can keep the tree in durable storage one inode per row.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;

/// A Linux error number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Errno(pub i32);

#[allow(missing_docs)]
impl Errno {
    pub const EPERM: Errno = Errno(1);
    pub const ENOENT: Errno = Errno(2);
    pub const ESRCH: Errno = Errno(3);
    pub const EINTR: Errno = Errno(4);
    pub const EIO: Errno = Errno(5);
    pub const E2BIG: Errno = Errno(7);
    pub const ENOEXEC: Errno = Errno(8);
    pub const EBADF: Errno = Errno(9);
    pub const ECHILD: Errno = Errno(10);
    pub const EAGAIN: Errno = Errno(11);
    pub const ENOMEM: Errno = Errno(12);
    pub const EACCES: Errno = Errno(13);
    pub const EFAULT: Errno = Errno(14);
    pub const EEXIST: Errno = Errno(17);
    pub const ENOTDIR: Errno = Errno(20);
    pub const EISDIR: Errno = Errno(21);
    pub const EINVAL: Errno = Errno(22);
    pub const EMFILE: Errno = Errno(24);
    pub const ENOTTY: Errno = Errno(25);
    /// File too large.
    pub const EFBIG: Errno = Errno(27);
    pub const ENOSPC: Errno = Errno(28);
    pub const ESPIPE: Errno = Errno(29);
    pub const EPIPE: Errno = Errno(32);
    pub const ERANGE: Errno = Errno(34);
    pub const ENAMETOOLONG: Errno = Errno(36);
    pub const ENOSYS: Errno = Errno(38);
    pub const ENOTEMPTY: Errno = Errno(39);
    pub const ELOOP: Errno = Errno(40);
    pub const EAFNOSUPPORT: Errno = Errno(97);
}

mod rebase;

/// An inode number.
pub type Ino = u64;

/// The root directory.
pub const ROOT: Ino = 1;

/// A character device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dev {
    /// `/dev/null`
    Null,
    /// `/dev/zero`
    Zero,
    /// `/dev/urandom` and `/dev/random`
    Random,
    /// `/dev/full`
    Full,
}

/// What an inode is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A regular file and its content.
    File(Vec<u8>),
    /// A directory: names to inodes.
    Dir(BTreeMap<Vec<u8>, Ino>),
    /// A symbolic link and its target.
    Symlink(Vec<u8>),
    /// A character device.
    Dev(Dev),
}

/// One file, directory, link or device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inode {
    /// Content.
    pub kind: Kind,
    /// Permission bits (the low 12 bits of `st_mode`).
    pub mode: u32,
    /// Owner.
    pub uid: u32,
    /// Group.
    pub gid: u32,
    /// Directory entries that name this inode.
    pub nlink: u32,
    /// Time of last change of content, in nanoseconds since the epoch.
    pub mtime: u64,
    /// Time of last change of the inode.
    pub ctime: u64,
    opens: u32,
}

impl Inode {
    /// The file type bits of `st_mode`.
    pub fn type_bits(&self) -> u32 {
        match self.kind {
            Kind::File(_) => 0o100_000,
            Kind::Dir(_) => 0o040_000,
            Kind::Symlink(_) => 0o120_000,
            Kind::Dev(_) => 0o020_000,
        }
    }

    /// Size as `stat` reports it.
    pub fn size(&self) -> u64 {
        match &self.kind {
            Kind::File(d) => d.len() as u64,
            Kind::Symlink(t) => t.len() as u64,
            Kind::Dir(_) | Kind::Dev(_) => 0,
        }
    }

    /// Whether this is a directory.
    pub fn is_dir(&self) -> bool {
        matches!(self.kind, Kind::Dir(_))
    }
}

/// The result of walking a path.
#[derive(Debug, Clone)]
pub struct Resolved {
    /// The directory that holds (or would hold) the last component.
    pub parent: Ino,
    /// The last component; empty for the root.
    pub name: Vec<u8>,
    /// The inode, if the path exists.
    pub ino: Option<Ino>,
    /// The absolute path without `.`, `..` or symbolic links.
    pub path: Vec<u8>,
    /// Whether the last component of the path that was asked for was a
    /// symbolic link that was followed: `parent` and `name` are then those
    /// of what it leads to, not of the link.
    pub link: bool,
}

/// The file system of one sandbox.
#[derive(Debug, Clone)]
pub struct Fs {
    nodes: BTreeMap<Ino, Inode>,
    next: Ino,
    bytes: u64,
    quota: u64,
    dirty: BTreeSet<Ino>,
    removed: BTreeSet<Ino>,
}

const MAGIC: &[u8; 8] = b"AXSBFS01";
const MAX_LINKS: u32 = 40;

impl Fs {
    /// A file system with only the root directory, holding at most `quota`
    /// bytes of file content.
    pub fn new(quota: u64) -> Self {
        let mut fs = Self {
            nodes: BTreeMap::new(),
            next: ROOT + 1,
            bytes: 0,
            quota,
            dirty: BTreeSet::new(),
            removed: BTreeSet::new(),
        };
        fs.nodes
            .insert(ROOT, new_inode(Kind::Dir(BTreeMap::new()), 0o755, 0));
        fs.dirty.insert(ROOT);
        fs
    }

    /// Bytes of file content held.
    pub fn used_bytes(&self) -> u64 {
        self.bytes
    }

    /// The ceiling of `used_bytes`.
    pub fn quota(&self) -> u64 {
        self.quota
    }

    /// Changes the ceiling of `used_bytes`. Content already held stays.
    pub fn set_quota(&mut self, quota: u64) {
        self.quota = quota;
    }

    /// Number of inodes.
    pub fn inode_count(&self) -> usize {
        self.nodes.len()
    }

    /// The inode `ino`.
    pub fn inode(&self, ino: Ino) -> Result<&Inode, Errno> {
        self.nodes.get(&ino).ok_or(Errno::ENOENT)
    }

    /// The inode `ino`, to change it; it is recorded as changed.
    pub fn inode_mut(&mut self, ino: Ino) -> Result<&mut Inode, Errno> {
        let node = self.nodes.get_mut(&ino).ok_or(Errno::ENOENT)?;
        self.dirty.insert(ino);
        Ok(node)
    }

    fn dir(&self, ino: Ino) -> Result<&BTreeMap<Vec<u8>, Ino>, Errno> {
        match &self.inode(ino)?.kind {
            Kind::Dir(entries) => Ok(entries),
            _ => Err(Errno::ENOTDIR),
        }
    }

    fn dir_mut(&mut self, ino: Ino) -> Result<&mut BTreeMap<Vec<u8>, Ino>, Errno> {
        match &mut self.inode_mut(ino)?.kind {
            Kind::Dir(entries) => Ok(entries),
            _ => Err(Errno::ENOTDIR),
        }
    }

    /// The entries of a directory, in name order.
    pub fn entries(&self, ino: Ino) -> Result<&BTreeMap<Vec<u8>, Ino>, Errno> {
        self.dir(ino)
    }

    /// Walks `path`, relative to the absolute path `cwd` unless it starts
    /// with `/`. A symbolic link in the last component is followed if
    /// `follow` is set or the path ends in `/`.
    pub fn resolve(&self, cwd: &[u8], path: &[u8], follow: bool) -> Result<Resolved, Errno> {
        if path.is_empty() {
            return Err(Errno::ENOENT);
        }
        let must_be_dir = path.ends_with(b"/");
        let mut todo: VecDeque<Vec<u8>> = VecDeque::new();
        let push = |todo: &mut VecDeque<Vec<u8>>, p: &[u8]| {
            for c in p.split(|&b| b == b'/').filter(|c| !c.is_empty()) {
                todo.push_back(c.to_vec());
            }
        };
        if !path.starts_with(b"/") {
            push(&mut todo, cwd);
        }
        push(&mut todo, path);

        let mut stack: Vec<(Vec<u8>, Ino)> = Vec::new();
        let mut links = 0;
        // Whether the last component of the path was a link, followed.
        let mut link = false;
        while let Some(name) = todo.pop_front() {
            let cur = stack.last().map_or(ROOT, |e| e.1);
            let entries = self.dir(cur)?;
            // `.` names the directory itself, and only a directory: `/f/.`
            // of a file is no name for the file.
            if name == b"." {
                continue;
            }
            if name == b".." {
                stack.pop();
                continue;
            }
            if name.len() > 255 {
                return Err(Errno::ENAMETOOLONG);
            }
            let Some(&child) = entries.get(&name) else {
                if todo.is_empty() {
                    let mut path = join(&stack);
                    if path.len() > 1 {
                        path.push(b'/');
                    }
                    path.extend_from_slice(&name);
                    return Ok(Resolved {
                        parent: cur,
                        name,
                        ino: None,
                        path,
                        link,
                    });
                }
                return Err(Errno::ENOENT);
            };
            if let Kind::Symlink(target) = &self.inode(child)?.kind
                && (!todo.is_empty() || follow || must_be_dir)
            {
                links += 1;
                if links > MAX_LINKS {
                    return Err(Errno::ELOOP);
                }
                // The last of the path, or of a last link's own target.
                link |= todo.is_empty();
                if target.starts_with(b"/") {
                    stack.clear();
                }
                let mut rest = VecDeque::new();
                push(&mut rest, target);
                rest.append(&mut todo);
                todo = rest;
                continue;
            }
            stack.push((name, child));
        }
        let ino = stack.last().map_or(ROOT, |e| e.1);
        if must_be_dir && !self.inode(ino)?.is_dir() {
            return Err(Errno::ENOTDIR);
        }
        let path = join(&stack);
        let (name, _) = stack.pop().unwrap_or_default();
        let parent = stack.last().map_or(ROOT, |e| e.1);
        Ok(Resolved {
            parent,
            name,
            ino: Some(ino),
            path,
            link,
        })
    }

    /// Adds a new inode named `name` to the directory `parent`.
    pub fn create(
        &mut self,
        parent: Ino,
        name: &[u8],
        kind: Kind,
        mode: u32,
        now: u64,
    ) -> Result<Ino, Errno> {
        check_name(name)?;
        if self.dir(parent)?.contains_key(name) {
            return Err(Errno::EEXIST);
        }
        let size = match &kind {
            Kind::File(d) => d.len() as u64,
            _ => 0,
        };
        if self.bytes.saturating_add(size) > self.quota {
            return Err(Errno::ENOSPC);
        }
        // A stored image may have brought the numbers to their end: no
        // number is given twice, and none of an inode that is there.
        let ino = self.next;
        let next = ino.checked_add(1).ok_or(Errno::ENOSPC)?;
        if self.nodes.contains_key(&ino) {
            return Err(Errno::ENOSPC);
        }
        self.next = next;
        let is_dir = matches!(kind, Kind::Dir(_));
        let mut node = new_inode(kind, mode & 0o7777, now);
        if is_dir {
            node.nlink = 2;
        }
        self.bytes += size;
        self.nodes.insert(ino, node);
        self.dirty.insert(ino);
        self.dir_mut(parent)?.insert(name.to_vec(), ino);
        let p = self.inode_mut(parent)?;
        p.mtime = now;
        p.ctime = now;
        if is_dir {
            p.nlink += 1;
        }
        Ok(ino)
    }

    /// Adds another name for the file `ino`.
    pub fn link(&mut self, ino: Ino, parent: Ino, name: &[u8], now: u64) -> Result<(), Errno> {
        check_name(name)?;
        if self.inode(ino)?.is_dir() {
            return Err(Errno::EPERM);
        }
        if self.dir(parent)?.contains_key(name) {
            return Err(Errno::EEXIST);
        }
        self.dir_mut(parent)?.insert(name.to_vec(), ino);
        let node = self.inode_mut(ino)?;
        node.nlink += 1;
        node.ctime = now;
        Ok(())
    }

    /// Removes the name of a file, link or device.
    pub fn unlink(&mut self, parent: Ino, name: &[u8], now: u64) -> Result<(), Errno> {
        let ino = *self.dir(parent)?.get(name).ok_or(Errno::ENOENT)?;
        if self.inode(ino)?.is_dir() {
            return Err(Errno::EISDIR);
        }
        self.dir_mut(parent)?.remove(name);
        self.inode_mut(parent)?.mtime = now;
        let node = self.inode_mut(ino)?;
        node.nlink = node.nlink.saturating_sub(1);
        node.ctime = now;
        self.maybe_free(ino);
        Ok(())
    }

    /// Removes an empty directory.
    pub fn rmdir(&mut self, parent: Ino, name: &[u8], now: u64) -> Result<(), Errno> {
        let ino = *self.dir(parent)?.get(name).ok_or(Errno::ENOENT)?;
        if !self.dir(ino)?.is_empty() {
            return Err(Errno::ENOTEMPTY);
        }
        self.dir_mut(parent)?.remove(name);
        let p = self.inode_mut(parent)?;
        p.mtime = now;
        p.nlink = p.nlink.saturating_sub(1);
        self.inode_mut(ino)?.nlink = 0;
        self.maybe_free(ino);
        Ok(())
    }

    /// Moves an entry, replacing the destination where POSIX allows it.
    /// The caller must have checked that a directory does not move into
    /// itself.
    pub fn rename(
        &mut self,
        old_parent: Ino,
        old_name: &[u8],
        new_parent: Ino,
        new_name: &[u8],
        now: u64,
    ) -> Result<(), Errno> {
        check_name(new_name)?;
        let ino = *self.dir(old_parent)?.get(old_name).ok_or(Errno::ENOENT)?;
        let moving_dir = self.inode(ino)?.is_dir();
        if let Some(&target) = self.dir(new_parent)?.get(new_name) {
            if target == ino {
                return Ok(());
            }
            let target_dir = self.inode(target)?.is_dir();
            match (moving_dir, target_dir) {
                (true, false) => return Err(Errno::ENOTDIR),
                (false, true) => return Err(Errno::EISDIR),
                (true, true) => self.rmdir(new_parent, new_name, now)?,
                (false, false) => self.unlink(new_parent, new_name, now)?,
            }
        }
        self.dir_mut(old_parent)?.remove(old_name);
        self.dir_mut(new_parent)?.insert(new_name.to_vec(), ino);
        if moving_dir && old_parent != new_parent {
            let p = self.inode_mut(old_parent)?;
            p.nlink = p.nlink.saturating_sub(1);
            self.inode_mut(new_parent)?.nlink += 1;
        }
        self.inode_mut(old_parent)?.mtime = now;
        self.inode_mut(new_parent)?.mtime = now;
        self.inode_mut(ino)?.ctime = now;
        Ok(())
    }

    /// The content of a regular file.
    pub fn file(&self, ino: Ino) -> Result<&[u8], Errno> {
        match &self.inode(ino)?.kind {
            Kind::File(d) => Ok(d),
            Kind::Dir(_) => Err(Errno::EISDIR),
            _ => Err(Errno::EINVAL),
        }
    }

    /// Up to `len` bytes of a file from `off`.
    pub fn read_at(&self, ino: Ino, off: u64, len: usize) -> Result<&[u8], Errno> {
        let data = self.file(ino)?;
        let start = usize::try_from(off).unwrap_or(usize::MAX).min(data.len());
        let end = start.saturating_add(len).min(data.len());
        Ok(&data[start..end])
    }

    /// Writes `data` at `off`, growing the file with zeros if needed.
    pub fn write_at(&mut self, ino: Ino, off: u64, data: &[u8], now: u64) -> Result<usize, Errno> {
        let cur = self.file(ino)?.len() as u64;
        let end = off.checked_add(data.len() as u64).ok_or(Errno::EINVAL)?;
        let grow = end.saturating_sub(cur);
        if self.bytes.saturating_add(grow) > self.quota {
            return Err(Errno::ENOSPC);
        }
        let (off, end) = (
            usize::try_from(off).map_err(|_| Errno::EFBIG)?,
            usize::try_from(end).map_err(|_| Errno::EFBIG)?,
        );
        let node = self.inode_mut(ino)?;
        if let Kind::File(content) = &mut node.kind {
            if end > content.len() {
                content
                    .try_reserve(end - content.len())
                    .map_err(|_| Errno::ENOSPC)?;
                content.resize(end, 0);
            }
            content[off..end].copy_from_slice(data);
        }
        node.mtime = now;
        node.ctime = now;
        self.bytes += grow;
        Ok(data.len())
    }

    /// Sets the length of a file.
    pub fn truncate(&mut self, ino: Ino, len: u64, now: u64) -> Result<(), Errno> {
        let cur = self.file(ino)?.len() as u64;
        if len > cur && self.bytes.saturating_add(len - cur) > self.quota {
            return Err(Errno::ENOSPC);
        }
        let size = usize::try_from(len).map_err(|_| Errno::EFBIG)?;
        let node = self.inode_mut(ino)?;
        if let Kind::File(content) = &mut node.kind {
            content
                .try_reserve(size.saturating_sub(content.len()))
                .map_err(|_| Errno::ENOSPC)?;
            content.resize(size, 0);
            content.shrink_to_fit();
        }
        node.mtime = now;
        node.ctime = now;
        self.bytes = self.bytes.saturating_add(len).saturating_sub(cur);
        Ok(())
    }

    /// Records that a process holds `ino` open.
    pub fn open(&mut self, ino: Ino) {
        if let Some(node) = self.nodes.get_mut(&ino) {
            node.opens += 1;
        }
    }

    /// Records that an open of `ino` ended; frees it if it has no name left.
    pub fn close(&mut self, ino: Ino) {
        if let Some(node) = self.nodes.get_mut(&ino) {
            node.opens = node.opens.saturating_sub(1);
        }
        self.maybe_free(ino);
    }

    /// Forgets every open, as when all processes are gone.
    pub fn close_all(&mut self) {
        let dead: Vec<Ino> = self
            .nodes
            .iter_mut()
            .filter_map(|(&ino, node)| {
                node.opens = 0;
                (node.nlink == 0).then_some(ino)
            })
            .collect();
        for ino in dead {
            self.maybe_free(ino);
        }
    }

    fn maybe_free(&mut self, ino: Ino) {
        let free = self
            .nodes
            .get(&ino)
            .is_some_and(|n| n.nlink == 0 && n.opens == 0);
        if free && let Some(node) = self.nodes.remove(&ino) {
            if let Kind::File(d) = &node.kind {
                self.bytes = self.bytes.saturating_sub(d.len() as u64);
            }
            self.dirty.remove(&ino);
            self.removed.insert(ino);
        }
    }

    // ---- Helpers for building an image -------------------------------

    /// Creates the directory `path` and its missing parents.
    pub fn mkdir_p(&mut self, path: &[u8], mode: u32) -> Result<Ino, Errno> {
        let mut cur = ROOT;
        for name in path.split(|&b| b == b'/').filter(|c| !c.is_empty()) {
            cur = match self.dir(cur)?.get(name) {
                Some(&ino) => ino,
                None => self.create(cur, name, Kind::Dir(BTreeMap::new()), mode, 0)?,
            };
        }
        Ok(cur)
    }

    /// Creates or replaces the file at the absolute `path`.
    pub fn write_file(&mut self, path: &[u8], data: &[u8], mode: u32) -> Result<Ino, Errno> {
        let r = self.resolve(b"/", path, true)?;
        if let Some(ino) = r.ino {
            self.truncate(ino, 0, 0)?;
            self.write_at(ino, 0, data, 0)?;
            self.inode_mut(ino)?.mode = mode & 0o7777;
            return Ok(ino);
        }
        self.create(r.parent, &r.name, Kind::File(data.to_vec()), mode, 0)
    }

    /// Creates a symbolic link at the absolute `path`.
    pub fn symlink(&mut self, path: &[u8], target: &[u8]) -> Result<Ino, Errno> {
        let r = self.resolve(b"/", path, false)?;
        if r.ino.is_some() {
            return Err(Errno::EEXIST);
        }
        self.create(r.parent, &r.name, Kind::Symlink(target.to_vec()), 0o777, 0)
    }

    /// Creates a device at the absolute `path`.
    pub fn mknod(&mut self, path: &[u8], dev: Dev) -> Result<Ino, Errno> {
        let r = self.resolve(b"/", path, false)?;
        self.create(r.parent, &r.name, Kind::Dev(dev), 0o666, 0)
    }

    /// Reads the file at the absolute `path`.
    pub fn read_file(&self, path: &[u8]) -> Result<&[u8], Errno> {
        let r = self.resolve(b"/", path, true)?;
        self.file(r.ino.ok_or(Errno::ENOENT)?)
    }

    // ---- Helpers for a host, between two commands ---------------------

    /// Creates or replaces the file at the absolute `path`, with its missing
    /// parent directories. `mode` of `None` keeps the mode of a file that is
    /// there and gives a new one `0o644`. Nothing is changed if the content
    /// does not fit.
    pub fn put_file(
        &mut self,
        path: &[u8],
        data: &[u8],
        mode: Option<u32>,
        now: u64,
    ) -> Result<Ino, Errno> {
        if !path.starts_with(b"/") || path.ends_with(b"/") {
            return Err(Errno::EINVAL);
        }
        // The room is checked first: a failure must not leave half of it.
        let there = match self.resolve(b"/", path, true) {
            Ok(Resolved { ino: Some(ino), .. }) => Some((ino, self.file(ino)?.len() as u64)),
            _ => None,
        };
        let old = there.map_or(0, |(_, len)| len);
        if self
            .bytes
            .saturating_sub(old)
            .saturating_add(data.len() as u64)
            > self.quota
        {
            return Err(Errno::ENOSPC);
        }
        // And the memory is had first, so that content there is none for
        // leaves the file that is there as it was. A file that is there
        // grows where it is: a second copy beside it, of a file as large as
        // a sandbox may hold, is memory the object may not have.
        if let Some((ino, old)) = there {
            let node = self.inode_mut(ino)?;
            if let Kind::File(content) = &mut node.kind {
                content
                    .try_reserve_exact(data.len().saturating_sub(content.len()))
                    .map_err(|_| Errno::ENOSPC)?;
                content.clear();
                content.extend_from_slice(data);
                content.shrink_to_fit();
            }
            node.mtime = now;
            node.ctime = now;
            if let Some(mode) = mode {
                node.mode = mode & 0o7777;
            }
            self.bytes = self.bytes.saturating_sub(old) + data.len() as u64;
            return Ok(ino);
        }
        let mut content = Vec::new();
        content
            .try_reserve_exact(data.len())
            .map_err(|_| Errno::ENOSPC)?;
        content.extend_from_slice(data);
        // The parents, one after another, so that links in them are followed.
        let last = path.iter().rposition(|&b| b == b'/').unwrap_or(0);
        for end in (1..=last).filter(|&i| path[i] == b'/') {
            let r = self.resolve(b"/", &path[..end], true)?;
            if r.ino.is_none() {
                self.create(r.parent, &r.name, Kind::Dir(BTreeMap::new()), 0o755, now)?;
            }
        }
        let r = self.resolve(b"/", path, true)?;
        self.create(
            r.parent,
            &r.name,
            Kind::File(content),
            mode.unwrap_or(0o644),
            now,
        )
    }

    /// Removes what the absolute `path` names: a file, a link (not what it
    /// points to), a device, or an empty directory.
    pub fn remove_path(&mut self, path: &[u8], now: u64) -> Result<(), Errno> {
        if !path.starts_with(b"/") {
            return Err(Errno::EINVAL);
        }
        let r = self.resolve(b"/", path, false)?;
        let ino = r.ino.ok_or(Errno::ENOENT)?;
        if r.link {
            return Err(Errno::ENOTDIR);
        }
        if r.name.is_empty() || ends_in_dots(path) {
            return Err(Errno::EINVAL);
        }
        if self.inode(ino)?.is_dir() {
            self.rmdir(r.parent, &r.name, now)
        } else {
            self.unlink(r.parent, &r.name, now)
        }
    }

    // ---- Durable form -------------------------------------------------

    /// The inodes changed and the inodes removed since the last call.
    pub fn take_changes(&mut self) -> (Vec<Ino>, Vec<Ino>) {
        let changed = core::mem::take(&mut self.dirty).into_iter().collect();
        let removed = core::mem::take(&mut self.removed).into_iter().collect();
        (changed, removed)
    }

    /// Encodes one inode.
    pub fn encode_inode(&self, ino: Ino) -> Result<Vec<u8>, Errno> {
        let node = self.inode(ino)?;
        let mut out = Vec::new();
        let (tag, payload): (u8, Vec<u8>) = match &node.kind {
            Kind::File(d) => (0, d.clone()),
            Kind::Dir(entries) => {
                let mut p = Vec::new();
                for (name, child) in entries {
                    p.extend_from_slice(&(name.len() as u16).to_le_bytes());
                    p.extend_from_slice(name);
                    p.extend_from_slice(&child.to_le_bytes());
                }
                (1, p)
            }
            Kind::Symlink(t) => (2, t.clone()),
            Kind::Dev(d) => (3, alloc::vec![*d as u8]),
        };
        out.push(tag);
        out.extend_from_slice(&node.mode.to_le_bytes());
        out.extend_from_slice(&node.uid.to_le_bytes());
        out.extend_from_slice(&node.gid.to_le_bytes());
        out.extend_from_slice(&node.nlink.to_le_bytes());
        out.extend_from_slice(&node.mtime.to_le_bytes());
        out.extend_from_slice(&node.ctime.to_le_bytes());
        out.extend_from_slice(&payload);
        Ok(out)
    }

    /// Puts back an inode encoded by `encode_inode`, replacing any inode of
    /// that number. `None` if the bytes are not a valid inode.
    pub fn import_inode(&mut self, ino: Ino, bytes: &[u8]) -> Option<()> {
        let mut r = Reader(bytes);
        let tag = r.u8()?;
        let mode = r.u32()?;
        let uid = r.u32()?;
        let gid = r.u32()?;
        let nlink = r.u32()?;
        let mtime = r.u64()?;
        let ctime = r.u64()?;
        let kind = match tag {
            0 => Kind::File(r.0.to_vec()),
            1 => {
                let mut entries = BTreeMap::new();
                while !r.0.is_empty() {
                    let len = usize::from(r.u16()?);
                    let name = r.take(len)?.to_vec();
                    entries.insert(name, r.u64()?);
                }
                Kind::Dir(entries)
            }
            2 => Kind::Symlink(r.0.to_vec()),
            3 => Kind::Dev(match r.u8()? {
                0 => Dev::Null,
                1 => Dev::Zero,
                2 => Dev::Random,
                3 => Dev::Full,
                _ => return None,
            }),
            _ => return None,
        };
        let node = Inode {
            kind,
            mode,
            uid,
            gid,
            nlink,
            mtime,
            ctime,
            opens: 0,
        };
        if let Some(old) = self.nodes.insert(ino, node) {
            self.bytes = self.bytes.saturating_sub(old.size_of_content());
        }
        self.bytes += self.nodes.get(&ino).map_or(0, Inode::size_of_content);
        // The greatest number has none after it: the next create is
        // refused (`create`), and no number is given twice.
        self.next = self.next.max(ino.saturating_add(1));
        Some(())
    }

    /// Drops the inode `ino` without touching the directories that name it:
    /// for putting back a stored state, where those directories are stored
    /// without the name.
    pub fn forget(&mut self, ino: Ino) {
        if ino != ROOT
            && let Some(node) = self.nodes.remove(&ino)
        {
            self.bytes = self.bytes.saturating_sub(node.size_of_content());
        }
    }

    /// Removes the entries of the directory `dir` that name no inode. A
    /// stored directory has such entries for files that were never stored.
    pub fn drop_dangling(&mut self, dir: Ino) {
        let Ok(entries) = self.dir(dir) else { return };
        let gone: Vec<Vec<u8>> = entries
            .iter()
            .filter(|(_, ino)| !self.nodes.contains_key(ino))
            .map(|(name, _)| name.clone())
            .collect();
        if gone.is_empty() {
            return;
        }
        if let Ok(entries) = self.dir_mut(dir) {
            for name in gone {
                entries.remove(&name);
            }
        }
    }

    /// Declares the current state stored: `take_changes` reports only what
    /// changes from now on.
    pub fn mark_clean(&mut self) {
        self.dirty.clear();
        self.removed.clear();
    }

    /// The whole file system as bytes.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&self.quota.to_le_bytes());
        for &ino in self.nodes.keys() {
            if let Ok(rec) = self.encode_inode(ino) {
                out.extend_from_slice(&ino.to_le_bytes());
                out.extend_from_slice(&(rec.len() as u64).to_le_bytes());
                out.extend_from_slice(&rec);
            }
        }
        out
    }

    /// Rebuilds a file system from `snapshot`'s output. `None` if the bytes
    /// are not a valid snapshot.
    pub fn restore(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader(bytes);
        if r.take(MAGIC.len())? != MAGIC {
            return None;
        }
        let mut fs = Self::new(r.u64()?);
        while !r.0.is_empty() {
            let ino = r.u64()?;
            let len = usize::try_from(r.u64()?).ok()?;
            fs.import_inode(ino, r.take(len)?)?;
        }
        // Every entry must name an inode, and the root must be a directory.
        fs.dir(ROOT).ok()?;
        for node in fs.nodes.values() {
            if let Kind::Dir(entries) = &node.kind
                && entries.values().any(|child| !fs.nodes.contains_key(child))
            {
                return None;
            }
        }
        fs.dirty.clear();
        Some(fs)
    }
}

impl Inode {
    fn size_of_content(&self) -> u64 {
        match &self.kind {
            Kind::File(d) => d.len() as u64,
            _ => 0,
        }
    }
}

fn new_inode(kind: Kind, mode: u32, now: u64) -> Inode {
    Inode {
        kind,
        mode,
        uid: 0,
        gid: 0,
        nlink: 1,
        mtime: now,
        ctime: now,
        opens: 0,
    }
}

/// Whether the last component of `path` is `.` or `..`: a path that
/// names a directory by itself or by one below it, and no entry that
/// could be removed or moved (`rmdir("d/.")` is `EINVAL` in Linux).
pub fn ends_in_dots(path: &[u8]) -> bool {
    path.split(|&b| b == b'/')
        .rfind(|c| !c.is_empty())
        .is_some_and(|last| last == b"." || last == b"..")
}

fn check_name(name: &[u8]) -> Result<(), Errno> {
    if name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') {
        return Err(Errno::EINVAL);
    }
    if name.len() > 255 {
        return Err(Errno::ENAMETOOLONG);
    }
    Ok(())
}

fn join(stack: &[(Vec<u8>, Ino)]) -> Vec<u8> {
    if stack.is_empty() {
        return b"/".to_vec();
    }
    let mut out = Vec::new();
    for (name, _) in stack {
        out.push(b'/');
        out.extend_from_slice(name);
    }
    out
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2)?.try_into().ok().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8)?.try_into().ok().map(u64::from_le_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_links_and_dots() {
        let mut fs = Fs::new(1 << 20);
        fs.mkdir_p(b"/a/b", 0o755).expect("mkdir");
        fs.write_file(b"/a/b/f", b"hi", 0o644).expect("write");
        fs.symlink(b"/l", b"a/b").expect("symlink");
        let r = fs.resolve(b"/a", b"../l/./f", true).expect("resolve");
        assert_eq!(r.path, b"/a/b/f");
        assert_eq!(fs.file(r.ino.expect("exists")).expect("file"), b"hi");
        let r = fs.resolve(b"/", b"/l", false).expect("resolve");
        assert_eq!(r.path, b"/l");
        let r = fs.resolve(b"/", b"/a/new", true).expect("resolve");
        assert!(r.ino.is_none());
        assert_eq!(r.path, b"/a/new");
        assert_eq!(fs.resolve(b"/", b"/x/y", true).err(), Some(Errno::ENOENT));
    }

    #[test]
    fn a_file_is_no_directory_to_walk_through() {
        let mut fs = Fs::new(1 << 20);
        fs.mkdir_p(b"/d/e", 0o755).expect("mkdir");
        fs.write_file(b"/f", b"hi", 0o644).expect("write");
        // `.` and `..` are entries of a directory only.
        for path in [&b"/f/."[..], b"/f/./", b"/f/..", b"/f/../d"] {
            assert_eq!(
                fs.resolve(b"/", path, true).err(),
                Some(Errno::ENOTDIR),
                "{path:?}"
            );
        }
        assert_eq!(fs.remove_path(b"/f/.", 1), Err(Errno::ENOTDIR));
        assert_eq!(fs.read_file(b"/f").expect("still there"), b"hi");
        // A directory is not removed by a name of itself, or of the one
        // above another.
        assert_eq!(fs.remove_path(b"/d/e/.", 1), Err(Errno::EINVAL));
        assert_eq!(fs.remove_path(b"/d/e/..", 1), Err(Errno::EINVAL));
        // Nor is what a link leads to removed by the link's name: `l/`
        // is the directory, and no entry of the one the link is in.
        fs.symlink(b"/l", b"d/e").expect("symlink");
        fs.symlink(b"/ll", b"l").expect("symlink");
        assert_eq!(fs.remove_path(b"/l/", 1), Err(Errno::ENOTDIR));
        assert_eq!(fs.remove_path(b"/ll/", 1), Err(Errno::ENOTDIR));
        assert!(
            fs.resolve(b"/", b"/d/e", true)
                .expect("there")
                .ino
                .is_some()
        );
        assert!(!fs.resolve(b"/", b"/l/x", false).expect("resolve").link);
        assert_eq!(fs.remove_path(b"/ll", 1), Ok(()));
        assert_eq!(fs.remove_path(b"/d/./e/", 1), Ok(()));
        let r = fs.resolve(b"/d", b"./../d/./.", true).expect("resolve");
        assert_eq!(r.path, b"/d");
    }

    #[test]
    fn the_last_inode_number_is_no_room_for_more() {
        let mut fs = Fs::new(1 << 20);
        fs.write_file(b"/f", b"hi", 0o644).expect("write");
        let f = fs.resolve(b"/", b"/f", true).expect("resolve");
        let bytes = fs.encode_inode(f.ino.expect("there")).expect("encode");
        // A stored inode may have any number.
        fs.import_inode(u64::MAX - 1, &bytes).expect("import");
        let root = fs.encode_inode(ROOT).expect("root");
        for name in [&b"a"[..], b"b", b"c"] {
            assert_eq!(
                fs.create(ROOT, name, Kind::File(Vec::new()), 0o644, 1),
                Err(Errno::ENOSPC)
            );
        }
        assert_eq!(fs.encode_inode(ROOT).expect("root"), root);
        fs.import_inode(u64::MAX, &bytes).expect("import");
        assert_eq!(
            fs.create(ROOT, b"a", Kind::File(Vec::new()), 0o644, 1),
            Err(Errno::ENOSPC)
        );
        assert_eq!(fs.encode_inode(ROOT).expect("root"), root);
    }

    #[test]
    fn a_length_beyond_every_quota_is_refused_and_changes_nothing() {
        let mut fs = Fs::new(1 << 20);
        fs.write_file(b"/a", b"a", 0o644).expect("write");
        fs.write_file(b"/b", b"b", 0o644).expect("write");
        let a = fs.resolve(b"/", b"/a", true).expect("resolve").ino;
        let a = a.expect("there");
        let used = fs.used_bytes();
        assert_eq!(fs.truncate(a, u64::MAX, 1), Err(Errno::ENOSPC));
        assert_eq!(fs.write_at(a, u64::MAX - 1, b"x", 1), Err(Errno::ENOSPC));
        assert_eq!(fs.write_at(a, u64::MAX, b"x", 1), Err(Errno::EINVAL));
        // Nor with a quota that would allow it: there is no such memory.
        fs.set_quota(u64::MAX);
        assert!(fs.truncate(a, u64::MAX, 1).is_err());
        assert!(fs.write_at(a, u64::MAX - 1, b"x", 1).is_err());
        assert_eq!(fs.file(a).expect("file"), b"a");
        assert_eq!(fs.used_bytes(), used);
    }

    #[test]
    fn a_host_puts_and_removes_files() {
        let mut fs = Fs::new(10);
        fs.mkdir_p(b"/real", 0o755).expect("mkdir");
        fs.symlink(b"/link", b"real").expect("symlink");
        // Parents are made, and a link among them is followed.
        fs.put_file(b"/link/a/b/f", b"12345", None, 7).expect("put");
        assert_eq!(fs.read_file(b"/real/a/b/f").expect("read"), b"12345");
        let ino = fs
            .resolve(b"/", b"/real/a/b/f", true)
            .expect("resolve")
            .ino
            .expect("exists");
        assert_eq!(
            (
                fs.inode(ino).expect("inode").mode,
                fs.inode(ino).expect("inode").mtime
            ),
            (0o644, 7)
        );
        // Replacing counts the room the old content gives back, keeps the
        // mode unless one is given, and changes nothing when it does not fit.
        fs.put_file(b"/real/a/b/f", b"1234567890", Some(0o755), 8)
            .expect("replace");
        assert_eq!(fs.inode(ino).expect("inode").mode, 0o755);
        assert_eq!(
            fs.put_file(b"/real/a/b/f", b"12345678901", None, 9).err(),
            Some(Errno::ENOSPC)
        );
        assert_eq!(fs.read_file(b"/real/a/b/f").expect("read"), b"1234567890");
        assert_eq!(
            (fs.inode(ino).expect("inode").mtime, fs.used_bytes()),
            (8, 10)
        );
        assert_eq!(
            fs.put_file(b"/other/g", b"1", None, 9).err(),
            Some(Errno::ENOSPC)
        );
        assert!(
            fs.resolve(b"/", b"/other", true)
                .expect("resolve")
                .ino
                .is_none()
        );
        assert_eq!(fs.read_file(b"/real/a/b/f").expect("read"), b"1234567890");
        fs.put_file(b"/real/a/b/f", b"", None, 9).expect("empty");
        assert_eq!(
            (fs.used_bytes(), fs.inode(ino).expect("inode").mode),
            (0, 0o755)
        );
        // What is not a place for a file.
        assert_eq!(
            fs.put_file(b"/real/a", b"x", None, 9).err(),
            Some(Errno::EISDIR)
        );
        assert_eq!(
            fs.put_file(b"/real/a/b/f/g", b"x", None, 9).err(),
            Some(Errno::ENOTDIR)
        );
        assert_eq!(
            fs.put_file(b"relative", b"x", None, 9).err(),
            Some(Errno::EINVAL)
        );
        assert_eq!(
            fs.put_file(b"/real/", b"x", None, 9).err(),
            Some(Errno::EINVAL)
        );
        // Removing: a directory only when empty, a link and not its target.
        assert_eq!(fs.remove_path(b"/real/a", 9).err(), Some(Errno::ENOTEMPTY));
        assert_eq!(fs.remove_path(b"/", 9).err(), Some(Errno::EINVAL));
        assert_eq!(fs.remove_path(b"/nothing", 9).err(), Some(Errno::ENOENT));
        fs.remove_path(b"/link", 9).expect("link");
        fs.remove_path(b"/real/a/b/f", 9).expect("file");
        fs.remove_path(b"/real/a/b", 9).expect("directory");
        assert!(
            fs.resolve(b"/", b"/real/a/b", true)
                .expect("resolve")
                .ino
                .is_none()
        );
        assert!(
            fs.resolve(b"/", b"/real", true)
                .expect("resolve")
                .ino
                .is_some()
        );
    }

    #[test]
    fn snapshot_round_trips() {
        let mut fs = Fs::new(1 << 20);
        fs.mkdir_p(b"/d", 0o700).expect("mkdir");
        fs.write_file(b"/d/f", b"data", 0o600).expect("write");
        fs.symlink(b"/s", b"/d/f").expect("symlink");
        fs.mknod(b"/null", Dev::Null).expect("mknod");
        let back = Fs::restore(&fs.snapshot()).expect("restore");
        assert_eq!(back.nodes, fs.nodes);
        assert_eq!(back.used_bytes(), 4);
        assert!(Fs::restore(b"garbage").is_none());
    }

    #[test]
    fn quota_is_enforced_and_space_returns() {
        let mut fs = Fs::new(8);
        let ino = fs.write_file(b"/f", b"12345678", 0o644).expect("write");
        assert_eq!(fs.write_at(ino, 8, b"9", 0).err(), Some(Errno::ENOSPC));
        fs.unlink(ROOT, b"f", 0).expect("unlink");
        assert_eq!(fs.used_bytes(), 0);
    }
}
