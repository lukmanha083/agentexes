//! The Linux system calls the sandbox answers (the RISC-V 64 numbering).
//!
//! What is not here returns `ENOSYS` and is listed in
//! `ExecResult::unknown_syscalls`. There are no threads, no sockets and no
//! terminals; every process is root.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ops::Bound;

use crate::elf::{MMAP_BASE, MMAP_END, STACK_SIZE};
use crate::fs::{Dev, Errno, Ino, Kind, Resolved, ends_in_dots};
use crate::kernel::{
    FdEntry, FileKind, FileRef, HostCall, HostState, NS_PER_INSN, OpenFile, PIPE_CAP, Pipe,
    Process, Program, SIGKILL, SIGPIPE, SIGSTOP, Sandbox, SigAction, State, Sys,
};
use crate::mem::{Fault, page_up};

enum E {
    Errno(Errno),
    Block,
    NoReturn,
    Exited,
}

/// Bytes of standard input after which a host command is given no more (it
/// may get up to one read, 64 KiB, beyond). One more than the
/// largest input a host command takes (a transfer of 16 MiB), so that the
/// host sees that an input is too large and can refuse it: input that is cut
/// off without a word would be stored as if it were whole.
pub(crate) const HOST_STDIN_MAX: usize = (16 << 20) + 1;

impl From<Errno> for E {
    fn from(e: Errno) -> Self {
        E::Errno(e)
    }
}

impl From<Fault> for E {
    fn from(_: Fault) -> Self {
        E::Errno(Errno::EFAULT)
    }
}

type R = Result<i64, E>;

const AT_FDCWD: i32 = -100;
const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
const AT_REMOVEDIR: u64 = 0x200;
const AT_SYMLINK_FOLLOW: u64 = 0x400;
const AT_EMPTY_PATH: u64 = 0x1000;

const O_ACCMODE: u32 = 3;
const O_WRONLY: u32 = 1;
const O_CREAT: u32 = 0o100;
const O_EXCL: u32 = 0o200;
const O_TRUNC: u32 = 0o1000;
const O_APPEND: u32 = 0o2000;
const O_NONBLOCK: u32 = 0o4000;
const O_DIRECTORY: u32 = 0o200_000;
const O_NOFOLLOW: u32 = 0o400_000;
const O_CLOEXEC: u32 = 0o2_000_000;

const POLLIN: u16 = 1;
const POLLOUT: u16 = 4;
const POLLERR: u16 = 8;
const POLLHUP: u16 = 0x10;
const POLLNVAL: u16 = 0x20;

const UNMASKABLE: u64 = (1 << (SIGKILL - 1)) | (1 << (SIGSTOP - 1));

struct Stat {
    ino: u64,
    mode: u32,
    nlink: u32,
    uid: u32,
    gid: u32,
    rdev: u64,
    size: u64,
    mtime: u64,
    ctime: u64,
}

impl Stat {
    fn bytes(&self) -> [u8; 128] {
        let mut b = [0u8; 128];
        let mut put =
            |off: usize, v: u64, n: usize| b[off..off + n].copy_from_slice(&v.to_le_bytes()[..n]);
        put(0, 1, 8);
        put(8, self.ino, 8);
        put(16, u64::from(self.mode), 4);
        put(20, u64::from(self.nlink), 4);
        put(24, u64::from(self.uid), 4);
        put(28, u64::from(self.gid), 4);
        put(32, self.rdev, 8);
        put(48, self.size, 8);
        put(56, 4096, 4);
        put(64, self.size.div_ceil(512), 8);
        for (off, t) in [(72, self.mtime), (88, self.mtime), (104, self.ctime)] {
            put(off, t / 1_000_000_000, 8);
            put(off + 8, t % 1_000_000_000, 8);
        }
        b
    }

    fn statx(&self) -> [u8; 256] {
        let mut b = [0u8; 256];
        let mut put =
            |off: usize, v: u64, n: usize| b[off..off + n].copy_from_slice(&v.to_le_bytes()[..n]);
        put(0, 0x7ff, 4);
        put(4, 4096, 4);
        put(16, u64::from(self.nlink), 4);
        put(20, u64::from(self.uid), 4);
        put(24, u64::from(self.gid), 4);
        put(28, u64::from(self.mode), 2);
        put(32, self.ino, 8);
        put(40, self.size, 8);
        put(48, self.size.div_ceil(512), 8);
        for (off, t) in [
            (64, self.mtime),
            (80, self.ctime),
            (96, self.ctime),
            (112, self.mtime),
        ] {
            put(off, t / 1_000_000_000, 8);
            put(off + 8, t % 1_000_000_000, 4);
        }
        put(128, self.rdev >> 8, 4);
        put(132, self.rdev & 0xff, 4);
        put(140, 1, 4);
        b
    }
}

fn dev_number(dev: Dev) -> u64 {
    let minor = match dev {
        Dev::Null => 3,
        Dev::Zero => 5,
        Dev::Full => 7,
        Dev::Random => 9,
    };
    (1 << 8) | minor
}

/// The descriptor that paths such as `/dev/stdin` and `/dev/fd/3` name.
fn fd_alias(path: &[u8]) -> Option<u64> {
    match path {
        b"/dev/stdin" => Some(0),
        b"/dev/stdout" => Some(1),
        b"/dev/stderr" => Some(2),
        _ => {
            let n = path
                .strip_prefix(b"/dev/fd/")
                .or_else(|| path.strip_prefix(b"/proc/self/fd/"))?;
            core::str::from_utf8(n).ok()?.parse().ok()
        }
    }
}

fn new_file(kind: FileKind, flags: u32, path: Vec<u8>) -> FileRef {
    Rc::new(RefCell::new(OpenFile {
        kind,
        pos: 0,
        flags,
        path,
        dir_last: None,
        dir_dots: 0,
    }))
}

fn path_arg(p: &mut Process, addr: u64) -> Result<Vec<u8>, E> {
    Ok(p.mem.read_cstr(addr, 4096)?.ok_or(Errno::ENAMETOOLONG)?)
}

/// Reads a `timespec` as nanoseconds.
fn timespec(p: &mut Process, addr: u64) -> Result<u64, E> {
    let sec = p.mem.read_u64(addr)? as i64;
    let nsec = p.mem.read_u64(addr + 8)? as i64;
    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
        return Err(Errno::EINVAL.into());
    }
    Ok((sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(nsec as u64))
}

fn write_timespec(p: &mut Process, addr: u64, ns: u64) -> Result<(), E> {
    p.mem.write_u64(addr, ns / 1_000_000_000)?;
    p.mem.write_u64(addr + 8, ns % 1_000_000_000)?;
    Ok(())
}

impl Sandbox {
    /// Runs the system call the registers of `p` ask for.
    pub(crate) fn syscall(&mut self, p: &mut Process) -> Sys {
        let nr = p.cpu.x[17];
        let a = [
            p.cpu.x[10],
            p.cpu.x[11],
            p.cpu.x[12],
            p.cpu.x[13],
            p.cpu.x[14],
            p.cpu.x[15],
        ];
        let r = self.dispatch(p, nr, a);
        let out = match r {
            Ok(v) => Sys::Ret(v),
            Err(E::Errno(e)) => Sys::Ret(-i64::from(e.0)),
            Err(E::Block) => Sys::Block,
            Err(E::NoReturn) => Sys::NoReturn,
            Err(E::Exited) => Sys::Exited,
        };
        if self.trace && self.trace_log.len() < 100_000 {
            let res = match &out {
                Sys::Ret(v) => format!("{v}"),
                Sys::Block => "blocked".into(),
                Sys::NoReturn => "-".into(),
                Sys::Exited => "exit".into(),
            };
            if !matches!(out, Sys::Block) || p.state != State::Blocked {
                self.trace_log.push(format!(
                    "[{}] {}({:#x}, {:#x}, {:#x}, {:#x}) = {}",
                    p.pid, nr, a[0], a[1], a[2], a[3], res
                ));
            }
        }
        out
    }

    #[allow(clippy::too_many_lines)]
    fn dispatch(&mut self, p: &mut Process, nr: u64, a: [u64; 6]) -> R {
        match nr {
            17 => {
                let mut cwd = p.cwd.clone();
                cwd.push(0);
                if cwd.len() as u64 > a[1] {
                    return Err(Errno::ERANGE.into());
                }
                p.mem.write_bytes(a[0], &cwd)?;
                Ok(cwd.len() as i64)
            }
            23 => Ok(p.add_fd(p.file(a[0])?, false, 0)?),
            24 => {
                let file = p.file(a[0])?;
                let new = a[1] as usize;
                if a[0] == a[1] || new >= crate::kernel::MAX_FDS {
                    return Err(Errno::EINVAL.into());
                }
                if new >= p.fds.len() {
                    p.fds.resize(new + 1, None);
                }
                let cloexec = a[2] as u32 & O_CLOEXEC != 0;
                if let Some(old) = p.fds[new].replace(FdEntry { file, cloexec }) {
                    self.release(old.file);
                }
                Ok(new as i64)
            }
            25 => self.fcntl(p, a),
            29 => self.ioctl(p, a),
            // flock, sync, fsync, fdatasync, msync, madvise, mprotect, fadvise64
            32 | 81 | 82 | 83 | 227 | 233 | 226 | 223 => Ok(0),
            34 => {
                let path = path_arg(p, a[1])?;
                let r = self.resolve_at(p, a[0], &path, false)?;
                if r.ino.is_some() {
                    return Err(Errno::EEXIST.into());
                }
                let mode = a[2] as u32 & !p.umask;
                self.fs.create(
                    r.parent,
                    &r.name,
                    Kind::Dir(BTreeMap::new()),
                    mode,
                    self.now(),
                )?;
                Ok(0)
            }
            35 => {
                let path = path_arg(p, a[1])?;
                let r = self.resolve_at(p, a[0], &path, false)?;
                r.ino.ok_or(Errno::ENOENT)?;
                // A link with `/` after it is what it leads to, which has
                // no entry here; `d/.` and `d/..` name a directory, and no
                // entry of one.
                if r.link {
                    return Err(Errno::ENOTDIR.into());
                }
                if r.name.is_empty() || ends_in_dots(&path) {
                    return Err(Errno::EINVAL.into());
                }
                if a[2] & AT_REMOVEDIR != 0 {
                    self.fs.rmdir(r.parent, &r.name, self.now())?;
                } else {
                    self.fs.unlink(r.parent, &r.name, self.now())?;
                }
                Ok(0)
            }
            36 => {
                let target = path_arg(p, a[0])?;
                let path = path_arg(p, a[2])?;
                let r = self.resolve_at(p, a[1], &path, false)?;
                if r.ino.is_some() {
                    return Err(Errno::EEXIST.into());
                }
                self.fs
                    .create(r.parent, &r.name, Kind::Symlink(target), 0o777, self.now())?;
                Ok(0)
            }
            37 => {
                let old = path_arg(p, a[1])?;
                let new = path_arg(p, a[3])?;
                let from = self.resolve_at(p, a[0], &old, a[4] & AT_SYMLINK_FOLLOW != 0)?;
                let to = self.resolve_at(p, a[2], &new, false)?;
                if to.ino.is_some() {
                    return Err(Errno::EEXIST.into());
                }
                self.fs.link(
                    from.ino.ok_or(Errno::ENOENT)?,
                    to.parent,
                    &to.name,
                    self.now(),
                )?;
                Ok(0)
            }
            43 | 44 => {
                let mut b = [0u8; 120];
                let quota = self.fs.quota() / 4096;
                let free = quota.saturating_sub(self.fs.used_bytes().div_ceil(4096));
                let fields = [
                    0x0102_1994,
                    4096,
                    quota,
                    free,
                    free,
                    1 << 20,
                    1 << 20,
                    0,
                    255,
                    4096,
                    0,
                ];
                for (i, v) in fields.iter().enumerate() {
                    b[i * 8..i * 8 + 8].copy_from_slice(&u64::to_le_bytes(*v));
                }
                p.mem.write_bytes(a[1], &b)?;
                Ok(0)
            }
            45 => {
                let path = path_arg(p, a[0])?;
                let ino = self
                    .resolve_at(p, AT_FDCWD as u64, &path, true)?
                    .ino
                    .ok_or(Errno::ENOENT)?;
                self.fs.truncate(ino, a[1], self.now())?;
                Ok(0)
            }
            46 => {
                let ino = self.writable_file(p, a[0])?;
                self.fs.truncate(ino, a[1], self.now())?;
                Ok(0)
            }
            47 => {
                let ino = self.writable_file(p, a[0])?;
                let end = a[2].checked_add(a[3]).ok_or(Errno::EINVAL)?;
                if a[1] == 0 && end > self.fs.inode(ino)?.size() {
                    self.fs.truncate(ino, end, self.now())?;
                }
                Ok(0)
            }
            48 | 439 => {
                let path = path_arg(p, a[1])?;
                if fd_alias(&path).is_some() {
                    return Ok(0);
                }
                let ino = self
                    .resolve_at(p, a[0], &path, true)?
                    .ino
                    .ok_or(Errno::ENOENT)?;
                let node = self.fs.inode(ino)?;
                if a[2] & 1 != 0 && !node.is_dir() && node.mode & 0o111 == 0 {
                    return Err(Errno::EACCES.into());
                }
                Ok(0)
            }
            49 => {
                let path = path_arg(p, a[0])?;
                let r = self.resolve_at(p, AT_FDCWD as u64, &path, true)?;
                if !self.fs.inode(r.ino.ok_or(Errno::ENOENT)?)?.is_dir() {
                    return Err(Errno::ENOTDIR.into());
                }
                p.cwd = r.path;
                Ok(0)
            }
            50 => {
                let file = p.file(a[0])?;
                let file = file.borrow();
                if !matches!(file.kind, FileKind::Dir(_)) {
                    return Err(Errno::ENOTDIR.into());
                }
                p.cwd = file.path.clone();
                Ok(0)
            }
            52 => {
                let ino = self.fd_inode(p, a[0])?;
                self.chmod(ino, a[1])
            }
            53 => {
                let path = path_arg(p, a[1])?;
                let ino = self
                    .resolve_at(p, a[0], &path, true)?
                    .ino
                    .ok_or(Errno::ENOENT)?;
                self.chmod(ino, a[2])
            }
            54 => {
                let path = path_arg(p, a[1])?;
                let follow = a[4] & AT_SYMLINK_NOFOLLOW == 0;
                let ino = if path.is_empty() && a[4] & AT_EMPTY_PATH != 0 {
                    self.fd_inode(p, a[0])?
                } else {
                    self.resolve_at(p, a[0], &path, follow)?
                        .ino
                        .ok_or(Errno::ENOENT)?
                };
                self.chown(ino, a[2], a[3])
            }
            55 => {
                let ino = self.fd_inode(p, a[0])?;
                self.chown(ino, a[1], a[2])
            }
            56 => self.openat(p, a),
            57 => {
                let entry = usize::try_from(a[0])
                    .ok()
                    .and_then(|i| p.fds.get_mut(i))
                    .and_then(Option::take)
                    .ok_or(Errno::EBADF)?;
                self.release(entry.file);
                Ok(0)
            }
            59 => {
                self.next_pipe += 1;
                let pipe = Rc::new(RefCell::new(Pipe {
                    buf: alloc::collections::VecDeque::new(),
                    readers: 1,
                    writers: 1,
                    ino: crate::kernel::PIPE_INO + self.next_pipe,
                }));
                let flags = a[1] as u32;
                let cloexec = flags & O_CLOEXEC != 0;
                let status = flags & O_NONBLOCK;
                let r = p.add_fd(
                    new_file(FileKind::PipeRead(pipe.clone()), status, Vec::new()),
                    cloexec,
                    0,
                )?;
                // A call that fails leaves no descriptor: an end of a pipe
                // that nobody knows of would keep the other from its end.
                let w = p.add_fd(
                    new_file(FileKind::PipeWrite(pipe), status | O_WRONLY, Vec::new()),
                    cloexec,
                    0,
                );
                let told = w.map_err(E::from).and_then(|w| {
                    p.mem.write_u32(a[0], r as u32)?;
                    p.mem.write_u32(a[0].wrapping_add(4), w as u32)?;
                    Ok(w)
                });
                if let Err(e) = told {
                    for fd in [Some(r), w.ok()].into_iter().flatten() {
                        if let Some(entry) = p.fds.get_mut(fd as usize).and_then(Option::take) {
                            self.release(entry.file);
                        }
                    }
                    return Err(e);
                }
                Ok(0)
            }
            61 => self.getdents(p, a),
            62 => {
                let file = p.file(a[0])?;
                let mut file = file.borrow_mut();
                let off = a[1] as i64;
                let base = match (&file.kind, a[2]) {
                    (FileKind::Dir(_), 0) if off == 0 => {
                        file.dir_last = None;
                        file.dir_dots = 0;
                        return Ok(0);
                    }
                    (FileKind::File(_) | FileKind::Dev(_), 0) => 0,
                    (FileKind::File(_) | FileKind::Dev(_), 1) => file.pos as i64,
                    (FileKind::File(ino), 2) => self.fs.inode(*ino)?.size() as i64,
                    (FileKind::Dev(_), 2) => 0,
                    (FileKind::File(_) | FileKind::Dev(_) | FileKind::Dir(_), _) => {
                        return Err(Errno::EINVAL.into());
                    }
                    _ => return Err(Errno::ESPIPE.into()),
                };
                let pos = base
                    .checked_add(off)
                    .filter(|&v| v >= 0)
                    .ok_or(Errno::EINVAL)?;
                file.pos = pos as u64;
                Ok(pos)
            }
            63 => {
                let file = p.file(a[0])?;
                let data = self.file_read(&file, a[2].min(1 << 20) as usize, None)?;
                p.mem.write_bytes(a[1], &data)?;
                Ok(data.len() as i64)
            }
            64 => {
                let file = p.file(a[0])?;
                let mut data = alloc::vec![0u8; a[2].min(1 << 20) as usize];
                p.mem.read_bytes(a[1], &mut data)?;
                Ok(self.file_write(p, &file, &data, None)? as i64)
            }
            65 | 66 => {
                let file = p.file(a[0])?;
                let mut vecs = Vec::new();
                let mut total = 0usize;
                for i in 0..a[2].min(1024) {
                    let base = p.mem.read_u64(a[1] + i * 16)?;
                    let len = (p.mem.read_u64(a[1] + i * 16 + 8)? as usize).min((1 << 20) - total);
                    total += len;
                    vecs.push((base, len));
                }
                if nr == 66 {
                    let mut data = alloc::vec![0u8; total];
                    let mut at = 0;
                    for (base, len) in vecs {
                        p.mem.read_bytes(base, &mut data[at..at + len])?;
                        at += len;
                    }
                    return Ok(self.file_write(p, &file, &data, None)? as i64);
                }
                let data = self.file_read(&file, total, None)?;
                let mut at = 0;
                for (base, len) in vecs {
                    let n = len.min(data.len() - at);
                    p.mem.write_bytes(base, &data[at..at + n])?;
                    at += n;
                }
                Ok(data.len() as i64)
            }
            67 => {
                let file = p.file(a[0])?;
                let data = self.file_read(&file, a[2].min(1 << 20) as usize, Some(a[3]))?;
                p.mem.write_bytes(a[1], &data)?;
                Ok(data.len() as i64)
            }
            68 => {
                let file = p.file(a[0])?;
                let mut data = alloc::vec![0u8; a[2].min(1 << 20) as usize];
                p.mem.read_bytes(a[1], &mut data)?;
                Ok(self.file_write(p, &file, &data, Some(a[3]))? as i64)
            }
            71 => {
                let (out, input) = (p.file(a[0])?, p.file(a[1])?);
                let len = a[3].min(1 << 16) as usize;
                let at = if a[2] != 0 {
                    p.mem.read_u64(a[2])?
                } else {
                    input.borrow().pos
                };
                if !matches!(input.borrow().kind, FileKind::File(_)) {
                    return Err(Errno::EINVAL.into());
                }
                let data = self.file_read(&input, len, Some(at))?;
                if data.is_empty() {
                    return Ok(0);
                }
                let n = self.file_write(p, &out, &data, None)?;
                if a[2] != 0 {
                    p.mem.write_u64(a[2], at + n as u64)?;
                } else {
                    input.borrow_mut().pos = at + n as u64;
                }
                Ok(n as i64)
            }
            72 => self.pselect(p, a),
            73 => self.ppoll(p, a),
            78 => {
                let path = path_arg(p, a[1])?;
                let target = if path == b"/proc/self/exe" {
                    p.exe.clone()
                } else {
                    let ino = self
                        .resolve_at(p, a[0], &path, false)?
                        .ino
                        .ok_or(Errno::ENOENT)?;
                    match &self.fs.inode(ino)?.kind {
                        Kind::Symlink(t) => t.clone(),
                        _ => return Err(Errno::EINVAL.into()),
                    }
                };
                let n = target.len().min(a[3] as usize);
                p.mem.write_bytes(a[2], &target[..n])?;
                Ok(n as i64)
            }
            79 => {
                let st = self.stat_at(p, a[0], a[1], a[3])?;
                p.mem.write_bytes(a[2], &st.bytes())?;
                Ok(0)
            }
            80 => {
                let st = self.stat_fd(p, a[0])?;
                p.mem.write_bytes(a[1], &st.bytes())?;
                Ok(0)
            }
            88 => self.utimens(p, a),
            93 | 94 => {
                self.exit(p, ((a[0] & 0xff) as i32) << 8);
                Err(E::Exited)
            }
            // set_tid_address, gettid, getpid
            96 | 178 | 172 => Ok(i64::from(p.pid)),
            // futex: with one thread, a wait would never end.
            98 => match a[1] & 0x7f {
                0 | 9 => Err(Errno::EAGAIN.into()),
                _ => Ok(0),
            },
            // set_robust_list, setitimer, sched_yield, sigaltstack, prctl,
            // setpriority, getpriority, riscv_flush_icache
            99 | 103 | 124 | 132 | 167 | 140 | 141 | 259 => Ok(0),
            101 => {
                let dur = timespec(p, a[0])?;
                self.sleep_until(p, self.time_ns.saturating_add(dur))
            }
            115 => {
                let t = timespec(p, a[2])?;
                let until = if a[1] & 1 != 0 {
                    // Absolute: on the wall clock (0) or the monotonic clock.
                    if a[0] == 0 {
                        t.saturating_sub(self.realtime_base)
                    } else {
                        t
                    }
                } else {
                    self.time_ns.saturating_add(t)
                };
                self.sleep_until(p, until)
            }
            113 => {
                let t = match a[0] {
                    0 | 5 | 8 | 11 => self.now(),
                    _ => self.time_ns,
                };
                write_timespec(p, a[1], t)?;
                Ok(0)
            }
            114 => {
                if a[1] != 0 {
                    write_timespec(p, a[1], NS_PER_INSN)?;
                }
                Ok(0)
            }
            123 => {
                // sched_getaffinity: one processor.
                let len = (a[1] as usize).min(8);
                let mask = 1u64.to_le_bytes();
                p.mem.write_bytes(a[2], &mask[..len])?;
                Ok(len as i64)
            }
            129 => {
                self.send_signal(p, a[0] as i64, a[1] as u32)?;
                Ok(0)
            }
            130 => {
                self.send_signal(p, i64::from(a[0] as u32), a[1] as u32)?;
                Ok(0)
            }
            131 => {
                self.send_signal(p, i64::from(a[1] as u32), a[2] as u32)?;
                Ok(0)
            }
            133 => {
                if p.suspend_mask.is_none() {
                    let mask = p.mem.read_u64(a[0])? & !UNMASKABLE;
                    p.suspend_mask = Some(p.sigmask);
                    p.sigmask = mask;
                }
                Err(E::Block)
            }
            134 => {
                let sig = a[0] as usize;
                if !(1..=64).contains(&sig) {
                    return Err(Errno::EINVAL.into());
                }
                let old = p.actions[sig - 1];
                if a[1] != 0 {
                    if sig as u32 == SIGKILL || sig as u32 == SIGSTOP {
                        return Err(Errno::EINVAL.into());
                    }
                    p.actions[sig - 1] = SigAction {
                        handler: p.mem.read_u64(a[1])?,
                        flags: p.mem.read_u64(a[1] + 8)?,
                        mask: p.mem.read_u64(a[1] + 16)? & !UNMASKABLE,
                    };
                }
                if a[2] != 0 {
                    p.mem.write_u64(a[2], old.handler)?;
                    p.mem.write_u64(a[2] + 8, old.flags)?;
                    p.mem.write_u64(a[2] + 16, old.mask)?;
                }
                Ok(0)
            }
            135 => {
                let old = p.sigmask;
                if a[1] != 0 {
                    let set = p.mem.read_u64(a[1])?;
                    p.sigmask = match a[0] {
                        0 => old | set,
                        1 => old & !set,
                        2 => set,
                        _ => return Err(Errno::EINVAL.into()),
                    } & !UNMASKABLE;
                }
                if a[2] != 0 {
                    p.mem.write_u64(a[2], old)?;
                }
                Ok(0)
            }
            136 => {
                p.mem.write_u64(a[0], p.pending & p.sigmask)?;
                Ok(0)
            }
            137 => {
                let set = p.mem.read_u64(a[0])?;
                let ready = p.pending & set;
                if ready != 0 {
                    let sig = ready.trailing_zeros() + 1;
                    p.pending &= !(1 << (sig - 1));
                    if a[1] != 0 {
                        let mut info = [0u8; 128];
                        info[..4].copy_from_slice(&sig.to_le_bytes());
                        p.mem.write_bytes(a[1], &info)?;
                    }
                    return Ok(i64::from(sig));
                }
                if a[2] == 0 {
                    return Err(E::Block);
                }
                let dur = timespec(p, a[2])?;
                let deadline = *p.deadline.get_or_insert(self.time_ns.saturating_add(dur));
                if self.time_ns >= deadline {
                    Err(Errno::EAGAIN.into())
                } else {
                    Err(E::Block)
                }
            }
            139 => {
                let (cpu, mask) = p.saved.pop().ok_or(Errno::EINVAL)?;
                p.cpu = cpu;
                p.sigmask = mask;
                Err(E::NoReturn)
            }
            // setregid, setgid, setreuid, setuid, setresuid, setresgid,
            // setfsuid, setfsgid, setgroups
            143..=152 | 159 => Ok(0),
            153 => {
                let ticks = self.time_ns / 10_000_000;
                if a[0] != 0 {
                    let mut b = [0u8; 32];
                    b[..8].copy_from_slice(&ticks.to_le_bytes());
                    p.mem.write_bytes(a[0], &b)?;
                }
                Ok(ticks as i64)
            }
            154 => {
                let pid = if a[0] == 0 { p.pid } else { a[0] as u32 };
                let pgid = if a[1] == 0 { pid } else { a[1] as u32 };
                if pid == p.pid {
                    p.pgid = pgid;
                } else {
                    self.procs.get_mut(&pid).ok_or(Errno::ESRCH)?.pgid = pgid;
                }
                Ok(0)
            }
            155 => {
                if a[0] == 0 || a[0] as u32 == p.pid {
                    Ok(i64::from(p.pgid))
                } else {
                    Ok(i64::from(
                        self.procs.get(&(a[0] as u32)).ok_or(Errno::ESRCH)?.pgid,
                    ))
                }
            }
            // getsid
            156 => Ok(1),
            157 => {
                p.pgid = p.pid;
                Ok(i64::from(p.pid))
            }
            // getgroups: none
            158 => Ok(0),
            160 => {
                let mut b = [0u8; 390];
                let fields: [&[u8]; 5] = [
                    b"Linux",
                    b"sandbox",
                    b"6.6.0-agentexes",
                    b"#1 agentexes sandbox",
                    b"riscv64",
                ];
                for (i, f) in fields.iter().enumerate() {
                    b[i * 65..i * 65 + f.len()].copy_from_slice(f);
                }
                p.mem.write_bytes(a[0], &b)?;
                Ok(0)
            }
            163 => {
                self.write_rlimit(p, a[0], a[1])?;
                Ok(0)
            }
            // setrlimit
            164 => Ok(0),
            165 => {
                let mut b = [0u8; 144];
                b[..8].copy_from_slice(&(self.time_ns / 1_000_000_000).to_le_bytes());
                b[8..16].copy_from_slice(&(self.time_ns % 1_000_000_000 / 1000).to_le_bytes());
                p.mem.write_bytes(a[1], &b)?;
                Ok(0)
            }
            166 => {
                let old = p.umask;
                p.umask = a[0] as u32 & 0o777;
                Ok(i64::from(old))
            }
            169 => {
                if a[0] != 0 {
                    let now = self.now();
                    p.mem.write_u64(a[0], now / 1_000_000_000)?;
                    p.mem.write_u64(a[0] + 8, now % 1_000_000_000 / 1000)?;
                }
                Ok(0)
            }
            173 => Ok(i64::from(p.ppid)),
            // getuid, geteuid, getgid, getegid: root
            174..=177 => Ok(0),
            179 => {
                let mut b = [0u8; 112];
                let total = self.limits.memory_pages as u64 * 4096;
                let free = total.saturating_sub(self.budget.used() as u64 * 4096);
                b[..8].copy_from_slice(&(self.time_ns / 1_000_000_000).to_le_bytes());
                b[32..40].copy_from_slice(&total.to_le_bytes());
                b[40..48].copy_from_slice(&free.to_le_bytes());
                b[80..82].copy_from_slice(&(self.procs.len() as u16 + 1).to_le_bytes());
                b[104..108].copy_from_slice(&1u32.to_le_bytes());
                p.mem.write_bytes(a[0], &b)?;
                Ok(0)
            }
            // socket and its relatives: there is no network.
            198..=212 => Err(Errno::EAFNOSUPPORT.into()),
            214 => Ok(self.brk(p, a[0])),
            215 => {
                p.mem.unmap(a[0], a[1]);
                Ok(0)
            }
            // mremap: the caller falls back to a new mapping.
            216 => Err(Errno::ENOMEM.into()),
            220 => self.clone(p, a),
            221 => self.execve(p, a),
            222 => self.mmap(p, a),
            260 => self.wait4(p, a),
            261 => {
                if a[0] != 0 && a[0] as u32 != p.pid {
                    return Err(Errno::ESRCH.into());
                }
                if a[3] != 0 {
                    self.write_rlimit(p, a[1], a[3])?;
                }
                Ok(0)
            }
            276 => {
                let old = path_arg(p, a[1])?;
                let new = path_arg(p, a[3])?;
                let from = self.resolve_at(p, a[0], &old, false)?;
                let to = self.resolve_at(p, a[2], &new, false)?;
                let ino = from.ino.ok_or(Errno::ENOENT)?;
                if from.link || to.link {
                    return Err(Errno::ENOTDIR.into());
                }
                if from.name.is_empty()
                    || to.name.is_empty()
                    || ends_in_dots(&old)
                    || ends_in_dots(&new)
                {
                    return Err(Errno::EINVAL.into());
                }
                if a[4] & 1 != 0 && to.ino.is_some() {
                    return Err(Errno::EEXIST.into());
                }
                let mut prefix = from.path.clone();
                prefix.push(b'/');
                if self.fs.inode(ino)?.is_dir() && to.path.starts_with(&prefix) {
                    return Err(Errno::EINVAL.into());
                }
                self.fs
                    .rename(from.parent, &from.name, to.parent, &to.name, self.now())?;
                Ok(0)
            }
            278 => {
                let len = a[1].min(1 << 16) as usize;
                let bytes = self.random_bytes(len);
                p.mem.write_bytes(a[0], &bytes)?;
                Ok(len as i64)
            }
            291 => {
                let st = self.stat_at(p, a[0], a[1], a[2])?;
                p.mem.write_bytes(a[4], &st.statx())?;
                Ok(0)
            }
            436 => {
                let last = (a[1] as usize).min(p.fds.len().saturating_sub(1));
                for fd in a[0] as usize..=last {
                    if let Some(entry) = p.fds.get_mut(fd).and_then(Option::take) {
                        self.release(entry.file);
                    }
                }
                Ok(0)
            }
            _ => {
                self.unknown.insert(nr);
                Err(Errno::ENOSYS.into())
            }
        }
    }

    fn random_bytes(&mut self, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len + 8);
        while out.len() < len {
            out.extend_from_slice(&self.random().to_le_bytes());
        }
        out.truncate(len);
        out
    }

    fn sleep_until(&mut self, p: &mut Process, until: u64) -> R {
        let deadline = *p.deadline.get_or_insert(until);
        if self.time_ns >= deadline {
            Ok(0)
        } else {
            Err(E::Block)
        }
    }

    fn write_rlimit(&mut self, p: &mut Process, resource: u64, addr: u64) -> Result<(), E> {
        let (cur, max) = match resource {
            3 => (STACK_SIZE, u64::MAX),
            7 => (crate::kernel::MAX_FDS as u64, crate::kernel::MAX_FDS as u64),
            _ => (u64::MAX, u64::MAX),
        };
        p.mem.write_u64(addr, cur)?;
        p.mem.write_u64(addr + 8, max)?;
        Ok(())
    }

    /// The directory a path relative to `dirfd` starts from.
    fn resolve_at(
        &self,
        p: &Process,
        dirfd: u64,
        path: &[u8],
        follow: bool,
    ) -> Result<Resolved, E> {
        if path.starts_with(b"/") || dirfd as i32 == AT_FDCWD {
            return Ok(self.fs.resolve(&p.cwd, path, follow)?);
        }
        let file = p.file(dirfd)?;
        let file = file.borrow();
        if !matches!(file.kind, FileKind::Dir(_)) {
            return Err(Errno::ENOTDIR.into());
        }
        Ok(self.fs.resolve(&file.path, path, follow)?)
    }

    fn fd_inode(&self, p: &Process, fd: u64) -> Result<Ino, E> {
        match p.file(fd)?.borrow().kind {
            FileKind::File(ino) | FileKind::Dir(ino) => Ok(ino),
            _ => Err(Errno::EINVAL.into()),
        }
    }

    fn writable_file(&self, p: &Process, fd: u64) -> Result<Ino, E> {
        let file = p.file(fd)?;
        let file = file.borrow();
        match file.kind {
            FileKind::File(ino) if file.flags & O_ACCMODE != 0 => Ok(ino),
            _ => Err(Errno::EINVAL.into()),
        }
    }

    fn chmod(&mut self, ino: Ino, mode: u64) -> R {
        let now = self.now();
        let node = self.fs.inode_mut(ino)?;
        node.mode = mode as u32 & 0o7777;
        node.ctime = now;
        Ok(0)
    }

    fn chown(&mut self, ino: Ino, uid: u64, gid: u64) -> R {
        let node = self.fs.inode_mut(ino)?;
        if uid as u32 != u32::MAX {
            node.uid = uid as u32;
        }
        if gid as u32 != u32::MAX {
            node.gid = gid as u32;
        }
        Ok(0)
    }

    fn stat_inode(&self, ino: Ino) -> Result<Stat, E> {
        let node = self.fs.inode(ino)?;
        let rdev = match node.kind {
            Kind::Dev(d) => dev_number(d),
            _ => 0,
        };
        Ok(Stat {
            ino,
            mode: node.type_bits() | node.mode,
            nlink: node.nlink,
            uid: node.uid,
            gid: node.gid,
            rdev,
            size: node.size(),
            mtime: node.mtime,
            ctime: node.ctime,
        })
    }

    fn stat_fd(&self, p: &Process, fd: u64) -> Result<Stat, E> {
        let file = p.file(fd)?;
        let file = file.borrow();
        let special = |mode, rdev, ino| Stat {
            ino,
            mode,
            nlink: 1,
            uid: 0,
            gid: 0,
            rdev,
            size: 0,
            mtime: self.now(),
            ctime: self.now(),
        };
        match &file.kind {
            FileKind::File(ino) | FileKind::Dir(ino) => self.stat_inode(*ino),
            FileKind::Dev(d) => Ok(special(0o020_666, dev_number(*d), dev_number(*d))),
            FileKind::PipeRead(pipe) | FileKind::PipeWrite(pipe) => {
                Ok(special(0o010_600, 0, pipe.borrow().ino))
            }
            FileKind::Capture(which) => Ok(special(
                0o010_600,
                0,
                crate::kernel::PIPE_INO - u64::from(*which),
            )),
        }
    }

    fn stat_at(&self, p: &mut Process, dirfd: u64, path: u64, flags: u64) -> Result<Stat, E> {
        let path = path_arg(p, path)?;
        if path.is_empty() && flags & AT_EMPTY_PATH != 0 {
            return self.stat_fd(p, dirfd);
        }
        if let Some(fd) = fd_alias(&path) {
            return self.stat_fd(p, fd);
        }
        let r = self.resolve_at(p, dirfd, &path, flags & AT_SYMLINK_NOFOLLOW == 0)?;
        self.stat_inode(r.ino.ok_or(Errno::ENOENT)?)
    }

    fn utimens(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let ino = if a[1] == 0 {
            self.fd_inode(p, a[0])?
        } else {
            let path = path_arg(p, a[1])?;
            let follow = a[3] & AT_SYMLINK_NOFOLLOW == 0;
            self.resolve_at(p, a[0], &path, follow)?
                .ino
                .ok_or(Errno::ENOENT)?
        };
        let now = self.now();
        let mut mtime = Some(now);
        if a[2] != 0 {
            let sec = p.mem.read_u64(a[2] + 16)?;
            let nsec = p.mem.read_u64(a[2] + 24)?;
            mtime = match nsec {
                0x3fff_ffff => Some(now),
                0x3fff_fffe => None,
                _ => Some(sec.saturating_mul(1_000_000_000).saturating_add(nsec)),
            };
        }
        let node = self.fs.inode_mut(ino)?;
        if let Some(t) = mtime {
            node.mtime = t;
        }
        node.ctime = now;
        Ok(0)
    }

    fn openat(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let path = path_arg(p, a[1])?;
        let flags = a[2] as u32;
        let cloexec = flags & O_CLOEXEC != 0;
        if let Some(fd) = fd_alias(&path) {
            return Ok(p.add_fd(p.file(fd)?, cloexec, 0)?);
        }
        let exclusive = flags & (O_CREAT | O_EXCL) == (O_CREAT | O_EXCL);
        let r = self.resolve_at(p, a[0], &path, flags & O_NOFOLLOW == 0 && !exclusive)?;
        let writes = flags & O_ACCMODE != 0;
        let now = self.now();
        let ino = match r.ino {
            None => {
                if flags & O_CREAT == 0 || path.ends_with(b"/") {
                    return Err(Errno::ENOENT.into());
                }
                let mode = a[3] as u32 & !p.umask;
                self.fs
                    .create(r.parent, &r.name, Kind::File(Vec::new()), mode, now)?
            }
            Some(_) if exclusive => return Err(Errno::EEXIST.into()),
            Some(ino) => ino,
        };
        let kind = match &self.fs.inode(ino)?.kind {
            Kind::Symlink(_) => return Err(Errno::ELOOP.into()),
            Kind::Dir(_) => {
                if writes || flags & O_CREAT != 0 {
                    return Err(Errno::EISDIR.into());
                }
                FileKind::Dir(ino)
            }
            Kind::Dev(d) => FileKind::Dev(*d),
            Kind::File(_) => {
                if flags & O_DIRECTORY != 0 {
                    return Err(Errno::ENOTDIR.into());
                }
                FileKind::File(ino)
            }
        };
        if writes && flags & O_TRUNC != 0 && matches!(kind, FileKind::File(_)) {
            self.fs.truncate(ino, 0, now)?;
        }
        let tracked = matches!(kind, FileKind::File(_) | FileKind::Dir(_));
        let status = flags & (O_ACCMODE | O_APPEND | O_NONBLOCK);
        let fd = p.add_fd(new_file(kind, status, r.path), cloexec, 0)?;
        if tracked {
            self.fs.open(ino);
        }
        Ok(fd)
    }

    fn fcntl(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let file = p.file(a[0])?;
        let fd = a[0] as usize;
        match a[1] {
            0 => Ok(p.add_fd(file, false, a[2] as usize)?),
            1030 => Ok(p.add_fd(file, true, a[2] as usize)?),
            1 => Ok(i64::from(p.fds[fd].as_ref().is_some_and(|e| e.cloexec))),
            2 => {
                if let Some(e) = &mut p.fds[fd] {
                    e.cloexec = a[2] & 1 != 0;
                }
                Ok(0)
            }
            3 => Ok(i64::from(file.borrow().flags)),
            4 => {
                let keep = O_APPEND | O_NONBLOCK;
                let mut file = file.borrow_mut();
                file.flags = (file.flags & !keep) | (a[2] as u32 & keep);
                Ok(0)
            }
            // Locks: one sandbox, no contention.
            5..=7 | 36..=38 => Ok(0),
            _ => Err(Errno::EINVAL.into()),
        }
    }

    fn ioctl(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let file = p.file(a[0])?;
        match a[1] {
            // FIONREAD
            0x541b => {
                let n = match &file.borrow().kind {
                    FileKind::PipeRead(pipe) => pipe.borrow().buf.len() as u64,
                    FileKind::File(ino) => self
                        .fs
                        .inode(*ino)?
                        .size()
                        .saturating_sub(file.borrow().pos),
                    _ => 0,
                };
                p.mem.write_u32(a[2], n.min(u64::from(u32::MAX)) as u32)?;
                Ok(0)
            }
            // FIONCLEX, FIOCLEX
            0x5450 | 0x5451 => {
                if let Some(e) = &mut p.fds[a[0] as usize] {
                    e.cloexec = a[1] == 0x5451;
                }
                Ok(0)
            }
            _ => Err(Errno::ENOTTY.into()),
        }
    }

    fn getdents(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let file = p.file(a[0])?;
        let mut file = file.borrow_mut();
        let FileKind::Dir(dir) = file.kind else {
            return Err(Errno::ENOTDIR.into());
        };
        let cap = a[2].min(1 << 16) as usize;
        let mut out: Vec<u8> = Vec::new();
        let mut emit = |name: &[u8], ino: Ino, kind: u8| -> bool {
            let len = (19 + name.len() + 1 + 7) & !7;
            if out.len() + len > cap {
                return false;
            }
            let start = out.len();
            out.extend_from_slice(&ino.to_le_bytes());
            out.extend_from_slice(&((start + len) as u64).to_le_bytes());
            out.extend_from_slice(&(len as u16).to_le_bytes());
            out.push(kind);
            out.extend_from_slice(name);
            out.resize(start + len, 0);
            true
        };
        let mut full = false;
        while file.dir_dots < 2 && !full {
            let name: &[u8] = if file.dir_dots == 0 { b"." } else { b".." };
            if emit(name, dir, 4) {
                file.dir_dots += 1;
            } else {
                full = true;
            }
        }
        if !full && let Ok(entries) = self.fs.entries(dir) {
            let from = match file.dir_last.clone() {
                Some(last) => Bound::Excluded(last),
                None => Bound::Unbounded,
            };
            for (name, &child) in entries.range((from, Bound::Unbounded)) {
                let kind = match self.fs.inode(child).map(|n| &n.kind) {
                    Ok(Kind::Dir(_)) => 4,
                    Ok(Kind::Symlink(_)) => 10,
                    Ok(Kind::Dev(_)) => 2,
                    _ => 8,
                };
                if !emit(name, child, kind) {
                    full = true;
                    break;
                }
                file.dir_last = Some(name.clone());
            }
        }
        if out.is_empty() && full {
            return Err(Errno::EINVAL.into());
        }
        p.mem.write_bytes(a[1], &out)?;
        Ok(out.len() as i64)
    }

    /// Reads up to `len` bytes; at `at`, or at the file's position.
    fn file_read(&mut self, file: &FileRef, len: usize, at: Option<u64>) -> Result<Vec<u8>, E> {
        let mut f = file.borrow_mut();
        if f.flags & O_ACCMODE == O_WRONLY {
            return Err(Errno::EBADF.into());
        }
        let nonblock = f.flags & O_NONBLOCK != 0;
        match &f.kind {
            FileKind::File(ino) => {
                let data = self.fs.read_at(*ino, at.unwrap_or(f.pos), len)?.to_vec();
                if at.is_none() {
                    f.pos += data.len() as u64;
                }
                Ok(data)
            }
            FileKind::Dir(_) => Err(Errno::EISDIR.into()),
            FileKind::Dev(Dev::Null) => Ok(Vec::new()),
            FileKind::Dev(Dev::Zero | Dev::Full) => Ok(alloc::vec![0; len]),
            FileKind::Dev(Dev::Random) => Ok(self.random_bytes(len)),
            FileKind::PipeRead(pipe) => {
                if at.is_some() {
                    return Err(Errno::ESPIPE.into());
                }
                let mut pipe = pipe.borrow_mut();
                if pipe.buf.is_empty() && len != 0 {
                    return if pipe.writers == 0 {
                        Ok(Vec::new())
                    } else if nonblock {
                        Err(Errno::EAGAIN.into())
                    } else {
                        Err(E::Block)
                    };
                }
                let n = len.min(pipe.buf.len());
                Ok(pipe.buf.drain(..n).collect())
            }
            FileKind::PipeWrite(_) | FileKind::Capture(_) => Err(Errno::EBADF.into()),
        }
    }

    /// Writes `data`; at `at`, or at the file's position.
    fn file_write(
        &mut self,
        p: &mut Process,
        file: &FileRef,
        data: &[u8],
        at: Option<u64>,
    ) -> Result<usize, E> {
        let mut f = file.borrow_mut();
        let nonblock = f.flags & O_NONBLOCK != 0;
        match &f.kind {
            FileKind::File(ino) => {
                if f.flags & O_ACCMODE == 0 {
                    return Err(Errno::EBADF.into());
                }
                let ino = *ino;
                let pos = match at {
                    Some(at) => at,
                    None if f.flags & O_APPEND != 0 => self.fs.inode(ino)?.size(),
                    None => f.pos,
                };
                let n = self.fs.write_at(ino, pos, data, self.now())?;
                if at.is_none() {
                    f.pos = pos + n as u64;
                }
                Ok(n)
            }
            FileKind::Dir(_) | FileKind::PipeRead(_) => Err(Errno::EBADF.into()),
            FileKind::Dev(Dev::Full) => Err(Errno::ENOSPC.into()),
            FileKind::Dev(_) => Ok(data.len()),
            FileKind::Capture(which) => {
                let buf = if *which == 1 {
                    &mut self.stdout
                } else {
                    &mut self.stderr
                };
                let room = self.limits.output_bytes.saturating_sub(buf.len());
                if data.len() > room {
                    self.truncated = true;
                }
                buf.extend_from_slice(&data[..data.len().min(room)]);
                Ok(data.len())
            }
            FileKind::PipeWrite(pipe) => {
                let mut pipe = pipe.borrow_mut();
                if pipe.readers == 0 {
                    p.pending |= 1 << (SIGPIPE - 1);
                    return Err(Errno::EPIPE.into());
                }
                let room = PIPE_CAP.saturating_sub(pipe.buf.len());
                // A write of up to 4096 bytes is all or nothing.
                if room == 0 || (data.len() <= 4096 && room < data.len()) {
                    return if nonblock {
                        Err(Errno::EAGAIN.into())
                    } else {
                        Err(E::Block)
                    };
                }
                let n = data.len().min(room);
                pipe.buf.extend(&data[..n]);
                Ok(n)
            }
        }
    }

    /// What `poll` would report for `file`.
    fn readiness(file: &FileRef) -> u16 {
        match &file.borrow().kind {
            FileKind::PipeRead(pipe) => {
                let pipe = pipe.borrow();
                let mut r = 0;
                if !pipe.buf.is_empty() {
                    r |= POLLIN;
                }
                if pipe.writers == 0 {
                    r |= POLLHUP;
                }
                r
            }
            FileKind::PipeWrite(pipe) => {
                let pipe = pipe.borrow();
                let mut r = 0;
                if pipe.buf.len() < PIPE_CAP {
                    r |= POLLOUT;
                }
                if pipe.readers == 0 {
                    r |= POLLERR;
                }
                r
            }
            _ => POLLIN | POLLOUT,
        }
    }

    /// Blocks until the timeout at `ts` (null: for ever) has passed.
    fn wait_timeout(&mut self, p: &mut Process, ts: u64) -> R {
        if ts == 0 {
            return Err(E::Block);
        }
        let dur = timespec(p, ts)?;
        let deadline = *p.deadline.get_or_insert(self.time_ns.saturating_add(dur));
        if self.time_ns >= deadline {
            Ok(0)
        } else {
            Err(E::Block)
        }
    }

    fn ppoll(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let n = a[1].min(1024);
        let mut ready = 0;
        for i in 0..n {
            let at = a[0] + i * 8;
            let fd = p.mem.read_u32(at)? as i32;
            let events = u16::from_le_bytes(p.mem.read(at + 4)?);
            let revents = if fd < 0 {
                0
            } else {
                match p.file(fd as u64) {
                    Ok(file) => Self::readiness(&file) & (events | POLLERR | POLLHUP),
                    Err(_) => POLLNVAL,
                }
            };
            p.mem.write(at + 6, revents.to_le_bytes())?;
            ready += i64::from(revents != 0);
        }
        if ready > 0 {
            Ok(ready)
        } else {
            self.wait_timeout(p, a[2])
        }
    }

    fn pselect(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let nfds = a[0].min(1024) as usize;
        let bytes = nfds.div_ceil(8);
        let mut sets = [
            alloc::vec![0u8; bytes],
            alloc::vec![0u8; bytes],
            alloc::vec![0u8; bytes],
        ];
        let mut out = sets.clone();
        let masks = [POLLIN | POLLHUP, POLLOUT | POLLERR, 0];
        let mut ready = 0;
        for (i, set) in sets.iter_mut().enumerate() {
            if a[i + 1] == 0 {
                continue;
            }
            p.mem.read_bytes(a[i + 1], set)?;
            for fd in 0..nfds {
                if set[fd / 8] & (1 << (fd % 8)) == 0 {
                    continue;
                }
                let file = p.file(fd as u64)?;
                if Self::readiness(&file) & masks[i] != 0 {
                    out[i][fd / 8] |= 1 << (fd % 8);
                    ready += 1;
                }
            }
        }
        if ready == 0 {
            self.wait_timeout(p, a[4])?;
        }
        for (i, set) in out.iter().enumerate() {
            if a[i + 1] != 0 {
                p.mem.write_bytes(a[i + 1], set)?;
            }
        }
        Ok(ready)
    }

    fn brk(&mut self, p: &mut Process, addr: u64) -> i64 {
        if addr < p.brk_start || addr > MMAP_BASE {
            return p.brk as i64;
        }
        let (old_end, new_end) = (page_up(p.brk), page_up(addr));
        if new_end > old_end {
            // The heap must not grow into another mapping.
            let free = p.mem.find_free(new_end - old_end, old_end, new_end) == Some(old_end);
            if !free || p.mem.map(old_end, new_end - old_end).is_err() {
                return p.brk as i64;
            }
        } else if new_end < old_end {
            p.mem.unmap(new_end, old_end - new_end);
        }
        p.brk = addr;
        addr as i64
    }

    fn mmap(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let [addr, len, _prot, flags, fd, off] = a;
        if len == 0 || len > MMAP_END {
            return Err(Errno::EINVAL.into());
        }
        let len = page_up(len);
        let fixed = flags & 0x10 != 0;
        let start = if fixed {
            if addr & 0xfff != 0 {
                return Err(Errno::EINVAL.into());
            }
            addr
        } else {
            p.mem
                .find_free(len, MMAP_BASE, MMAP_END)
                .ok_or(Errno::ENOMEM)?
        };
        if flags & 0x20 != 0 {
            p.mem.map(start, len).map_err(|_| Errno::ENOMEM)?;
            return Ok(start as i64);
        }
        let file = p.file(fd)?;
        let FileKind::File(ino) = file.borrow().kind else {
            return Err(Errno::EACCES.into());
        };
        let data = self.fs.read_at(ino, off, len as usize)?;
        p.mem.map(start, len).map_err(|_| Errno::ENOMEM)?;
        if p.mem.write_bytes(start, data).is_err() {
            p.mem.unmap(start, len);
            return Err(Errno::ENOMEM.into());
        }
        Ok(start as i64)
    }

    fn clone(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let [flags, stack, parent_tid, _tls, child_tid, _] = a;
        // CLONE_THREAD: there are no threads.
        if flags & 0x1_0000 != 0 || self.procs.len() + 1 >= self.limits.processes {
            return Err(Errno::EAGAIN.into());
        }
        let pid = self.next_pid;
        self.next_pid += 1;
        let mut cpu = p.cpu.clone();
        cpu.x[10] = 0;
        cpu.pc = cpu.pc.wrapping_add(4);
        if stack != 0 {
            cpu.x[2] = stack;
        }
        let mut child = Process {
            pid,
            ppid: p.pid,
            pgid: p.pgid,
            cpu,
            mem: p.mem.clone(),
            fds: p.fds.clone(),
            cwd: p.cwd.clone(),
            umask: p.umask,
            exe: p.exe.clone(),
            state: State::Running,
            deadline: None,
            actions: p.actions,
            sigmask: p.sigmask,
            pending: 0,
            saved: Vec::new(),
            suspend_mask: None,
            brk_start: p.brk_start,
            brk: p.brk,
            host: None,
        };
        // CLONE_CHILD_SETTID, CLONE_PARENT_SETTID
        if flags & 0x0100_0000 != 0 {
            child.mem.write_u32(child_tid, pid)?;
        }
        if flags & 0x0010_0000 != 0 {
            p.mem.write_u32(parent_tid, pid)?;
        }
        self.procs.insert(pid, child);
        Ok(i64::from(pid))
    }

    fn execve(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let path = path_arg(p, a[0])?;
        let mut strings = |mut addr: u64| -> Result<Vec<Vec<u8>>, E> {
            let mut out = Vec::new();
            let mut total = 0;
            while addr != 0 {
                let ptr = p.mem.read_u64(addr)?;
                if ptr == 0 {
                    break;
                }
                let s = p
                    .mem
                    .read_cstr(ptr, crate::elf::ARG_MAX)?
                    .ok_or(Errno::E2BIG)?;
                total += s.len() + 1;
                if total > crate::elf::ARG_MAX {
                    return Err(Errno::E2BIG.into());
                }
                out.push(s);
                addr += 8;
            }
            Ok(out)
        };
        let argv = strings(a[1])?;
        let envp = strings(a[2])?;
        let cwd = p.cwd.clone();
        let (image, exe, host) = match self.load_program(&cwd, &path, argv, &envp)? {
            Program::Image(image, exe) => (*image, exe, None),
            Program::Host { name, argv } => (
                self.empty_image(),
                Vec::new(),
                Some(self.host_state(name, argv)),
            ),
        };
        for slot in &mut p.fds {
            if slot.as_ref().is_some_and(|e| e.cloexec)
                && let Some(entry) = slot.take()
            {
                self.release(entry.file);
            }
        }
        for action in &mut p.actions {
            if action.handler > 1 {
                *action = SigAction::default();
            }
        }
        p.saved.clear();
        p.suspend_mask = None;
        p.mem = image.mem;
        p.cpu = image.cpu;
        p.brk_start = image.brk;
        p.brk = image.brk;
        p.exe = exe;
        p.host = host;
        Err(E::NoReturn)
    }

    /// One turn of a process that is a host command. Returns whether
    /// anything happened.
    pub(crate) fn host_turn(&mut self, p: &mut Process) -> bool {
        let mut progress = false;
        match p.host.take() {
            None => {}
            Some(HostState::Stdin {
                name,
                argv,
                read,
                mut buf,
            }) => {
                while read && buf.len() < HOST_STDIN_MAX {
                    // Only the end of the input ends it. A descriptor that
                    // does not block has no more yet, which is waited for
                    // as on one that blocks; and an input that cannot be
                    // read is no input that ended: the command fails, as a
                    // program whose `read` failed, and is given none of it.
                    let got = match p.file(0) {
                        Ok(file) => self.file_read(&file, 1 << 16, None),
                        Err(e) => Err(e.into()),
                    };
                    match got {
                        Ok(data) if data.is_empty() => break,
                        Ok(data) => {
                            buf.extend_from_slice(&data);
                            progress = true;
                        }
                        Err(E::Block | E::Errno(Errno::EAGAIN)) => {
                            p.host = Some(HostState::Stdin {
                                name,
                                argv,
                                read,
                                buf,
                            });
                            return progress;
                        }
                        Err(_) => {
                            p.host = Some(HostState::Writing {
                                out: alloc::collections::VecDeque::new(),
                                err: b"read error\n".iter().copied().collect(),
                                code: 1,
                            });
                            return true;
                        }
                    }
                }
                self.host_queue.push_back(HostCall {
                    id: p.pid,
                    name,
                    argv,
                    cwd: alloc::string::String::from_utf8_lossy(&p.cwd).into_owned(),
                    stdin: buf,
                });
                p.host = Some(HostState::Calling);
                progress = true;
            }
            Some(HostState::Calling) => p.host = Some(HostState::Calling),
            Some(HostState::Writing {
                mut out,
                mut err,
                code,
            }) => {
                let mut code = code;
                for fd in [1, 2] {
                    let queue = if fd == 1 { &mut out } else { &mut err };
                    let mut failed = None;
                    while !queue.is_empty() {
                        let chunk: Vec<u8> = queue.iter().take(4096).copied().collect();
                        let wrote = match p.file(fd) {
                            Ok(file) => self.file_write(p, &file, &chunk, None),
                            Err(e) => Err(e.into()),
                        };
                        match wrote {
                            Ok(n) => {
                                queue.drain(..n);
                                progress = true;
                            }
                            // A descriptor that does not block has no room
                            // yet: waited for, as on one that blocks.
                            Err(E::Block | E::Errno(Errno::EAGAIN)) => break,
                            Err(e) => {
                                queue.clear();
                                failed = Some(e);
                            }
                        }
                    }
                    // Output that could not be written is not lost without a
                    // word: the command fails as a program would whose
                    // `write` failed, and says why where it can, which is
                    // for its output and not for the words themselves. A
                    // reader that went away (a closed pipe) is no failure
                    // to report; a descriptor that is closed is one.
                    if let Some(E::Errno(e)) = failed
                        && e != Errno::EPIPE
                    {
                        if fd == 1 {
                            let why: &[u8] = if e == Errno::ENOSPC {
                                b"write error: No space left on device\n"
                            } else {
                                b"write error\n"
                            };
                            err.extend(why.iter().copied());
                        }
                        if code == 0 {
                            code = 1;
                        }
                    }
                }
                if out.is_empty() && err.is_empty() {
                    self.exit(p, (code & 0xff) << 8);
                    return true;
                }
                p.host = Some(HostState::Writing { out, err, code });
            }
        }
        progress
    }

    fn wait4(&mut self, p: &mut Process, a: [u64; 6]) -> R {
        let want = a[0] as i32;
        let mut any = false;
        let mut found = None;
        for q in self.procs.values().filter(|q| q.ppid == p.pid) {
            let matches = match want {
                -1 => true,
                0 => q.pgid == p.pgid,
                w if w < -1 => q.pgid == w.unsigned_abs(),
                w => q.pid == w as u32,
            };
            if !matches {
                continue;
            }
            any = true;
            if let State::Zombie(status) = q.state {
                found = Some((q.pid, status));
                break;
            }
        }
        match found {
            Some((pid, status)) => {
                if a[1] != 0 {
                    p.mem.write_u32(a[1], status as u32)?;
                }
                if a[3] != 0 {
                    p.mem.write_bytes(a[3], &[0; 144])?;
                }
                self.procs.remove(&pid);
                Ok(i64::from(pid))
            }
            None if !any => Err(Errno::ECHILD.into()),
            // WNOHANG
            None if a[2] & 1 != 0 => Ok(0),
            None => Err(E::Block),
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::collections::VecDeque;
    use alloc::string::String;
    use alloc::vec;

    use super::*;
    use crate::fs::Fs;
    use crate::kernel::{Limits, MAX_FDS, PIPE_CAP, Pipe, SigAction, State};

    /// A sandbox with one process, which has memory at 0x10000 (a page)
    /// and no descriptors.
    fn process() -> (Sandbox, Process) {
        let sb = Sandbox::new(Fs::new(1 << 20), Limits::default());
        let image = sb.empty_image();
        let mut p = Process {
            pid: 1,
            ppid: 0,
            pgid: 1,
            cpu: image.cpu,
            mem: image.mem,
            fds: Vec::new(),
            cwd: b"/".to_vec(),
            umask: 0o022,
            exe: Vec::new(),
            state: State::Running,
            deadline: None,
            actions: [SigAction::default(); 64],
            sigmask: 0,
            pending: 0,
            saved: Vec::new(),
            suspend_mask: None,
            brk_start: 0,
            brk: 0,
            host: None,
        };
        p.mem.map(0x10000, 0x1000).expect("map");
        (sb, p)
    }

    fn errno(r: R) -> Option<Errno> {
        match r {
            Err(E::Errno(e)) => Some(e),
            _ => None,
        }
    }

    fn open(p: &Process) -> usize {
        p.fds.iter().flatten().count()
    }

    /// A pipe with one end open each, and its two files.
    fn pipe(flags: u32) -> (Rc<RefCell<Pipe>>, FileRef, FileRef) {
        let pipe = Rc::new(RefCell::new(Pipe {
            buf: VecDeque::new(),
            readers: 1,
            writers: 1,
            ino: 0,
        }));
        let r = new_file(FileKind::PipeRead(pipe.clone()), flags, Vec::new());
        let w = new_file(
            FileKind::PipeWrite(pipe.clone()),
            flags | O_WRONLY,
            Vec::new(),
        );
        (pipe, r, w)
    }

    #[test]
    fn a_pipe_that_cannot_be_made_leaves_no_descriptor() {
        let (mut sb, mut p) = process();
        // One free descriptor: the second end has none.
        for _ in 0..MAX_FDS - 1 {
            let null = new_file(FileKind::Dev(Dev::Null), 0, Vec::new());
            p.add_fd(null, false, 0).expect("add");
        }
        let made = sb.next_pipe;
        assert_eq!(
            errno(sb.dispatch(&mut p, 59, [0x10000, 0, 0, 0, 0, 0])),
            Some(Errno::EMFILE)
        );
        assert_eq!(open(&p), MAX_FDS - 1);
        // Room for both, and nowhere to say them: all of the address, and
        // its second half.
        p.fds[7] = None;
        for addr in [0x20000, 0x10ffc] {
            assert_eq!(
                errno(sb.dispatch(&mut p, 59, [addr, 0, 0, 0, 0, 0])),
                Some(Errno::EFAULT),
                "{addr:#x}"
            );
            assert_eq!(open(&p), MAX_FDS - 2, "{addr:#x}");
            assert!(p.fds[7].is_none() && p.fds[MAX_FDS - 1].is_none());
        }
        // The pipes that were not made have no end left open.
        assert_eq!(sb.next_pipe, made + 3);
        assert!(matches!(
            sb.dispatch(&mut p, 59, [0x10000, 0, 0, 0, 0, 0]),
            Ok(0)
        ));
        assert_eq!(open(&p), MAX_FDS);
        assert_eq!(p.mem.read_u32(0x10000), Ok(7));
        assert_eq!(p.mem.read_u32(0x10004), Ok(MAX_FDS as u32 - 1));
        let file = p.file(7).expect("file");
        let FileKind::PipeRead(made) = &file.borrow().kind else {
            panic!("no pipe");
        };
        assert_eq!((made.borrow().readers, made.borrow().writers), (1, 1));
    }

    #[test]
    fn a_signal_above_the_last_is_refused() {
        let (mut sb, mut p) = process();
        // kill, tkill and tgkill, of the process itself.
        for (nr, a) in [(129, [1, 65, 0]), (130, [1, 65, 0]), (131, [1, 1, 65])] {
            for sig in [65, 66, 128, u64::from(u32::MAX)] {
                let a = a.map(|v| if v == 65 { sig } else { v });
                assert_eq!(
                    errno(sb.dispatch(&mut p, nr, [a[0], a[1], a[2], 0, 0, 0])),
                    Some(Errno::EINVAL),
                    "{nr} {sig}"
                );
            }
        }
        assert_eq!(p.pending, 0);
        // The last signal is one, and 0 asks only whether the process is.
        assert!(matches!(
            sb.dispatch(&mut p, 129, [1, 0, 0, 0, 0, 0]),
            Ok(0)
        ));
        assert_eq!(p.pending, 0);
        assert!(matches!(
            sb.dispatch(&mut p, 129, [1, 64, 0, 0, 0, 0]),
            Ok(0)
        ));
        assert_eq!(p.pending, 1 << 63);
    }

    #[test]
    fn a_host_command_waits_for_input_that_does_not_block() {
        let (mut sb, mut p) = process();
        let (pipe, r, _w) = pipe(O_NONBLOCK);
        p.add_fd(r, false, 0).expect("add");
        p.host = Some(HostState::Stdin {
            name: String::from("count"),
            argv: vec![String::from("count")],
            read: true,
            buf: Vec::new(),
        });
        // What is there is read, and with a writer left it is not all.
        pipe.borrow_mut().buf.extend(b"abc");
        assert!(sb.host_turn(&mut p));
        assert!(!sb.host_turn(&mut p));
        assert!(sb.host_queue.is_empty());
        assert!(matches!(&p.host, Some(HostState::Stdin { buf, .. }) if buf == b"abc"));
        pipe.borrow_mut().buf.extend(b"def");
        assert!(sb.host_turn(&mut p));
        assert!(sb.host_queue.is_empty());
        // The end of the input is the writer gone.
        pipe.borrow_mut().writers = 0;
        assert!(sb.host_turn(&mut p));
        assert!(matches!(p.host, Some(HostState::Calling)));
        let call = sb.host_queue.pop_front().expect("call");
        assert_eq!(
            (call.name.as_str(), &call.stdin[..]),
            ("count", &b"abcdef"[..])
        );
    }

    #[test]
    fn a_host_command_waits_for_room_that_does_not_block() {
        let (mut sb, mut p) = process();
        let (_, r, _) = pipe(0);
        let (pipe, _r, w) = pipe(O_NONBLOCK);
        p.add_fd(r, false, 0).expect("add");
        p.add_fd(w, false, 0).expect("add");
        // A full pipe: nothing of the output is dropped while it is.
        pipe.borrow_mut().buf.extend(vec![0u8; PIPE_CAP]);
        p.host = Some(HostState::Writing {
            out: (0..10_000u32).map(|i| i as u8).collect(),
            err: VecDeque::new(),
            code: 0,
        });
        assert!(!sb.host_turn(&mut p));
        assert!(matches!(
            &p.host,
            Some(HostState::Writing { out, code: 0, .. }) if out.len() == 10_000
        ));
        assert_eq!(p.state, State::Running);
        pipe.borrow_mut().buf.clear();
        assert!(sb.host_turn(&mut p));
        assert_eq!(p.state, State::Zombie(0));
        let wrote: Vec<u8> = pipe.borrow().buf.iter().copied().collect();
        let want: Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
        assert_eq!(wrote, want);
    }
}
