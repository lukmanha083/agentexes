//! Moving what a sandbox changed from one image to another.
//!
//! A sandbox stores the inodes that differ from its image, by number, and
//! numbers belong to one image. To go on with a new image, the sandbox's
//! changes are found by path, as the difference between the old image and
//! the sandbox's file system, and made again in the new image.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use super::{Errno, Fs, Ino, Inode, Kind, ROOT};

/// A directory of the sandbox that is being compared.
struct Frame {
    /// The same directory in the old image, if it has it.
    old: Option<Ino>,
    /// The directory in the sandbox's file system.
    from: Ino,
    /// The directory in the new image; made when the first change needs it.
    to: Option<Ino>,
    /// Its name in the directory above.
    name: Vec<u8>,
    /// The names in the sandbox's directory and the old image's.
    names: Vec<Vec<u8>>,
    /// The next of `names` to look at.
    next: usize,
}

fn same_meta(a: &Inode, b: &Inode) -> bool {
    a.mode == b.mode && a.uid == b.uid && a.gid == b.gid
}

impl Fs {
    /// The inode a directory's entry names, if both exist.
    fn child(&self, dir: Ino, name: &[u8]) -> Option<Ino> {
        let ino = *self.dir(dir).ok()?.get(name)?;
        self.nodes.contains_key(&ino).then_some(ino)
    }

    /// The names of a directory here and of one in `other`.
    fn names_with(&self, dir: Ino, other: &Fs, other_dir: Option<Ino>) -> Vec<Vec<u8>> {
        let mut names = BTreeSet::new();
        if let Ok(entries) = self.dir(dir) {
            names.extend(entries.keys().cloned());
        }
        if let Some(entries) = other_dir.and_then(|d| other.dir(d).ok()) {
            names.extend(entries.keys().cloned());
        }
        names.into_iter().collect()
    }

    /// Takes away one name of a file, link or device.
    fn drop_name_of(&mut self, ino: Ino) {
        if let Some(node) = self.nodes.get_mut(&ino) {
            node.nlink = node.nlink.saturating_sub(1);
            self.dirty.insert(ino);
        }
        self.maybe_free(ino);
    }

    /// Removes the entry `name` of `parent` and, if it is a directory, all
    /// that is in it. Nothing happens if there is no such entry.
    fn remove_tree(&mut self, parent: Ino, name: &[u8]) -> Result<(), Errno> {
        if !self.dir(parent)?.contains_key(name) {
            return Ok(());
        }
        let Some(ino) = self.dir_mut(parent)?.remove(name) else {
            return Ok(());
        };
        if !self.nodes.get(&ino).is_some_and(Inode::is_dir) {
            self.drop_name_of(ino);
            return Ok(());
        }
        let p = self.inode_mut(parent)?;
        p.nlink = p.nlink.saturating_sub(1);
        // A directory is removed once: an entry that names one already
        // removed, as in a damaged image, finds nothing.
        let mut dirs = alloc::vec![ino];
        while let Some(dir) = dirs.pop() {
            let Some(node) = self.nodes.remove(&dir) else {
                continue;
            };
            self.dirty.remove(&dir);
            self.removed.insert(dir);
            let Kind::Dir(entries) = node.kind else {
                continue;
            };
            for child in entries.into_values() {
                if self.nodes.get(&child).is_some_and(Inode::is_dir) {
                    dirs.push(child);
                } else {
                    self.drop_name_of(child);
                }
            }
        }
        Ok(())
    }

    /// Adds an inode that no directory names yet.
    fn adopt(&mut self, node: Inode) -> Result<Ino, Errno> {
        // As `create`: no number twice, and none of an inode that is there.
        let ino = self.next;
        let next = ino.checked_add(1).ok_or(Errno::ENOSPC)?;
        if self.nodes.contains_key(&ino) {
            return Err(Errno::ENOSPC);
        }
        self.next = next;
        self.bytes += node.size_of_content();
        self.nodes.insert(ino, node);
        self.dirty.insert(ino);
        Ok(ino)
    }

    /// The directory in `self` for the last of `stack`, made if it is not
    /// there, with the directories above it. What is in the way, which is
    /// not a directory, is removed.
    fn ensure(&mut self, stack: &mut [Frame], changed: &Fs) -> Result<Ino, Errno> {
        let mut parent = ROOT;
        for frame in stack.iter_mut() {
            parent = match frame.to {
                Some(ino) => ino,
                None => {
                    self.remove_tree(parent, &frame.name)?;
                    let like = changed.inode(frame.from)?;
                    let ino = self.adopt(carry(Kind::Dir(BTreeMap::new()), 2, like))?;
                    self.dir_mut(parent)?.insert(frame.name.clone(), ino);
                    self.inode_mut(parent)?.nlink += 1;
                    frame.to = Some(ino);
                    ino
                }
            };
        }
        Ok(parent)
    }

    /// Makes in `self`, a new image, the changes that `changed` holds
    /// against the image `old` it was made from. Changes are found by path:
    ///
    /// - a file, link or device that `changed` has and `old` has not, or has
    ///   with other content, mode or owner, is put at its path, in the place
    ///   of what `self` has there;
    /// - a path that `old` has and `changed` has not is removed;
    /// - a directory `changed` added, or whose mode or owner it changed, is
    ///   made or changed; one `self` has too keeps its own entries;
    /// - everything else stays as `self` has it. A directory is made for a
    ///   change in it even if `self` has no such directory.
    ///
    /// Names of one file in `changed` name one file afterwards, if each was
    /// added or changed; a name left as it was in `old` gets the file of
    /// `self`. An entry that names no inode is passed over.
    ///
    /// Returns the number of paths added, changed or removed. Fails with
    /// `ENOSPC` if the result is over the quota of `self`, and with `ELOOP`
    /// if a directory of `changed` is inside itself; `self` is then of no
    /// use.
    pub fn rebase(&mut self, old: &Fs, mut changed: Fs) -> Result<u64, Errno> {
        let mut paths = 0u64;
        // Inodes of `changed` that were copied, and where to.
        let mut copied: BTreeMap<Ino, Ino> = BTreeMap::new();
        let mut seen: BTreeSet<Ino> = BTreeSet::new();
        seen.insert(ROOT);
        // The root is a directory like the others: a mode or an owner
        // the sandbox gave it is kept, and what it left is the image's.
        if let (Some(was), Some(now)) = (old.nodes.get(&ROOT), changed.nodes.get(&ROOT))
            && !same_meta(was, now)
        {
            paths += 1;
            let meta = (now.mode, now.uid, now.gid, now.mtime, now.ctime);
            let n = self.inode_mut(ROOT)?;
            (n.mode, n.uid, n.gid, n.mtime, n.ctime) = meta;
        }
        let mut stack = alloc::vec![Frame {
            old: Some(ROOT),
            from: ROOT,
            to: Some(ROOT),
            name: Vec::new(),
            names: changed.names_with(ROOT, old, Some(ROOT)),
            next: 0,
        }];
        while let Some(top) = stack.last_mut() {
            let Some(name) = top.names.get(top.next).cloned() else {
                stack.pop();
                continue;
            };
            top.next += 1;
            let (old_dir, from, to) = (top.old, top.from, top.to);
            let was = old_dir
                .and_then(|d| old.child(d, &name))
                .and_then(|i| Some((i, old.nodes.get(&i)?)));
            let Some(ino) = changed.child(from, &name) else {
                // The sandbox removed it, or never had it.
                if was.is_some() {
                    paths += 1;
                    if let Some(parent) = to {
                        self.remove_tree(parent, &name)?;
                    }
                }
                continue;
            };
            let node = changed.inode(ino)?;
            if node.is_dir() {
                if !seen.insert(ino) {
                    return Err(Errno::ELOOP);
                }
                let old_same = was.filter(|(_, o)| o.is_dir());
                let new_meta = !old_same.is_some_and(|(_, o)| same_meta(o, node));
                let meta = carry(Kind::Dir(BTreeMap::new()), 2, node);
                let there = to
                    .and_then(|parent| self.child(parent, &name))
                    .filter(|&i| self.nodes.get(&i).is_some_and(Inode::is_dir));
                stack.push(Frame {
                    old: old_same.map(|(i, _)| i),
                    from: ino,
                    to: there,
                    names: changed.names_with(ino, old, old_same.map(|(i, _)| i)),
                    name,
                    next: 0,
                });
                if new_meta {
                    paths += 1;
                    let dir = self.ensure(&mut stack, &changed)?;
                    let n = self.inode_mut(dir)?;
                    (n.mode, n.uid, n.gid) = (meta.mode, meta.uid, meta.gid);
                    (n.mtime, n.ctime) = (meta.mtime, meta.ctime);
                }
                continue;
            }
            if was.is_some_and(|(_, o)| o.kind == node.kind && same_meta(o, node)) {
                continue;
            }
            paths += 1;
            let shared = node.nlink > 1;
            let parent = self.ensure(&mut stack, &changed)?;
            self.remove_tree(parent, &name)?;
            let target = if let Some(&target) = copied.get(&ino) {
                self.inode_mut(target)?.nlink += 1;
                target
            } else {
                let source = changed.nodes.get_mut(&ino).ok_or(Errno::ENOENT)?;
                // Content moves; it is copied only if another name may
                // still be compared with it.
                let kind = if shared {
                    source.kind.clone()
                } else {
                    core::mem::replace(&mut source.kind, Kind::Symlink(Vec::new()))
                };
                let target = self.adopt(carry(kind, 1, source))?;
                copied.insert(ino, target);
                target
            };
            self.dir_mut(parent)?.insert(name, target);
        }
        if self.bytes > self.quota {
            return Err(Errno::ENOSPC);
        }
        Ok(paths)
    }
}

/// An inode with the content `kind` and the mode, owner and times of `like`.
fn carry(kind: Kind, nlink: u32, like: &Inode) -> Inode {
    Inode {
        kind,
        mode: like.mode,
        uid: like.uid,
        gid: like.gid,
        nlink,
        mtime: like.mtime,
        ctime: like.ctime,
        opens: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paths of a file system with what is at each: `d` and the mode of
    /// a directory, the content of a file, `->` and the target of a link.
    fn listing(fs: &Fs) -> Vec<(alloc::string::String, alloc::string::String)> {
        use alloc::string::String;
        let mut out = Vec::new();
        let mut dirs = alloc::vec![(String::new(), ROOT)];
        while let Some((path, dir)) = dirs.pop() {
            for (name, &ino) in fs.entries(dir).expect("directory") {
                let path = alloc::format!("{path}/{}", String::from_utf8_lossy(name));
                let node = fs.inode(ino).expect("inode");
                let what = match &node.kind {
                    Kind::Dir(_) => {
                        dirs.push((path.clone(), ino));
                        alloc::format!("d{:o}", node.mode)
                    }
                    Kind::File(d) => String::from_utf8_lossy(d).into_owned(),
                    Kind::Symlink(t) => alloc::format!("->{}", String::from_utf8_lossy(t)),
                    Kind::Dev(_) => "dev".into(),
                };
                out.push((path, what));
            }
        }
        out.sort();
        out
    }

    fn at<'a>(
        list: &'a [(alloc::string::String, alloc::string::String)],
        path: &str,
    ) -> Option<&'a str> {
        list.iter()
            .find(|(p, _)| p == path)
            .map(|(_, w)| w.as_str())
    }

    /// An image, and a second file system with the image's inodes, as a
    /// sandbox has it when it starts.
    fn image(build: impl Fn(&mut Fs)) -> Fs {
        let mut fs = Fs::new(1 << 20);
        build(&mut fs);
        Fs::restore(&fs.snapshot()).expect("image")
    }

    fn old_image() -> Fs {
        image(|fs| {
            for dir in ["/bin", "/etc", "/lib/py", "/opt/gone", "/work"] {
                fs.mkdir_p(dir.as_bytes(), 0o755).expect("mkdir");
            }
            for (path, data) in [
                ("/bin/tool", "tool 1"),
                ("/bin/edited", "edited 1"),
                ("/bin/removed", "removed 1"),
                ("/bin/dropped", "dropped 1"),
                ("/bin/dropped-edited", "dropped 1"),
                ("/bin/chmod", "chmod 1"),
                ("/bin/rewritten", "same"),
                ("/etc/conf", "conf 1"),
                ("/lib/py/a.py", "a 1"),
                ("/opt/gone/data", "data 1"),
                ("/opt/gone/kept", "kept 1"),
                ("/was-file", "file"),
            ] {
                fs.write_file(path.as_bytes(), data.as_bytes(), 0o644)
                    .expect("write");
            }
            fs.mkdir_p(b"/was-dir/sub", 0o755).expect("mkdir");
            fs.symlink(b"/bin/sh", b"tool").expect("symlink");
        })
    }

    fn new_image() -> Fs {
        image(|fs| {
            // Other inode numbers than in the old image for the same paths.
            fs.write_file(b"/padding", b"", 0o644).expect("write");
            for dir in ["/work", "/lib/py", "/etc", "/bin", "/usr/share"] {
                fs.mkdir_p(dir.as_bytes(), 0o755).expect("mkdir");
            }
            for (path, data) in [
                ("/bin/tool", "tool 2"),
                ("/bin/edited", "edited 2"),
                ("/bin/removed", "removed 2"),
                ("/bin/chmod", "chmod 2"),
                ("/bin/rewritten", "same 2"),
                ("/bin/new-tool", "new 2"),
                ("/etc/conf", "conf 2"),
                ("/lib/py/a.py", "a 2"),
                ("/lib/py/b.py", "b 2"),
                ("/work/taken", "image's"),
                ("/was-file", "file 2"),
            ] {
                fs.write_file(path.as_bytes(), data.as_bytes(), 0o644)
                    .expect("write");
            }
            fs.mkdir_p(b"/was-dir/sub", 0o755).expect("mkdir");
            fs.mkdir_p(b"/shared-dir", 0o755).expect("mkdir");
            fs.write_file(b"/shared-dir/image", b"image's", 0o644)
                .expect("write");
            fs.symlink(b"/bin/sh", b"new-tool").expect("symlink");
        })
    }

    /// What a sandbox did on the old image.
    fn work(fs: &mut Fs) {
        fs.mark_clean();
        // Added: a file, a directory with a file, a link.
        fs.write_file(b"/work/notes", b"notes", 0o600)
            .expect("write");
        fs.mkdir_p(b"/work/project/src", 0o750).expect("mkdir");
        fs.write_file(b"/work/project/src/main", b"main", 0o644)
            .expect("write");
        fs.symlink(b"/work/link", b"notes").expect("symlink");
        fs.mkdir_p(b"/work/empty", 0o700).expect("mkdir");
        // Added where the new image has something.
        fs.write_file(b"/work/taken", b"sandbox's", 0o644)
            .expect("write");
        fs.mkdir_p(b"/shared-dir", 0o700).expect("mkdir");
        fs.write_file(b"/shared-dir/own", b"own", 0o644)
            .expect("write");
        // Changed: content, mode.
        fs.write_file(b"/bin/edited", b"edited by sandbox", 0o644)
            .expect("write");
        fs.write_file(b"/bin/dropped-edited", b"kept", 0o644)
            .expect("write");
        let ino = fs
            .resolve(b"/", b"/bin/chmod", true)
            .expect("resolve")
            .ino
            .expect("there");
        fs.inode_mut(ino).expect("inode").mode = 0o755;
        // Written again with what it held: not a change.
        fs.write_file(b"/bin/rewritten", b"same", 0o644)
            .expect("write");
        // Removed: a file, and a directory the new image does not have.
        let bin = fs
            .resolve(b"/", b"/bin", true)
            .expect("resolve")
            .ino
            .expect("there");
        fs.unlink(bin, b"removed", 0).expect("unlink");
        // A file in a directory the new image dropped.
        fs.write_file(b"/opt/gone/data", b"data by sandbox", 0o644)
            .expect("write");
        // A file became a directory and a directory a file.
        fs.unlink(ROOT, b"was-file", 0).expect("unlink");
        fs.mkdir_p(b"/was-file/inside", 0o755).expect("mkdir");
        let dir = fs
            .resolve(b"/", b"/was-dir", true)
            .expect("resolve")
            .ino
            .expect("there");
        fs.rmdir(dir, b"sub", 0).expect("rmdir");
        fs.rmdir(ROOT, b"was-dir", 0).expect("rmdir");
        fs.write_file(b"/was-dir", b"now a file", 0o644)
            .expect("write");
        // Two names of one new file, and a second name of an image's file.
        let work = fs
            .resolve(b"/", b"/work", true)
            .expect("resolve")
            .ino
            .expect("there");
        let notes = fs
            .resolve(b"/", b"/work/notes", true)
            .expect("resolve")
            .ino
            .expect("there");
        fs.link(notes, work, b"notes-2", 0).expect("link");
        let tool = fs
            .resolve(b"/", b"/bin/tool", true)
            .expect("resolve")
            .ino
            .expect("there");
        fs.link(tool, work, b"tool-copy", 0).expect("link");
    }

    #[test]
    fn each_kind_of_change_lands_by_path() {
        let old = old_image();
        let mut sandbox = old.clone();
        work(&mut sandbox);
        let mut new = new_image();
        let paths = new.rebase(&old, sandbox).expect("rebase");
        let l = listing(&new);
        let at = |path| at(&l, path);

        // Added, where the new image has nothing.
        assert_eq!(at("/work/notes"), Some("notes"));
        assert_eq!(at("/work/project"), Some("d750"));
        assert_eq!(at("/work/project/src/main"), Some("main"));
        assert_eq!(at("/work/link"), Some("->notes"));
        assert_eq!(at("/work/empty"), Some("d700"));
        // Added, where the new image has something: the sandbox's; a
        // directory keeps the image's entries too.
        assert_eq!(at("/work/taken"), Some("sandbox's"));
        assert_eq!(at("/shared-dir"), Some("d700"));
        assert_eq!(at("/shared-dir/own"), Some("own"));
        assert_eq!(at("/shared-dir/image"), Some("image's"));
        // Changed: the sandbox's, also where the image dropped the file.
        assert_eq!(at("/bin/edited"), Some("edited by sandbox"));
        assert_eq!(at("/bin/dropped-edited"), Some("kept"));
        assert_eq!(at("/bin/chmod"), Some("chmod 1"));
        // Removed stays removed.
        assert_eq!(at("/bin/removed"), None);
        // Not touched: the new image's, with what it added and dropped.
        assert_eq!(at("/bin/tool"), Some("tool 2"));
        assert_eq!(at("/bin/rewritten"), Some("same 2"));
        assert_eq!(at("/bin/new-tool"), Some("new 2"));
        assert_eq!(at("/bin/sh"), Some("->new-tool"));
        assert_eq!(at("/bin/dropped"), None);
        assert_eq!(at("/etc/conf"), Some("conf 2"));
        assert_eq!(at("/lib/py/a.py"), Some("a 2"));
        assert_eq!(at("/lib/py/b.py"), Some("b 2"));
        assert_eq!(at("/usr/share"), Some("d755"));
        // A directory the image dropped is made for the sandbox's file, and
        // holds nothing else.
        assert_eq!(at("/opt/gone/data"), Some("data by sandbox"));
        assert_eq!(at("/opt/gone/kept"), None);
        // A change of kind is the sandbox's.
        assert_eq!(at("/was-file"), Some("d755"));
        assert_eq!(at("/was-file/inside"), Some("d755"));
        assert_eq!(at("/was-dir"), Some("now a file"));
        assert_eq!(at("/was-dir/sub"), None);
        // A second name of an image's file is a copy of what it held.
        assert_eq!(at("/work/tool-copy"), Some("tool 1"));
        assert_eq!(paths, 19);

        // Two names of one new file are one file.
        let a = new
            .resolve(b"/", b"/work/notes", true)
            .expect("resolve")
            .ino;
        let b = new
            .resolve(b"/", b"/work/notes-2", true)
            .expect("resolve")
            .ino;
        assert_eq!(a, b);
        assert_eq!(new.inode(a.expect("there")).expect("inode").nlink, 2);
        let mode = |p: &[u8]| {
            let ino = new
                .resolve(b"/", p, true)
                .expect("resolve")
                .ino
                .expect("there");
            new.inode(ino).expect("inode").mode
        };
        assert_eq!(mode(b"/work/notes"), 0o600);
        assert_eq!(mode(b"/bin/chmod"), 0o755);

        // The result is a valid file system whose size is counted right, and
        // what is stored of it gives it back on the new image.
        let stored = Fs::restore(&new.snapshot()).expect("valid");
        assert_eq!(stored.used_bytes(), new.used_bytes());
        let mut again = new_image();
        let (changed, removed) = new.take_changes();
        for ino in removed {
            again.forget(ino);
        }
        for ino in changed {
            let bytes = new.encode_inode(ino).expect("encode");
            again.import_inode(ino, &bytes).expect("import");
        }
        assert_eq!(listing(&again), l);
    }

    #[test]
    fn nothing_changed_gives_the_new_image() {
        let old = old_image();
        let mut new = new_image();
        let before = listing(&new);
        assert_eq!(new.rebase(&old, old.clone()), Ok(0));
        assert_eq!(listing(&new), before);
        assert_eq!(new.take_changes(), (Vec::new(), Vec::new()));
        // And onto the same image, a sandbox is what it was.
        let mut sandbox = old.clone();
        work(&mut sandbox);
        let want = listing(&sandbox);
        let mut same = old.clone();
        same.rebase(&old, sandbox).expect("rebase");
        assert_eq!(listing(&same), want);
    }

    #[test]
    fn the_root_keeps_what_the_sandbox_made_of_it() {
        let old = old_image();
        // Not changed: the new image's.
        let mut new = new_image();
        new.inode_mut(ROOT).expect("root").mode = 0o711;
        assert_eq!(new.rebase(&old, old.clone()), Ok(0));
        assert_eq!(new.inode(ROOT).expect("root").mode, 0o711);
        // Changed: the sandbox's.
        let mut sandbox = old.clone();
        let root = sandbox.inode_mut(ROOT).expect("root");
        (root.mode, root.uid, root.gid) = (0o700, 7, 8);
        let mut new = new_image();
        assert_eq!(new.rebase(&old, sandbox), Ok(1));
        let root = new.inode(ROOT).expect("root");
        assert_eq!((root.mode, root.uid, root.gid), (0o700, 7, 8));
    }

    #[test]
    fn an_image_at_the_last_inode_number_takes_no_more() {
        let old = old_image();
        let mut sandbox = old.clone();
        sandbox.write_file(b"/work/f", b"f", 0o644).expect("write");
        let mut new = new_image();
        let root = new.encode_inode(ROOT).expect("root");
        new.import_inode(u64::MAX, &root).expect("import");
        assert_eq!(new.rebase(&old, sandbox).err(), Some(Errno::ENOSPC));
    }

    #[test]
    fn damaged_input_is_an_error_not_a_panic() {
        let old = old_image();
        // Over the quota of the new image.
        let mut sandbox = old.clone();
        sandbox
            .write_file(b"/work/big", &[7; 4000], 0o644)
            .expect("write");
        let mut small = new_image();
        small.set_quota(1000);
        assert_eq!(small.rebase(&old, sandbox).err(), Some(Errno::ENOSPC));
        // A directory inside itself, and an entry that names no inode.
        let mut sandbox = old.clone();
        let work = sandbox
            .resolve(b"/", b"/work", true)
            .expect("resolve")
            .ino
            .expect("there");
        sandbox
            .dir_mut(work)
            .expect("dir")
            .insert(b"loop".to_vec(), work);
        assert_eq!(new_image().rebase(&old, sandbox).err(), Some(Errno::ELOOP));
        let mut sandbox = old.clone();
        sandbox
            .dir_mut(work)
            .expect("dir")
            .insert(b"nothing".to_vec(), 9999);
        sandbox.write_file(b"/work/f", b"f", 0o644).expect("write");
        let mut new = new_image();
        assert_eq!(new.rebase(&old, sandbox), Ok(1));
        assert_eq!(at(&listing(&new), "/work/nothing"), None);
    }
}
