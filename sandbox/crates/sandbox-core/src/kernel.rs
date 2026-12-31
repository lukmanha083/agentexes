//! Processes, the scheduler and signals.
//!
//! One sandbox runs one command at a time: a tree of processes that starts
//! with the command and ends when the command exits. Processes take turns of
//! a fixed number of instructions. A system call that cannot finish leaves
//! the process blocked, and is tried again on each of its turns.
//!
//! Time is virtual: it advances with the instructions run, and jumps to the
//! next deadline when every process sleeps. The same command on the same
//! file system with the same seed therefore gives the same result everywhere.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::cpu::{Cpu, Trap};
use crate::elf;
use crate::fs::{Dev, Errno, Fs, Ino};
use crate::mem::{AddressSpace, Fault, PageBudget};

/// Instructions a process runs before the next one gets its turn.
const SLICE: u64 = 20_000;
/// Virtual nanoseconds per instruction.
pub(crate) const NS_PER_INSN: u64 = 10;
/// Capacity of a pipe.
pub(crate) const PIPE_CAP: usize = 65_536;
/// Most file descriptors a process may hold.
pub(crate) const MAX_FDS: usize = 1024;
/// Inode numbers of pipes start here.
pub(crate) const PIPE_INO: u64 = 1 << 40;

pub(crate) const SIGILL: u32 = 4;
pub(crate) const SIGTRAP: u32 = 5;
pub(crate) const SIGKILL: u32 = 9;
pub(crate) const SIGSEGV: u32 = 11;
pub(crate) const SIGPIPE: u32 = 13;
pub(crate) const SIGCHLD: u32 = 17;
pub(crate) const SIGSTOP: u32 = 19;

const SA_RESTART: u64 = 0x1000_0000;
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;

/// Ceilings of one sandbox.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Guest memory, in 4 KiB pages, over all processes.
    pub memory_pages: usize,
    /// Pages whose decoded instructions are kept, over all processes: 16 KiB
    /// each, beside `memory_pages`. With more pages run than that, those
    /// run longest ago are decoded anew when the run comes to them again,
    /// which is slower and changes nothing else.
    pub code_pages: usize,
    /// Processes alive at once.
    pub processes: usize,
    /// Bytes kept of standard output, and of standard error.
    pub output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_pages: 16 * 1024,
            code_pages: CODE_PAGES,
            processes: 64,
            output_bytes: 1 << 20,
        }
    }
}

/// The pages whose decoded instructions a sandbox keeps unless it is told
/// otherwise: 16 MiB of them. Python with a dozen modules of its library
/// has run 500 pages, a commit of `git` 400 (specification §7, item 2).
pub const CODE_PAGES: usize = 1024;

/// A command to run.
#[derive(Debug, Clone, Default)]
pub struct ExecRequest {
    /// The program and its arguments; the program is looked up as a path.
    pub argv: Vec<String>,
    /// Environment, as `NAME=value`.
    pub env: Vec<String>,
    /// Working directory.
    pub cwd: String,
    /// What the command reads from standard input.
    pub stdin: Vec<u8>,
    /// Instructions the command and its children may run in total.
    pub max_instructions: u64,
    /// The wall-clock time at the start, in nanoseconds since the epoch.
    pub realtime_ns: u64,
    /// Seed of the random numbers the command sees.
    pub seed: u64,
}

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitStatus {
    /// It exited with this code.
    Exited(i32),
    /// A signal ended it.
    Signaled(u32),
    /// It used up `max_instructions`.
    Timeout,
    /// Every process waited for something that could not happen.
    Deadlock,
}

/// What a command produced.
#[derive(Debug, Clone)]
pub struct ExecResult {
    /// How it ended.
    pub status: ExitStatus,
    /// Standard output.
    pub stdout: Vec<u8>,
    /// Standard error.
    pub stderr: Vec<u8>,
    /// Whether output beyond `Limits::output_bytes` was dropped.
    pub truncated: bool,
    /// Instructions run.
    pub instructions: u64,
    /// The most guest memory in use at once, in bytes.
    pub peak_memory: u64,
    /// Processes ended because the memory limit was reached.
    pub oom_kills: u32,
    /// Numbers of system calls that were asked for and are not implemented.
    pub unknown_syscalls: Vec<u64>,
}

impl ExecResult {
    /// The exit code a shell would report: 128 plus the signal for a signal,
    /// 124 for a timeout or a deadlock.
    pub fn code(&self) -> i32 {
        match self.status {
            ExitStatus::Exited(c) => c,
            ExitStatus::Signaled(s) => 128 + s as i32,
            ExitStatus::Timeout | ExitStatus::Deadlock => 124,
        }
    }
}

/// A command that the host runs for the guest (see
/// `Sandbox::add_host_command`).
#[derive(Debug, Clone)]
pub struct HostCall {
    /// Names the call in `Sandbox::host_reply`.
    pub id: u32,
    /// The command's name.
    pub name: String,
    /// Its arguments, the name first.
    pub argv: Vec<String>,
    /// The working directory of the process that ran it.
    pub cwd: String,
    /// Its standard input, if the command was registered as reading it.
    pub stdin: Vec<u8>,
}

/// The state of a run after `Sandbox::step`.
#[derive(Debug)]
pub enum Step {
    /// The command has not ended; call `step` again.
    Pending,
    /// A process ran a host command. Answer with `Sandbox::host_reply`;
    /// `step` may be called before the answer to let other processes run.
    HostCall(HostCall),
    /// Nothing can run until a host command is answered.
    Waiting,
    /// The command ended.
    Done(ExecResult),
}

/// A process that is a host command, and how far it is.
pub(crate) enum HostState {
    /// Reading standard input to its end.
    Stdin {
        name: String,
        argv: Vec<String>,
        read: bool,
        buf: Vec<u8>,
    },
    /// Waiting for the host's answer.
    Calling,
    /// Writing the answer out, then exiting with `code`.
    Writing {
        out: VecDeque<u8>,
        err: VecDeque<u8>,
        code: i32,
    },
}

/// What `load_program` found.
pub(crate) enum Program {
    /// A RISC-V program, and its absolute path.
    Image(Box<elf::Image>, Vec<u8>),
    /// A host command.
    Host { name: String, argv: Vec<String> },
}

pub(crate) struct Pipe {
    pub buf: VecDeque<u8>,
    pub readers: usize,
    pub writers: usize,
    /// The inode number `fstat` reports.
    pub ino: u64,
}

pub(crate) enum FileKind {
    File(Ino),
    Dir(Ino),
    Dev(Dev),
    PipeRead(Rc<RefCell<Pipe>>),
    PipeWrite(Rc<RefCell<Pipe>>),
    /// Standard output (1) or standard error (2) of the command.
    Capture(u8),
}

pub(crate) struct OpenFile {
    pub kind: FileKind,
    pub pos: u64,
    /// The flags given to `open`, without the creation flags.
    pub flags: u32,
    /// The absolute path of a file or directory.
    pub path: Vec<u8>,
    /// The last name `getdents64` returned; `None` before the first.
    pub dir_last: Option<Vec<u8>>,
    /// How many of ".", ".." have been returned.
    pub dir_dots: u8,
}

pub(crate) type FileRef = Rc<RefCell<OpenFile>>;

#[derive(Clone)]
pub(crate) struct FdEntry {
    pub file: FileRef,
    pub cloexec: bool,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct SigAction {
    pub handler: u64,
    pub flags: u64,
    pub mask: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State {
    Running,
    /// In a system call that could not finish.
    Blocked,
    /// Ended, with the status `wait4` reports.
    Zombie(i32),
}

pub(crate) struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    pub cpu: Cpu,
    pub mem: AddressSpace,
    pub fds: Vec<Option<FdEntry>>,
    pub cwd: Vec<u8>,
    pub umask: u32,
    pub exe: Vec<u8>,
    pub state: State,
    /// When a blocked call with a timeout gives up.
    pub deadline: Option<u64>,
    pub actions: [SigAction; 64],
    pub sigmask: u64,
    pub pending: u64,
    /// Registers and masks saved while signal handlers run.
    pub saved: Vec<(Cpu, u64)>,
    /// The mask to restore after `rt_sigsuspend`.
    pub suspend_mask: Option<u64>,
    pub brk_start: u64,
    pub brk: u64,
    /// Set if the process is a host command; it then runs no instructions.
    pub host: Option<HostState>,
}

impl Process {
    pub(crate) fn file(&self, fd: u64) -> Result<FileRef, Errno> {
        usize::try_from(fd)
            .ok()
            .and_then(|i| self.fds.get(i))
            .and_then(|e| e.as_ref())
            .map(|e| e.file.clone())
            .ok_or(Errno::EBADF)
    }

    /// Puts `file` in the lowest free descriptor at or above `min`.
    pub(crate) fn add_fd(
        &mut self,
        file: FileRef,
        cloexec: bool,
        min: usize,
    ) -> Result<i64, Errno> {
        let slot = (min..self.fds.len())
            .find(|&i| self.fds[i].is_none())
            .unwrap_or(self.fds.len().max(min));
        if slot >= MAX_FDS {
            return Err(Errno::EMFILE);
        }
        if slot >= self.fds.len() {
            self.fds.resize(slot + 1, None);
        }
        self.fds[slot] = Some(FdEntry { file, cloexec });
        Ok(slot as i64)
    }
}

/// How a system call ended.
pub(crate) enum Sys {
    /// It returns this value.
    Ret(i64),
    /// It cannot finish yet.
    Block,
    /// The registers are already what they must be (`execve`, `rt_sigreturn`).
    NoReturn,
    /// The process ended.
    Exited,
}

/// One sandbox: a file system, and the processes of the command that runs.
pub struct Sandbox {
    /// The file system. It outlives every command.
    pub fs: Fs,
    pub(crate) limits: Limits,
    pub(crate) procs: BTreeMap<u32, Process>,
    pub(crate) next_pid: u32,
    pub(crate) next_pipe: u64,
    init: u32,
    /// The process that had the last turn.
    cursor: u32,
    /// Whether anything happened since the round began.
    round_progress: bool,
    /// Virtual nanoseconds since the command started.
    pub(crate) time_ns: u64,
    pub(crate) realtime_base: u64,
    pub(crate) rng: u64,
    pub(crate) budget: PageBudget,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) truncated: bool,
    instructions: u64,
    max_instructions: u64,
    oom_kills: u32,
    pub(crate) unknown: BTreeSet<u64>,
    /// Host commands by name; the value says whether one reads standard input.
    pub(crate) host_commands: BTreeMap<String, bool>,
    pub(crate) host_queue: VecDeque<HostCall>,
    /// When set, a line per system call is appended to `trace_log`.
    pub trace: bool,
    /// The lines `trace` produced.
    pub trace_log: Vec<String>,
}

impl Sandbox {
    /// A sandbox over `fs`.
    pub fn new(fs: Fs, limits: Limits) -> Self {
        let budget = PageBudget::new(limits.memory_pages, limits.code_pages);
        Self {
            fs,
            limits,
            procs: BTreeMap::new(),
            next_pid: 1,
            next_pipe: 1,
            init: 0,
            cursor: 0,
            round_progress: false,
            time_ns: 0,
            realtime_base: 0,
            rng: 0,
            budget,
            stdout: Vec::new(),
            stderr: Vec::new(),
            truncated: false,
            instructions: 0,
            max_instructions: 0,
            oom_kills: 0,
            unknown: BTreeSet::new(),
            host_commands: BTreeMap::new(),
            host_queue: VecDeque::new(),
            trace: false,
            trace_log: Vec::new(),
        }
    }

    /// Whether a command is running.
    pub fn busy(&self) -> bool {
        !self.procs.is_empty()
    }

    /// The wall-clock time the guest sees, in nanoseconds since the epoch.
    pub(crate) fn now(&self) -> u64 {
        self.realtime_base.saturating_add(self.time_ns)
    }

    pub(crate) fn random(&mut self) -> u64 {
        // SplitMix64
        self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Starts a command. Fails if one is running, or if the program cannot
    /// be loaded.
    pub fn start(&mut self, req: &ExecRequest) -> Result<(), Errno> {
        if self.busy() {
            return Err(Errno::EAGAIN);
        }
        self.time_ns = 0;
        self.cursor = 0;
        self.round_progress = false;
        self.realtime_base = req.realtime_ns;
        self.rng = req.seed;
        self.instructions = 0;
        self.max_instructions = req.max_instructions;
        self.oom_kills = 0;
        self.truncated = false;
        self.unknown.clear();
        self.budget.reset_peak();

        let cwd = if req.cwd.is_empty() { "/" } else { &req.cwd };
        let dir = self.fs.resolve(b"/", cwd.as_bytes(), true)?;
        if !self.fs.inode(dir.ino.ok_or(Errno::ENOENT)?)?.is_dir() {
            return Err(Errno::ENOTDIR);
        }
        let argv: Vec<Vec<u8>> = req.argv.iter().map(|s| s.as_bytes().to_vec()).collect();
        let envp: Vec<Vec<u8>> = req.env.iter().map(|s| s.as_bytes().to_vec()).collect();
        let program = argv.first().ok_or(Errno::EINVAL)?.clone();
        let (image, exe, host) = match self.load_program(&dir.path, &program, argv, &envp)? {
            Program::Image(image, exe) => (*image, exe, None),
            Program::Host { name, argv } => (
                self.empty_image(),
                Vec::new(),
                Some(self.host_state(name, argv)),
            ),
        };

        let stdin = Rc::new(RefCell::new(Pipe {
            buf: req.stdin.iter().copied().collect(),
            readers: 1,
            writers: 0,
            ino: PIPE_INO,
        }));
        let open = |kind| {
            Some(FdEntry {
                file: Rc::new(RefCell::new(OpenFile {
                    kind,
                    pos: 0,
                    flags: 0,
                    path: Vec::new(),
                    dir_last: None,
                    dir_dots: 0,
                })),
                cloexec: false,
            })
        };
        let pid = self.next_pid;
        self.next_pid += 1;
        self.init = pid;
        self.procs.insert(
            pid,
            Process {
                pid,
                ppid: 0,
                pgid: pid,
                cpu: image.cpu,
                mem: image.mem,
                fds: alloc::vec![
                    open(FileKind::PipeRead(stdin)),
                    open(FileKind::Capture(1)),
                    open(FileKind::Capture(2)),
                ],
                cwd: dir.path,
                umask: 0o022,
                exe,
                state: State::Running,
                deadline: None,
                actions: [SigAction::default(); 64],
                sigmask: 0,
                pending: 0,
                saved: Vec::new(),
                suspend_mask: None,
                brk_start: image.brk,
                brk: image.brk,
                host,
            },
        );
        Ok(())
    }

    /// Runs a command to its end. A host command it runs fails with exit
    /// code 127.
    pub fn exec(&mut self, req: &ExecRequest) -> Result<ExecResult, Errno> {
        self.exec_with(req, |call| {
            let mut msg = call.name.clone().into_bytes();
            msg.extend_from_slice(b": host command not available\n");
            (Vec::new(), msg, 127)
        })
    }

    /// Runs a command to its end; `host` answers the host commands it runs
    /// with standard output, standard error and an exit code.
    pub fn exec_with(
        &mut self,
        req: &ExecRequest,
        mut host: impl FnMut(&HostCall) -> (Vec<u8>, Vec<u8>, i32),
    ) -> Result<ExecResult, Errno> {
        self.start(req)?;
        loop {
            match self.step(u64::MAX) {
                Step::Done(result) => return Ok(result),
                Step::HostCall(call) => {
                    let (out, err, code) = host(&call);
                    self.host_reply(call.id, &out, &err, code);
                }
                Step::Pending | Step::Waiting => {}
            }
        }
    }

    /// Makes `name` a command of the guest that the host runs: a process that
    /// executes `/usr/local/bin/<name>` produces a `Step::HostCall`. With
    /// `reads_stdin`, the command's standard input is read to its end first
    /// and handed over with the call.
    pub fn add_host_command(&mut self, name: &str, reads_stdin: bool) -> Result<(), Errno> {
        if name.is_empty() || name.contains(['/', '\n', ' ']) {
            return Err(Errno::EINVAL);
        }
        // A stored state may name host commands of an earlier load in this
        // directory, by inode numbers that are not stored: such names must
        // go before a command is written, or it would be written to, or
        // over, the wrong file.
        if let Some(dir) = self.fs.resolve(b"/", b"/usr/local/bin", true)?.ino {
            self.fs.drop_dangling(dir);
        }
        let path = alloc::format!("/usr/local/bin/{name}");
        let marker = alloc::format!("#!/host/{name}\n");
        self.fs
            .write_file(path.as_bytes(), marker.as_bytes(), 0o755)?;
        self.host_commands.insert(name.into(), reads_stdin);
        Ok(())
    }

    /// Answers the host call `id`. Returns `false` if no process waits for
    /// it (it may have been killed).
    pub fn host_reply(&mut self, id: u32, stdout: &[u8], stderr: &[u8], code: i32) -> bool {
        match self.procs.get_mut(&id) {
            Some(p) if matches!(p.host, Some(HostState::Calling)) => {
                p.host = Some(HostState::Writing {
                    out: stdout.iter().copied().collect(),
                    err: stderr.iter().copied().collect(),
                    code,
                });
                true
            }
            _ => false,
        }
    }

    pub(crate) fn host_state(&self, name: String, argv: Vec<String>) -> HostState {
        let read = self.host_commands.get(&name).copied().unwrap_or(false);
        HostState::Stdin {
            name,
            argv,
            read,
            buf: Vec::new(),
        }
    }

    /// The image of a process that runs no instructions.
    pub(crate) fn empty_image(&self) -> elf::Image {
        elf::Image {
            mem: AddressSpace::new(self.budget.clone()),
            cpu: Cpu::new(),
            brk: 0,
        }
    }

    /// Runs the command for about `budget` instructions.
    pub fn step(&mut self, budget: u64) -> Step {
        if !self.busy() {
            return Step::Done(self.finish(ExitStatus::Exited(0)));
        }
        let start = self.instructions;
        loop {
            // The next process after the one that ran last; a round ends
            // when there is none.
            let Some(pid) = self
                .procs
                .range(self.cursor + 1..)
                .next()
                .map(|(&pid, _)| pid)
            else {
                if !self.round_progress {
                    if self
                        .procs
                        .values()
                        .any(|p| matches!(p.host, Some(HostState::Calling)))
                    {
                        self.cursor = 0;
                        return Step::Waiting;
                    }
                    let wake = self
                        .procs
                        .values()
                        .filter(|p| p.state == State::Blocked)
                        .filter_map(|p| p.deadline)
                        .min();
                    match wake {
                        Some(t) => self.time_ns = self.time_ns.max(t),
                        None => return Step::Done(self.finish(ExitStatus::Deadlock)),
                    }
                }
                self.round_progress = false;
                self.cursor = 0;
                continue;
            };
            self.cursor = pid;
            let Some(mut p) = self.procs.remove(&pid) else {
                continue;
            };
            if !matches!(p.state, State::Zombie(_)) {
                self.round_progress |= self.turn(&mut p);
            }
            if let State::Zombie(status) = p.state {
                if pid == self.init {
                    let status = if status & 0x7f == 0 {
                        ExitStatus::Exited((status >> 8) & 0xff)
                    } else {
                        ExitStatus::Signaled((status & 0x7f) as u32)
                    };
                    return Step::Done(self.finish(status));
                }
                // Nobody can wait for an orphan.
                if !self.procs.contains_key(&p.ppid) {
                    continue;
                }
            }
            self.procs.insert(pid, p);
            if self.instructions >= self.max_instructions {
                return Step::Done(self.finish(ExitStatus::Timeout));
            }
            if let Some(call) = self.host_queue.pop_front() {
                return Step::HostCall(call);
            }
            if self.instructions - start >= budget {
                return Step::Pending;
            }
        }
    }

    fn finish(&mut self, status: ExitStatus) -> ExecResult {
        self.procs.clear();
        self.host_queue.clear();
        self.fs.close_all();
        // No process is left to run what was decoded.
        self.budget.forget_code();
        ExecResult {
            status,
            stdout: core::mem::take(&mut self.stdout),
            stderr: core::mem::take(&mut self.stderr),
            truncated: self.truncated,
            instructions: self.instructions,
            peak_memory: self.budget.peak() as u64 * crate::mem::PAGE_SIZE,
            oom_kills: self.oom_kills,
            unknown_syscalls: self.unknown.iter().copied().collect(),
        }
    }

    /// Gives `p` one turn. Returns whether anything happened.
    fn turn(&mut self, p: &mut Process) -> bool {
        self.deliver_signals(p);
        if p.host.is_some() && !matches!(p.state, State::Zombie(_)) {
            return self.host_turn(p);
        }
        if p.state == State::Blocked {
            let r = self.syscall(p);
            if matches!(r, Sys::Block) {
                return false;
            }
            self.apply(p, r);
        }
        // A system call does not end the turn, but signals it raised are
        // acted on before the process goes on.
        let mut ran = 0;
        while ran < SLICE && self.instructions < self.max_instructions && p.host.is_none() {
            self.deliver_signals(p);
            if p.state != State::Running {
                break;
            }
            let left = self.max_instructions - self.instructions;
            let (n, trap) = p.cpu.run(&mut p.mem, (SLICE - ran).min(left));
            ran += n;
            self.instructions += n;
            self.time_ns = self.time_ns.saturating_add(n * NS_PER_INSN);
            match trap {
                Trap::Budget => {}
                Trap::Ecall => {
                    let r = self.syscall(p);
                    self.apply(p, r);
                }
                Trap::Ebreak => self.exit(p, SIGTRAP as i32),
                Trap::Illegal(insn) => {
                    if self.trace {
                        self.trace_log.push(alloc::format!(
                            "[{}] illegal instruction {insn:#010x} at {:#x}",
                            p.pid,
                            p.cpu.pc
                        ));
                    }
                    self.exit(p, SIGILL as i32);
                }
                Trap::Fault(Fault::Unmapped(_)) => self.exit(p, SIGSEGV as i32),
                Trap::Fault(Fault::OutOfMemory) => {
                    self.oom_kills += 1;
                    self.exit(p, SIGKILL as i32);
                }
            }
        }
        true
    }

    fn apply(&mut self, p: &mut Process, r: Sys) {
        match r {
            Sys::Ret(v) => {
                p.cpu.x[10] = v as u64;
                p.cpu.pc = p.cpu.pc.wrapping_add(4);
                p.state = State::Running;
                p.deadline = None;
            }
            Sys::Block => p.state = State::Blocked,
            Sys::NoReturn => {
                p.state = State::Running;
                p.deadline = None;
            }
            Sys::Exited => {}
        }
    }

    /// Ends `p` with the status `wait4` will report.
    pub(crate) fn exit(&mut self, p: &mut Process, status: i32) {
        for entry in core::mem::take(&mut p.fds).into_iter().flatten() {
            self.release(entry.file);
        }
        p.mem = AddressSpace::new(self.budget.clone());
        p.saved.clear();
        p.state = State::Zombie(status);
        let orphans: Vec<u32> = self
            .procs
            .values()
            .filter(|q| q.ppid == p.pid)
            .map(|q| q.pid)
            .collect();
        for pid in orphans {
            let zombie = self.procs.get_mut(&pid).is_some_and(|q| {
                q.ppid = 0;
                matches!(q.state, State::Zombie(_))
            });
            if zombie {
                self.procs.remove(&pid);
            }
        }
        if let Some(parent) = self.procs.get_mut(&p.ppid) {
            parent.pending |= 1 << (SIGCHLD - 1);
        }
    }

    /// Drops one reference to an open file; closes it if it was the last.
    pub(crate) fn release(&mut self, file: FileRef) {
        if Rc::strong_count(&file) != 1 {
            return;
        }
        match &file.borrow().kind {
            FileKind::File(ino) | FileKind::Dir(ino) => self.fs.close(*ino),
            FileKind::PipeRead(pipe) => pipe.borrow_mut().readers -= 1,
            FileKind::PipeWrite(pipe) => pipe.borrow_mut().writers -= 1,
            FileKind::Dev(_) | FileKind::Capture(_) => {}
        }
    }

    /// Acts on the pending signals of `p` that are not masked.
    fn deliver_signals(&mut self, p: &mut Process) {
        loop {
            let ready = p.pending & !p.sigmask;
            if ready == 0 || matches!(p.state, State::Zombie(_)) {
                return;
            }
            let sig = ready.trailing_zeros() + 1;
            p.pending &= !(1 << (sig - 1));
            let action = p.actions[(sig - 1) as usize];
            let handler = if sig == SIGKILL || sig == SIGSTOP {
                0
            } else {
                action.handler
            };
            match handler {
                // Default: these are ignored, the others end the process.
                0 => {
                    if !matches!(sig, 17..=23 | 28) {
                        self.exit(p, sig as i32);
                    }
                }
                1 => {}
                _ => {
                    self.enter_handler(p, sig, action);
                    return;
                }
            }
        }
    }

    fn enter_handler(&mut self, p: &mut Process, sig: u32, action: SigAction) {
        if p.state == State::Blocked {
            // nanosleep, ppoll, pselect6, rt_sigsuspend and rt_sigtimedwait
            // are never restarted.
            let nr = p.cpu.x[17];
            let restart =
                action.flags & SA_RESTART != 0 && !matches!(nr, 72 | 73 | 101 | 115 | 133 | 137);
            if !restart {
                p.cpu.x[10] = (-i64::from(Errno::EINTR.0)) as u64;
                p.cpu.pc = p.cpu.pc.wrapping_add(4);
            }
            p.state = State::Running;
            p.deadline = None;
        }
        let old_mask = p.suspend_mask.take().unwrap_or(p.sigmask);
        if p.saved.len() >= 64 {
            p.saved.remove(0);
        }
        p.saved.push((p.cpu.clone(), old_mask));
        p.sigmask |= action.mask;
        if action.flags & SA_NODEFER == 0 {
            p.sigmask |= 1 << (sig - 1);
        }
        if action.flags & SA_RESETHAND != 0 {
            p.actions[(sig - 1) as usize] = SigAction::default();
        }
        // Room for a zeroed siginfo and ucontext below the stack pointer.
        let sp = (p.cpu.x[2].wrapping_sub(2048)) & !15;
        let mut frame = [0u8; 1024];
        frame[..4].copy_from_slice(&sig.to_le_bytes());
        if p.mem.write_bytes(sp, &frame).is_err()
            || p.mem.write_bytes(sp + 1024, &[0; 1024]).is_err()
        {
            self.exit(p, SIGSEGV as i32);
            return;
        }
        p.cpu.x[2] = sp;
        p.cpu.x[10] = u64::from(sig);
        p.cpu.x[11] = sp;
        p.cpu.x[12] = sp + 1024;
        p.cpu.x[1] = elf::TRAMPOLINE;
        p.cpu.pc = action.handler;
    }

    /// Marks `sig` pending for the processes `pid` names, as `kill` does.
    /// `me` is the caller, which is not in the table while it runs.
    pub(crate) fn send_signal(
        &mut self,
        me: &mut Process,
        pid: i64,
        sig: u32,
    ) -> Result<(), Errno> {
        if sig > 64 {
            return Err(Errno::EINVAL);
        }
        let bit = if sig == 0 { 0 } else { 1u64 << (sig - 1) };
        let group = match pid {
            0 => Some(me.pgid),
            p if p < -1 => Some(p.unsigned_abs() as u32),
            _ => None,
        };
        let matches = |q: &Process| match (pid, group) {
            (_, Some(g)) => q.pgid == g,
            (-1, _) => true,
            (p, _) => i64::from(q.pid) == p,
        };
        let mut found = false;
        if pid != -1 && matches(me) {
            me.pending |= bit;
            found = true;
        }
        for q in self.procs.values_mut() {
            if matches(q) && !matches!(q.state, State::Zombie(_)) {
                q.pending |= bit;
                found = true;
            }
        }
        if found { Ok(()) } else { Err(Errno::ESRCH) }
    }

    /// Finds the program `path` names and builds its image. Follows `#!`.
    pub(crate) fn load_program(
        &mut self,
        cwd: &[u8],
        path: &[u8],
        mut argv: Vec<Vec<u8>>,
        envp: &[Vec<u8>],
    ) -> Result<Program, Errno> {
        let mut path = path.to_vec();
        for _ in 0..4 {
            let r = self.fs.resolve(cwd, &path, true)?;
            let ino = r.ino.ok_or(Errno::ENOENT)?;
            let node = self.fs.inode(ino)?;
            if node.is_dir() || node.mode & 0o111 == 0 {
                return Err(Errno::EACCES);
            }
            let data = self.fs.file(ino).map_err(|_| Errno::EACCES)?;
            if let Some(line) = data.strip_prefix(b"#!") {
                let line = line.split(|&b| b == b'\n').next().unwrap_or_default();
                let line = line.trim_ascii();
                let (interp, arg) = match line.iter().position(|b| b.is_ascii_whitespace()) {
                    Some(i) => (&line[..i], line[i..].trim_ascii()),
                    None => (line, &[][..]),
                };
                if let Some(name) = interp.strip_prefix(b"/host/") {
                    let name = String::from_utf8_lossy(name).into_owned();
                    if !self.host_commands.contains_key(&name) {
                        return Err(Errno::ENOENT);
                    }
                    let argv = argv
                        .iter()
                        .map(|a| String::from_utf8_lossy(a).into_owned())
                        .collect();
                    return Ok(Program::Host { name, argv });
                }
                if interp.is_empty() {
                    return Err(Errno::ENOEXEC);
                }
                let mut next = alloc::vec![interp.to_vec()];
                if !arg.is_empty() {
                    next.push(arg.to_vec());
                }
                next.push(path.clone());
                next.extend(argv.into_iter().skip(1));
                argv = next;
                path = interp.to_vec();
                continue;
            }
            let mut random = [0u8; 16];
            let (a, b) = (self.random(), self.random());
            random[..8].copy_from_slice(&a.to_le_bytes());
            random[8..].copy_from_slice(&b.to_le_bytes());
            let data = self.fs.file(ino)?;
            let image = elf::build(&self.fs, &self.budget, data, &r.path, &argv, envp, random)?;
            return Ok(Program::Image(Box::new(image), r.path));
        }
        Err(Errno::ELOOP)
    }
}
