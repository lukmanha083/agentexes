//! The sandbox as a WebAssembly module with a plain C interface, for the
//! JavaScript of a Cloudflare Durable Object (`worker/`).
//!
//! One instance of the module is one sandbox. Bytes go in through an input
//! buffer and come out through an output buffer, both owned by this module:
//! the host asks for the input buffer with [`sb_input`], fills it, and calls
//! a function; a function that returns data leaves it in the output buffer
//! ([`sb_output_ptr`], [`sb_output_len`]). Composite values are sequences of
//! little-endian integers and length-prefixed byte strings.
//!
//! The only unsafe code is the `no_mangle` attribute of the exports.

use std::cell::RefCell;

use sandbox_core::{ExecRequest, ExitStatus, Fs, Limits, Sandbox, Step};

#[derive(Default)]
struct State {
    sandbox: Option<Sandbox>,
    /// The image a sandbox is being moved from ([`sb_rebase_from`]).
    old: Option<Fs>,
    input: Vec<u8>,
    output: Vec<u8>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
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
    fn u32(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8)?.try_into().ok().map(u64::from_le_bytes)
    }
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn string(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?.to_vec()).ok()
    }
    fn strings(&mut self) -> Option<Vec<String>> {
        (0..self.u32()?).map(|_| self.string()).collect()
    }
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
}

/// Sizes the input buffer to `len` bytes and returns its address.
#[unsafe(no_mangle)]
pub extern "C" fn sb_input(len: u32) -> *mut u8 {
    with(|s| {
        s.input.clear();
        s.input.resize(len as usize, 0);
        s.input.as_mut_ptr()
    })
}

/// The address of the output buffer.
#[unsafe(no_mangle)]
pub extern "C" fn sb_output_ptr() -> *const u8 {
    with(|s| s.output.as_ptr())
}

/// The length of the output buffer.
#[unsafe(no_mangle)]
pub extern "C" fn sb_output_len() -> u32 {
    with(|s| s.output.len() as u32)
}

/// Creates the sandbox from the image in the input buffer (the output of
/// `Fs::snapshot`), with at most `fs_bytes` of file content. Returns 0, or -1
/// if the image is not valid.
#[unsafe(no_mangle)]
pub extern "C" fn sb_init(
    memory_pages: u32,
    processes: u32,
    output_bytes: u32,
    fs_bytes: u64,
) -> i32 {
    with(|s| {
        // The sandbox there was goes first: the two need not fit together.
        s.sandbox = None;
        s.old = None;
        let Some(mut fs) = Fs::restore(&s.input) else {
            return -1;
        };
        fs.set_quota(fs_bytes);
        let limits = Limits {
            memory_pages: memory_pages as usize,
            code_pages: sandbox_core::CODE_PAGES,
            processes: processes as usize,
            output_bytes: output_bytes as usize,
        };
        s.sandbox = Some(Sandbox::new(fs, limits));
        s.input = Vec::new();
        0
    })
}

/// Keeps the image in the input buffer as the one the sandbox is moved from
/// by [`sb_rebase`]. Returns 0, or -1 if the image is not valid.
#[unsafe(no_mangle)]
pub extern "C" fn sb_rebase_from() -> i32 {
    with(|s| {
        s.old = Fs::restore(&s.input);
        s.input = Vec::new();
        if s.old.is_some() { 0 } else { -1 }
    })
}

/// Moves the sandbox to the image in the input buffer. The sandbox must hold
/// the image given to [`sb_rebase_from`] with its stored inodes on top; it
/// then holds the new image with the same changes made by path
/// (`Fs::rebase`), of at most `fs_bytes` of file content, and [`sb_changes`]
/// reports all that differs from the new image. Returns the number of paths
/// that were carried over, or a negative Linux error number; after an error
/// the sandbox must be made again with [`sb_init`].
#[unsafe(no_mangle)]
pub extern "C" fn sb_rebase(fs_bytes: u64) -> i64 {
    with(|s| {
        let new = Fs::restore(&s.input);
        s.input = Vec::new();
        let (Some(sb), Some(old), Some(mut new)) = (&mut s.sandbox, s.old.take(), new) else {
            return -22;
        };
        new.set_quota(fs_bytes);
        let changed = std::mem::replace(&mut sb.fs, Fs::new(0));
        match new.rebase(&old, changed) {
            Ok(paths) => {
                sb.fs = new;
                i64::try_from(paths).unwrap_or(i64::MAX)
            }
            Err(e) => -i64::from(e.0),
        }
    })
}

/// Puts back the stored inode `ino` from the input buffer. Returns 0, or -1.
#[unsafe(no_mangle)]
pub extern "C" fn sb_import(ino: u64) -> i32 {
    with(|s| {
        let done = s
            .sandbox
            .as_mut()
            .and_then(|sb| sb.fs.import_inode(ino, &s.input));
        if done.is_some() { 0 } else { -1 }
    })
}

/// Drops the inode `ino`, which the stored state has removed.
#[unsafe(no_mangle)]
pub extern "C" fn sb_forget(ino: u64) {
    with(|s| {
        if let Some(sb) = &mut s.sandbox {
            sb.fs.forget(ino);
        }
    });
}

/// Declares the stored state loaded: [`sb_changes`] reports what changes
/// from now on.
#[unsafe(no_mangle)]
pub extern "C" fn sb_loaded() {
    with(|s| {
        if let Some(sb) = &mut s.sandbox {
            sb.fs.mark_clean();
        }
    });
}

/// Bytes of file content the file system holds, the image's counted in.
#[unsafe(no_mangle)]
pub extern "C" fn sb_fs_used() -> u64 {
    with(|s| s.sandbox.as_ref().map_or(0, |sb| sb.fs.used_bytes()))
}

/// Leaves in the output buffer the content of the file at the absolute path
/// in the input buffer. Returns 0, or a negative Linux error number. For the
/// host, between two commands, like the three functions that follow.
#[unsafe(no_mangle)]
pub extern "C" fn sb_file_read() -> i32 {
    with(|s| {
        s.output.clear();
        let Some(sb) = &s.sandbox else { return -5 };
        if sb.busy() {
            return -11;
        }
        if !s.input.starts_with(b"/") {
            return -22;
        }
        match sb.fs.read_file(&s.input) {
            Ok(data) => {
                s.output.extend_from_slice(data);
                0
            }
            Err(e) => -e.0,
        }
    })
}

/// Leaves in the output buffer what the directory at the absolute path in the
/// input buffer holds, in name order: the number of entries, then for each
/// its name, the type and permission bits of its mode, its size and the time
/// of its last change in nanoseconds. A link is listed as a link. Returns 0,
/// or a negative Linux error number.
#[unsafe(no_mangle)]
pub extern "C" fn sb_file_list() -> i32 {
    with(|s| {
        s.output.clear();
        let Some(sb) = &s.sandbox else { return -5 };
        if sb.busy() {
            return -11;
        }
        if !s.input.starts_with(b"/") {
            return -22;
        }
        let listed = sb.fs.resolve(b"/", &s.input, true).and_then(|r| {
            let entries = sb.fs.entries(r.ino.ok_or(sandbox_core::Errno::ENOENT)?)?;
            let mut out = (entries.len() as u32).to_le_bytes().to_vec();
            for (name, &ino) in entries {
                let node = sb.fs.inode(ino)?;
                put_bytes(&mut out, name);
                out.extend_from_slice(&(node.type_bits() | node.mode).to_le_bytes());
                out.extend_from_slice(&node.size().to_le_bytes());
                out.extend_from_slice(&node.mtime.to_le_bytes());
            }
            Ok(out)
        });
        match listed {
            Ok(out) => {
                s.output = out;
                0
            }
            Err(e) => -e.0,
        }
    })
}

/// Creates or replaces a file, with its missing parent directories: the
/// input buffer holds its absolute path, then its content. `mode` is the
/// permission bits, or `u32::MAX` to keep those of a file that is there
/// (0644 for a new one); `now` is the time in nanoseconds. Returns 0, or a
/// negative Linux error number; nothing is changed if the content does not
/// fit.
#[unsafe(no_mangle)]
pub extern "C" fn sb_file_write(mode: u32, now: u64) -> i32 {
    with(|s| {
        let input = std::mem::take(&mut s.input);
        let Some(sb) = &mut s.sandbox else { return -5 };
        if sb.busy() {
            return -11;
        }
        let mut r = Reader(&input);
        let (Some(path), Some(data)) = (r.bytes(), r.bytes()) else {
            return -22;
        };
        let mode = (mode != u32::MAX).then_some(mode);
        match sb.fs.put_file(path, data, mode, now) {
            Ok(_) => 0,
            Err(e) => -e.0,
        }
    })
}

/// Removes what the absolute path in the input buffer names: a file, a link,
/// or an empty directory. Returns 0, or a negative Linux error number.
#[unsafe(no_mangle)]
pub extern "C" fn sb_file_remove(now: u64) -> i32 {
    with(|s| {
        let Some(sb) = &mut s.sandbox else { return -5 };
        if sb.busy() {
            return -11;
        }
        match sb.fs.remove_path(&s.input, now) {
            Ok(()) => 0,
            Err(e) => -e.0,
        }
    })
}

/// Registers the host command named in the input buffer. Returns 0, or -1.
#[unsafe(no_mangle)]
pub extern "C" fn sb_host_command(reads_stdin: u32) -> i32 {
    with(|s| {
        let name = String::from_utf8_lossy(&s.input).into_owned();
        let done = s
            .sandbox
            .as_mut()
            .and_then(|sb| sb.add_host_command(&name, reads_stdin != 0).ok());
        if done.is_some() { 0 } else { -1 }
    })
}

/// Starts the command in the input buffer: arguments, environment, working
/// directory, standard input, then the instruction limit, the wall-clock time
/// in nanoseconds and the seed. Returns 0, or a negative Linux error number.
#[unsafe(no_mangle)]
pub extern "C" fn sb_start() -> i32 {
    with(|s| {
        let mut r = Reader(&s.input);
        let request = (|| {
            Some(ExecRequest {
                argv: r.strings()?,
                env: r.strings()?,
                cwd: r.string()?,
                stdin: r.bytes()?.to_vec(),
                max_instructions: r.u64()?,
                realtime_ns: r.u64()?,
                seed: r.u64()?,
            })
        })();
        match (&mut s.sandbox, request) {
            (Some(sb), Some(request)) => match sb.start(&request) {
                Ok(()) => 0,
                Err(e) => -e.0,
            },
            _ => -22,
        }
    })
}

/// Runs the command for about `budget` instructions. Returns
///
/// - 0: not ended, call again;
/// - 1: ended; the output buffer holds the kind of ending (0 exit, 1 signal,
///   2 timeout, 3 deadlock), the code or signal, whether output was dropped,
///   the instructions run, the peak memory in bytes, standard output and
///   standard error;
/// - 2: a host command; the output buffer holds its id, name, arguments,
///   working directory and standard input;
/// - 3: nothing can run until a host command is answered.
#[unsafe(no_mangle)]
pub extern "C" fn sb_step(budget: u64) -> u32 {
    with(|s| {
        let Some(sb) = &mut s.sandbox else { return 1 };
        s.output.clear();
        let out = &mut s.output;
        match sb.step(budget) {
            Step::Pending => 0,
            Step::Waiting => 3,
            Step::HostCall(call) => {
                out.extend_from_slice(&call.id.to_le_bytes());
                put_bytes(out, call.name.as_bytes());
                out.extend_from_slice(&(call.argv.len() as u32).to_le_bytes());
                for arg in &call.argv {
                    put_bytes(out, arg.as_bytes());
                }
                put_bytes(out, call.cwd.as_bytes());
                put_bytes(out, &call.stdin);
                2
            }
            Step::Done(result) => {
                let (kind, code) = match result.status {
                    ExitStatus::Exited(c) => (0u32, c as u32),
                    ExitStatus::Signaled(sig) => (1, sig),
                    ExitStatus::Timeout => (2, 0),
                    ExitStatus::Deadlock => (3, 0),
                };
                out.extend_from_slice(&kind.to_le_bytes());
                out.extend_from_slice(&code.to_le_bytes());
                out.extend_from_slice(&u32::from(result.truncated).to_le_bytes());
                out.extend_from_slice(&result.instructions.to_le_bytes());
                out.extend_from_slice(&result.peak_memory.to_le_bytes());
                put_bytes(out, &result.stdout);
                put_bytes(out, &result.stderr);
                1
            }
        }
    })
}

/// Answers the host command `id` with the exit code `code`, and standard
/// output and standard error from the input buffer.
#[unsafe(no_mangle)]
pub extern "C" fn sb_host_reply(id: u32, code: i32) {
    with(|s| {
        let mut r = Reader(&s.input);
        let (Some(out), Some(err)) = (r.bytes(), r.bytes()) else {
            return;
        };
        if let Some(sb) = &mut s.sandbox {
            sb.host_reply(id, out, err, code);
        }
    });
}

/// Leaves in the output buffer what changed in the file system since the
/// last call: the number of changed inodes, each as its number and its
/// encoded form, then the number of removed inodes and their numbers.
#[unsafe(no_mangle)]
pub extern "C" fn sb_changes() {
    with(|s| {
        s.output.clear();
        let Some(sb) = &mut s.sandbox else { return };
        let (changed, removed) = sb.fs.take_changes();
        let encoded: Vec<(u64, Vec<u8>)> = changed
            .iter()
            .filter_map(|&ino| Some((ino, sb.fs.encode_inode(ino).ok()?)))
            .collect();
        s.output
            .extend_from_slice(&(encoded.len() as u32).to_le_bytes());
        for (ino, bytes) in &encoded {
            s.output.extend_from_slice(&ino.to_le_bytes());
            put_bytes(&mut s.output, bytes);
        }
        s.output
            .extend_from_slice(&(removed.len() as u32).to_le_bytes());
        for ino in removed {
            s.output.extend_from_slice(&ino.to_le_bytes());
        }
    });
}
