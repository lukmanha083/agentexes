# Sandbox internals

How the code works, for someone about to change it. The design and its reasons are in [specification.md](specification.md); this document is the map of the code, the invariants that are easy to break, and the recipes for common changes.

Function and type names are given instead of line numbers. Find them with a search.

---

## 1. What it is, in one paragraph

A guest program is an unmodified RISC-V 64 Linux binary (ELF). `cpu.rs` interprets its instructions. When it executes `ecall`, the interpreter stops and `sys.rs` answers the system call in Rust, against an in-memory file system (`fs.rs`) and a table of processes (`kernel.rs`). There is no guest kernel and no host operating system involved: `sandbox-core` does no I/O. A command is a tree of such processes; it starts with `Sandbox::start`, is advanced with `Sandbox::step`, and ends with an `ExecResult`.

## 2. Files

| File | Lines | Holds |
|---|---|---|
| `crates/sandbox-core/src/lib.rs` | 20 | Module list and public re-exports |
| `…/cpu.rs` | 1340 | `Cpu`, `Trap`, the run loop, `decode`, `expand` (compressed instructions), floating point |
| `…/mem.rs` | 580 | `AddressSpace`, `Page`, `PageBudget`, `CodeCache`, `Fault` |
| `…/elf.rs` | 280 | `build`: loads a program and its dynamic loader, builds the stack; the address layout constants |
| `…/fs.rs` | 1130 | `Fs`, `Inode`, `Kind`, `Errno`, path resolution, quota, change tracking, snapshot |
| `…/kernel.rs` | 960 | `Sandbox`, `Process`, `Limits`, `ExecRequest`, `ExecResult`, `Step`, scheduler, signals, host command API |
| `…/sys.rs` | 1990 | `Sandbox::syscall` and `dispatch`: every system call; `file_read`, `file_write`, `host_turn` |
| `…/image.rs` | 80 | `skeleton`, `with_busybox`, `default_env`: the file system a sandbox starts with |
| `…/tests/busybox.rs` | 400 | The integration suite: shell commands on a real BusyBox |
| `…/examples/calibrate.rs` | 35 | Times the interpreter alone on a flat binary (`examples/calibrate/*.S`) |
| `crates/guest-office/` (`lib.rs`, `zip.rs`, `inflate.rs`, `deflate.rs`, `xml.rs`; `book.rs`, `sheet.rs`, `look.rs`, `when.rs`, `chart.rs`, `adorn.rs`, `picture.rs`, `figure.rs`, `restyle.rs`, `sorted.rs`, `rows.rs`, `formula.rs`, `calc.rs`, `functions.rs`, `docx.rs`, `revisions.rs`, `markdown.rs`; `bin/xlsx2csv.rs`, `bin/csv2xlsx.rs`, `bin/xlsxedit.rs`, `bin/xlsxcalc.rs`, `bin/docx2txt.rs`, `bin/docxfill.rs`, `bin/docxedit.rs`, `bin/pptx2txt.rs`, `bin/md2docx.rs`, `bin/md2pptx.rs`), `scripts/build-guest.sh`, `worker/smoke/xlsx.mjs`, `worker/smoke/docx.mjs` | 20,828 | Guest programs, not part of the sandbox: `xlsx2csv` prints a sheet of an `.xlsx` file as CSV, `csv2xlsx` writes CSV files as a workbook (`when.rs` its conditional formats, `chart.rs` its charts; `adorn.rs` adds both to a workbook that exists, for `xlsxedit`), `xlsxedit` changes cells of a workbook and keeps the rest, `xlsxcalc` computes its formulas (`formula.rs` reads one into a tree, `calc.rs` holds the cells and the order of computing, `functions.rs` the functions; no value rather than a wrong one, specification §5.23), `docx2txt` the text of a Word document, `docxfill` fills the placeholders of a Word template, `docxedit` changes a document (text, paragraphs, rows, type, tracked changes, comments), `md2docx` writes one from Markdown, `pptx2txt` prints the text of a presentation. The library reads and writes `.zip` archives and scans XML. Built for `riscv64gc-unknown-linux-musl` into `worker/guest/` and written into a sandbox as files (specification §5.15 to §5.21; `office-tools.md` is the guide for the agent that uses them). The sandbox's machine has no fast unaligned loads and no bit-counting instructions: code that leans on them (`u64::from_le_bytes` of a slice, `trailing_zeros`) is slower there than a loop over bytes, so measure in the emulator, not natively |
| `crates/sandbox-cli/src/main.rs` | 140 | Command-line runner; `--image` writes a snapshot; `--overlay` copies a host directory in |
| `crates/sandbox-cf/src/lib.rs` | 280 | The WebAssembly module's exported functions (`sb_*`) |
| `worker/src/index.js` | 950 | The Durable Object: loading, persisting, running, host commands, checkpoint actions, the view of a checkpoint; the Worker's routes |
| `worker/src/checkpoints.js` | 400 | `Checkpoints`: makes, lists, restores and deletes copies of the stored rows; automatic ones; the parts of a backup |
| `worker/src/backups.js` | 165 | `Backups`: checkpoints as objects in a bucket |
| `worker/src/store.js`, `worker/test/store.test.mjs`, `worker/smoke/store.mjs` | 241, 165, 129 | `Store`: objects a sandbox keeps in the bucket outside its own files, with its bounds, and the guest's commands `store` and `store-put` (contract 03) |
| `worker/src/transfers.js` | 110 | `Transfers`: named files handed between a sandbox and the outside, as objects in the bucket |
| `worker/src/tools.js` | 1070 | The tools on GitHub and Google, called with access tokens the caller supplies |
| `worker/test/tools.test.mjs` | 480 | Tests of `tools.js` |
| `worker/test/checkpoints.test.mjs` | 460 | Tests of `checkpoints.js` and `backups.js` on a database and a bucket in memory |
| `worker/test/transfers.test.mjs` | 115 | Tests of `transfers.js` on a bucket in memory |
| `worker/smoke/transfer.mjs` | 135 | Smoke test of transfers; it plays the Container with the host's `tar` |
| `worker/smoke/files.mjs` | 160 | Smoke test of the file routes and of deleting a sandbox; it deletes the sandbox it made, as the other smoke tests now do |
| `crates/sandbox-core/src/fs/rebase.rs` | 520 | `Fs::rebase`: a sandbox's changes carried from one image to another by path, with its tests |
| `worker/smoke/rebase.mjs`, `rebase.sh` | 240 | Smoke test of moving a sandbox, a checkpoint and a backup to a second image; the script restarts a local Worker between its halves |
| `worker/smoke/packages.mjs` | 120 | Smoke test of bash, jq and git against a running Worker |
| `worker/src/pypi.js`, `worker/test/pypi.test.mjs` | 180, 109 | The guest's command `pypi`: finds a package's wheel and requirements on PyPI for `pyinstall`, through `request` of `http.js` |
| `worker/guest/pyinstall`, `worker/smoke/pyinstall.mjs` | 106, 96 | A guest shell script, not in the image, that installs and removes Python packages from PyPI with `http` (specification §5.12), and its smoke test, which writes it into a sandbox |
| `scripts/fetch-packages.sh` | 70 | Fetches the Alpine packages of the image into `assets/packages/root` |
| `docs/sandbox/contracts/` | | What planned work must do, fixed before it is built: 01, images |
| `worker/smoke/checkpoint.mjs` | 350 | Smoke test of checkpoints against a running Worker |

## 3. The public API

```rust
let fs = image::with_busybox(64 << 20, busybox_bytes)?;      // or Fs::restore(snapshot)
let mut sb = Sandbox::new(fs, Limits::default());
sb.add_host_command("http-get", false)?;                     // optional

let result = sb.exec(&ExecRequest {
    argv: vec!["/bin/sh".into(), "-c".into(), "echo hi".into()],
    env: image::default_env(),
    cwd: "/work".into(),
    stdin: Vec::new(),
    max_instructions: 2_000_000_000,
    realtime_ns: now_ns,   // the wall clock the guest sees at its start
    seed: random_u64,      // for getrandom, /dev/urandom, AT_RANDOM
})?;
// result.status, .stdout, .stderr, .truncated, .instructions, .peak_memory,
// .oom_kills, .unknown_syscalls; result.code() is the shell-style exit code
```

For a host that must not block (the Durable Object), use `start` and then `step(budget)` in a loop. `step` returns:

| `Step` | Meaning | What the host does |
|---|---|---|
| `Pending` | The budget of this call is used up | Call `step` again |
| `HostCall(call)` | A process ran a host command | Do the work, then `host_reply(call.id, stdout, stderr, code)`; `step` may be called meanwhile |
| `Waiting` | Nothing can run until a host command is answered | Answer it before calling `step` again |
| `Done(result)` | The command ended | — |

`sb.fs` is public and outlives commands. `Sandbox::start` fails with `EAGAIN` while a command runs.

## 4. Invariants

Breaking one of these gives a wrong result without a failing build.

1. **`sandbox-core` is `no_std` + `alloc`, with no `unsafe`** (workspace lint: forbidden), no clock, no randomness of its own, no I/O, and no iteration over a hash map. Time comes from `ExecRequest::realtime_ns` plus instructions run; randomness from `ExecRequest::seed`. This is what makes a run identical natively and as WebAssembly, and the test `the_same_request_gives_the_same_result` depends on it.
2. **No panic on anything a guest or a stored image can supply.** Guest memory accesses return `Fault`; system call arguments are checked; `Fs::restore` and `import_inode` return `None` on bad bytes. Use checked arithmetic on guest-supplied sizes and offsets. `unwrap` is a lint warning, and warnings are errors.
3. **`x[0]` is always zero.** `decode` turns an instruction that writes `x0` into `NOP` (or sends it to the general path), so the fast handlers write `x[rd]` without a check. The general path writes through `Cpu::set`. A new fast instruction must keep this.
4. **On `Trap::Ecall` and on a fault, `pc` still points at the instruction.** The kernel adds 4 after a system call returns (`apply`). This is what lets a blocked call be tried again, and a restarted call (`SA_RESTART`) run again after the handler.
5. **The running process is not in `Sandbox::procs`.** `step` removes it, runs `turn`, and puts it back. Code that looks through `procs` (for `kill`, `wait4`, `exit`) never finds the caller there and must treat it separately; see `send_signal`.
6. **An open file is closed through `Sandbox::release`**, never by just dropping the `FileRef`. `release` acts when the reference count is 1: it lowers a pipe's reader or writer count, or the inode's open count. Reader and writer counts are per open file description, so `fork` and `dup` do not change them.
7. **A write to a page drops its decoded instructions.** All writes go through `Page::bytes_mut`. The run loop additionally leaves the page when a store hits the page it is executing (`code_pn`), with its first byte or its last (`wrote_code`): a store that begins on the page before reaches it too.
8. **A present page is inside a mapped region.** `unmap` drops pages; `fault_in` checks the region only when the page is missing. Keep `regions` and the page table in step.
9. **The scheduler's order does not depend on how `step` is sliced.** `cursor` remembers the last process that ran. The test `stepping_gives_the_same_result_as_running` checks instruction counts are equal for any budget.

## 5. The interpreter

`Cpu::run(mem, budget)` returns `(instructions run, Trap)`. It works one code page at a time: `AddressSpace::code_at(pc)` gives the page's `CodeCache`, 2048 slots of `u64`, one per even address, 16 KiB. A sandbox keeps `Limits::code_pages` of them (1,024 by default, `CODE_PAGES`), counted by its `PageBudget` over all processes; the budget holds them, the oldest first, and a page knows its own only while it is held (`Caches`, a `Weak` in the `Page`): with one too many the oldest goes and its page is decoded anew when the run next comes to it, which costs time and changes neither the output nor the instruction count (the test `decoding_pages_anew_changes_time_only`). The end of a command lets go of all of them. A slot is 0 until `decode` fills it:

```
bits  0..32   immediate (sign-extended when used)
bits 32..40   kind (the constants in `mod k`; 0 = not decoded, 1 = SLOW)
bits 40..45   rd        bit 47: set for a 4-byte instruction
bits 48..53   rs1
bits 56..61   rs2
```

The loop reads the slot, extracts the fields, and matches on the kind. The kinds in `mod k` are the frequent integer, load, store and branch instructions, plus `fld` and `fsd`. Everything else is `SLOW`: the loop reads the raw instruction again and calls `Cpu::exec`, which implements the whole instruction set (`atomic` for the A extension, `float` for OP-FP). Compressed instructions are turned into their 32-bit form by `expand` in both paths, so there is one implementation of each instruction's meaning per path.

To add an instruction: implement it in `exec` first (that is enough for correctness). Add a kind in `mod k`, a case in `decode` and a handler in `run` only if a profile shows it is frequent. The ranges `BEQ..=BGEU` and `SB..=FSD` are matched as ranges, and `LB + f3` and `SB + f3` are computed, so keep those constants contiguous and in order.

Floating point: single values are NaN-boxed in the 64-bit registers (`fs`, `set_fs`). `set_fs` and `set_fd` replace any NaN by the canonical one; the sign-injection, move, load and store operations work on raw bits and must not. OP-FP is dispatched on `insn >> 27`.

Atomics: `lr` records the address, `sc` succeeds if it matches. That is sound because a process has one thread and memory is never shared between processes.

Speed: about 350 MIPS on tight loops, 120 to 160 on BusyBox. The difference is the single indirect branch of the `match`, which is predicted badly on varied code. Measure with `examples/calibrate` and with `sandbox-cli --stats` before and after any change to the loop; the instruction count of a command must not change.

## 6. Memory

`AddressSpace` is a `Vec` of 1024 `Option<Rc<Leaf>>`, each leaf 1024 `Option<Rc<Page>>`: a 4 GiB space. `Clone` copies the top level only, which is `fork`. `Rc::make_mut` on the leaf and then the page gives copy-on-write.

`regions` (`BTreeMap` of start to end) says what is mapped. A page is created, zeroed, on first touch (`fault_in`). `PageBudget` is a shared counter that `Page::new` and `Page::clone` raise and `Drop` lowers, so the limit counts real pages across all processes; a copy-on-write copy is checked against it before `make_mut`.

`read::<N>` and `write::<N>` have a fast path for an access inside one present page, and fall back to `read_bytes` and `write_bytes`.

Address layout (constants in `elf.rs`):

| Range | Use |
|---|---|
| as linked, usually `0x10000` | A fixed-address program |
| `0x0020_0000` | A position-independent program |
| after the program | Heap (`brk`), up to `0x4000_0000` |
| `0x3000_0000` | The dynamic loader |
| `0x4000_0000` to `0xb000_0000` | `mmap`, lowest free address first |
| `0xbf80_0000` to `0xc000_0000` | Stack, 8 MiB |
| `0xc000_0000` | One page: the code a signal handler returns to |

File mappings are copied into memory at `mmap` time and are always private. Protections are not enforced.

## 7. Processes, blocking and time

`Sandbox::step` loops: take the next process id after `cursor`, remove the process, `turn` it, put it back. When there is no next process the round is over. If nothing happened in the round, then: a host command awaiting its answer gives `Step::Waiting`; otherwise time jumps to the smallest `deadline` of a blocked process; otherwise the command ends as `Deadlock`.

`turn` delivers signals, tries a blocked call again, then runs up to `SLICE` (20,000) instructions. A system call does not end the turn, but signals are delivered before the process continues.

A system call returns `Result<i64, E>` inside `sys.rs`:

| `E` | Becomes `Sys` | Effect in `apply` |
|---|---|---|
| (`Ok(v)`) | `Ret(v)` | `a0 = v`, `pc += 4`, running, `deadline` cleared |
| `Errno(e)` | `Ret(-e)` | The same |
| `Block` | `Block` | State `Blocked`; registers untouched, so the next turn calls it again |
| `NoReturn` | `NoReturn` | Running; registers are already right (`execve`, `rt_sigreturn`) |
| `Exited` | `Exited` | Nothing; the process is a zombie |

`?` works on `Errno` (from `fs`) and on `Fault` (becomes `EFAULT`).

**A blocking call must be safe to run again from the start.** Do not consume input or change state before the point where it may block. Timeouts follow one pattern: `let deadline = *p.deadline.get_or_insert(now + duration)`, then return a value if `time_ns >= deadline`, else `Block` (see `sleep_until`, `wait_timeout`).

Time: `time_ns` grows by 10 ns per instruction (`NS_PER_INSN`) and by jumps. The guest's wall clock is `realtime_base + time_ns`. A `sleep 3600` costs no real time.

Exit: `Sandbox::exit` closes the files, frees the memory, makes the process a zombie with a `wait4` status, orphans its children, and marks `SIGCHLD` pending for the parent. A zombie whose parent is gone is dropped by `step`. When the first process becomes a zombie, `finish` ends the command and discards every other process.

Signals: `pending` and `sigmask` are bit sets (bit `sig - 1`). `deliver_signals` handles one at a time, lowest first: ignore, end the process, or `enter_handler`. `enter_handler` pushes the registers and mask on `Process::saved`, sets up `a0..a2`, `sp`, `ra = TRAMPOLINE` and `pc`. `rt_sigreturn` pops. A blocked call interrupted by a handler returns `EINTR`, unless `SA_RESTART` is set and the call is not one of `pselect6`, `ppoll`, `nanosleep`, `clock_nanosleep`, `rt_sigsuspend`, `rt_sigtimedwait`.

## 8. Files

`OpenFile` is one open file description: a `FileKind` (`File`, `Dir`, `Dev`, `PipeRead`, `PipeWrite`, `Capture`), a position, the status flags and, for files and directories, the absolute path. A process's `fds` are `FdEntry { file: Rc<RefCell<OpenFile>>, cloexec }`.

All reads go through `file_read` and all writes through `file_write`. A pipe holds 64 KiB; a write of up to 4096 bytes is all or nothing; a write with no reader marks `SIGPIPE` pending and returns `EPIPE`. Standard input is a pipe filled with `ExecRequest::stdin` and no writer. Standard output and error are `Capture(1)` and `Capture(2)`, which append to `Sandbox::stdout` and `stderr` up to `Limits::output_bytes`.

Paths: `Fs::resolve(cwd, path, follow)` returns `Resolved { parent, name, ino: Option, path }`, where `path` is absolute with no `.`, `..` or links. `ino` is `None` if only the last component is missing. Inodes have no parent pointer; `..` is handled by the stack that `resolve` keeps, and a process's working directory is a path, not an inode. `resolve_at` in `sys.rs` adds the `dirfd` rule. `fd_alias` makes `/dev/stdin`, `/dev/stdout`, `/dev/stderr`, `/dev/fd/N` and `/proc/self/fd/N` name the caller's descriptors.

A directory is read by name, not by index (`OpenFile::dir_last`), so `rm -r` on a large directory does not skip entries.

`fstat` on a pipe reports a number unique to that pipe (`PIPE_INO` plus a counter). Programs compare device and inode numbers to tell whether two files are the same; BusyBox `diff` printed nothing when all pipes reported 0.

Durable form: `take_changes` returns the inodes changed and removed since the last call; `encode_inode`, `import_inode` and `forget` move single inodes; `snapshot` and `restore` move everything. `inode_mut` marks an inode changed, so use `inode` for reads. An inode with no name is kept while a process has it open (`Fs::open`, `Fs::close`); `close_all` runs when a command ends.

## 9. Host commands

`add_host_command(name, reads_stdin)` writes `/usr/local/bin/<name>` containing `#!/host/<name>` and records the name. `load_program` recognises that line and returns `Program::Host` if the name is recorded; otherwise the file is not executable. The process then has `host: Some(HostState)` and runs no instructions: `host_turn` moves it through `Stdin` (read standard input to its end, if asked), `Calling` (a `HostCall` is queued for `step` to return), and `Writing` (the answer goes to descriptors 1 and 2, honouring full pipes, then the process exits with the code).

`add_host_command` must be called again after the file system is restored: the file persists, the registration does not.

## 10. The Durable Object

`sandbox-cf` exports plain functions. Bytes pass through two buffers the module owns: the host calls `sb_input(len)`, writes at the returned address, then calls a function; results are read from `sb_output_ptr()` and `sb_output_len()`. Values are little-endian integers and byte strings prefixed with a `u32` length. Its only unsafe code is the `#[unsafe(no_mangle)]` attribute.

| Export | Does |
|---|---|
| `sb_init(memory_pages, processes, output_bytes, fs_bytes)` | Creates the sandbox from the snapshot in the input buffer |
| `sb_import(ino)`, `sb_forget(ino)`, `sb_loaded()` | Apply the stored rows on top of the image, then start tracking changes |
| `sb_host_command(reads_stdin)` | Registers the name in the input buffer |
| `sb_start()` | Starts the request in the input buffer; 0 or a negative error number |
| `sb_step(budget)` | 0 pending, 1 done, 2 host call (id, name, arguments, working directory, standard input), 3 waiting; the output buffer holds the result or the call |
| `sb_host_reply(id, code)` | Answers a host call with the output in the input buffer |
| `sb_changes()` | Leaves the changed and removed inodes in the output buffer |
| `sb_file_read()`, `sb_file_list()`, `sb_file_write(mode, now)`, `sb_file_remove(now)` | The file routes (specification §5.13): the path, or the path and the content, in the input buffer; 0 or a negative error number; refused (-11) while a command runs. The Worker calls `persist` after the two that change |

`worker/src/index.js` mirrors those encodings in `Writer` and `Reader`. **A change to the fields `sb_start` reads or `sb_step` writes must be made in both files.** After each command `persist` writes the changes in one `transactionSync`: changed inodes replace their rows in `inodes (ino, seq, data)` in chunks of 1 MB and leave `removed`; removed inodes lose their rows and enter `removed (ino)`.

The file system is not built in the constructor but by `ready()`, which every path that needs it awaits first (`exec`, `checkpointCreate`): it compares `sandbox_state.image` with `imageId()`, a digest a constructor cannot wait for, and if this object stored rows with another image, moves them to the present one first. `this.image` is `null` until then. `persist` and a restore write the identity (`recordImage`) in their transaction. `checkpointRestore` does not call `ready()`: a restore replaces the rows, and is the way back for a sandbox that could not be moved. Anything new that reads `this.vm` must await `ready()` first.

Moving rows to another image (specification §5.8) is `moveRows(oldBytes)`, called inside a transaction by `ready()` and by a restore of a checkpoint of another image. It uses the sandbox's own module: `vmLoad` with the old image and the rows, `sb_rebase_from` with the old image again (kept apart, to compare with), `sb_rebase` with the present image, which leaves the present image with the same changes made by path (`Fs::rebase` in `fs/rebase.rs`) and every difference from it marked as changed; `changes()` and `store()`, which `persist` also uses, then write those as the new rows. The module is left without host commands, so `load()` must follow, and does in both callers. The old image comes from the bucket (`Backups.image`, which checks its SHA-256), and gets there by the Worker's `keepImage(env)` after a command (in `ctx.waitUntil`, once for each start of the Worker), or with a backup. It is not done in the object: there, a wait followed by a storage write after a command of some seconds is answered with a reset (specification §7). The same rule holds for anything added to `exec`: after `run`, no `await` followed by a write. `LIMITS.fsBytes` is set from a measurement, not from arithmetic (specification §7, item 2): raise it only with a new one. `files()` reads `sb_fs_used` for the answer of `exec`. `execRoute` in the Worker gives each command an identifier (`guestRequest`, stored by `persist` as `last_exec`), and after a reset asks `execStored` whether the command's changes were stored, to run it again only when they were not. `this.moved` holds what `ready()` did until `takeMoved()` puts it in an answer as `rebased`. `view` loads a checkpoint on the image it was made with (`Checkpoints.imageOf`), so it is asynchronous. `Fs::rebase` walks directories with a list, not by recursion, and stops at a directory inside itself: stored rows are input that must not crash the module.

Checkpoints are in `worker/src/checkpoints.js`, which, like `tools.js`, does no I/O of its own: `Checkpoints` is given the database, a `transaction` function and a clock, so `worker/test/checkpoints.test.mjs` runs it under Node. `create` copies `inodes` and `removed` into `checkpoint_inodes` and `checkpoint_removed` with `INSERT … SELECT` (`insert`); `restore(id, image, reload)` replaces the stored rows with the copy and calls `reload` inside the same transaction, so a `reload` that throws leaves the rows as they were. In the object, `reload` is `load()`: `vmLoad` calls `sb_init` again, which drops the old sandbox and builds a new one in the same WebAssembly instance, then imports the rows and registers the host commands again. Four things must stay true:

- Every checkpoint action goes through `checkpointAction`, which runs it in `serial`, the queue commands run in. A restore in the middle of a command would replace the file system under its processes.
- A checkpoint copies the stored rows, not memory. That is the same thing only because `persist` runs at the end of every command; a change to the file system that is not followed by `persist` would be missing from a checkpoint and lost by a restore.
- `persist` calls `checkpoints.touch()` inside its transaction. Without it no automatic checkpoint is ever due.
- `load()` must leave nothing of the previous file system behind. Anything added to it that keeps state in the module or in the object (a cache, a registration) has to be rebuilt there.

A table added to the sandbox's database is not part of a checkpoint unless `insert`, `restore` and `erase` copy it too; `tool_calls` is deliberately left out. `imageId` is the SHA-256 of `base.img`, which `worker/build.sh` writes into `src/image.json` with the image's size; the image itself is read from the bucket by `imageBytes` when a file system is built (`ready`, `checkpointRestore`, `view`) and is not kept, and `load(bytes)` takes it as an argument; `Checkpoints` stores it with each checkpoint and gives it to the `reload` of a restore, which moves the rows if it is not the present image.

Automatic checkpoints: `exec` calls `checkpoints.automatic(image, autoOf(env))` before a command. It makes one if `checkpoint_state.changed` is set and the newest row with `auto = 1` is old enough, and erases all but the newest `keep` of those in the same transaction. `create`, `automatic` and `restore` clear `changed`.

Backups are in `worker/src/backups.js`: `Backups` is given the bucket, so the tests play R2 with a `Map`. `checkpoints.parts(id)` is a generator of byte sequences of about 8 MiB (records: kind, inode number, and for a row its `seq`, length and bytes), reading a row only when its part is built; `upload` stores each with its SHA-256 and the manifest last. The way back is `importBegin`, `importPart` for each part that `backups.parts` has checked, and `importEnd`: the parts go into `import_inodes` and `import_removed`, one transaction a part, and become a checkpoint in one last transaction, because a transaction cannot span the `await` of a download. The sandbox's name is not known inside the object: the route passes it to `checkpointCreate`, `checkpointRestore`, `checkpointDelete` and `backupList`. `folder` checks both the name and the identifier before they enter a key; do not build a key anywhere else.

Transfers are in `worker/src/transfers.js`: `Transfers` is given the bucket and builds every key in `key`, which checks both names. The outside routes (`transferRoute`) use it from the Worker itself and never call the Durable Object. The guest's command `transfer` (`transferCommand`) is the first host command that is given its standard input: `vmLoad` registers a name ending in `<` with `sb_host_command(1)`, and `run` reads the input after the working directory from what `sb_step` leaves for a host call. The object does not know its own name, so `exec` is passed it by the route and keeps it in `guestName` while the command runs.

Reading a checkpoint: `view(id)` makes a second `WebAssembly.Instance` and loads the base image and the checkpoint's rows into it with `vmLoad`, without host commands. `run(request, vm)` runs a command in it; `run` stores changes and answers host calls only when `vm` is the sandbox's own. `exec` with `checkpoint` uses it for a caller, `checkpointCommand` for the guest's `checkpoint ls` and `cat`, which run BusyBox by its own path with the arguments as they are, not through a shell. `run` returns output as bytes (`rawStdout`); `shown` turns it into text for the caller, and `checkpointCommand` passes the bytes on, so a file arrives unchanged. The view is not kept: each use builds a new one.

`worker/smoke/checkpoint.mjs <URL>` runs real commands against a running Worker in sandboxes of its own: it compares paths, modes, link targets and checksums before a checkpoint and after a restore, from a backup included. Start the Worker with `wrangler dev --local --port 8799 --var AUTO_CHECKPOINT_MINUTES:0.00001`, or the part on automatic checkpoints is skipped; `wrangler dev` keeps the bucket on disk under `.wrangler/state`. Run it after a change to `vmLoad`, `persist`, `run`, `checkpoints.js`, `backups.js` or the `Fs` functions they use (`import_inode`, `forget`, `take_changes`).

The Worker's `fetch` refuses any request without `Authorization: Bearer <SANDBOX_TOKEN>` (`authorized`); with no secret configured it refuses all of them.

Tools on other systems are in `worker/src/tools.js`, which does no I/O of its own: `Tools` is given the database and `fetch`, so `worker/test/tools.test.mjs` runs it under Node with providers played by the test (`node --test worker/test/*.test.mjs`). Access tokens arrive with a request as `grants`; `Sandbox.exec` checks them with `readGrants` and keeps them in `guestGrants` only while that command runs. The guest reaches the tools through the host command `tool` (`toolCommand`), the outside through `callTool`. To add a tool, add an entry to `TOOL_LIST`: its provider and capability, `kind`, a schema, and a `run` that calls `api(method, base, path, options)` with a constant `base`; arguments may reach only the path (through `segment`) and the query. Do not name a Durable Object method `connect` or `fetch`: the stub already has those. The browser tools (`BROWSER_TOOLS` in `tools.js`) need no grant: `Tools` is given `browser` (`browserOf` in `index.js`: the binding's `quickAction`, the hosts, the budget and the meter). Every action goes through `browse`, which checks the budget and adds the time used; every address through `pageAddress`. `browser_act` instead opens a session (`browserSession` in `index.js`, a small client for the Chrome DevTools Protocol over the binding's WebSocket) and runs its steps in `act`; the session is closed in a `finally`, because it is billed until then. `web_search` (`SEARCH_TOOLS`) is given `search` (`searchOf`: `websearch`, which calls `env.AI.websearch`, the budget, the meter). `Meter` is a second Durable Object class with one instance, named `browser`, so that all sandboxes share one count; it keeps one sum per month and kind (`browser` in milliseconds, `search` in requests). A result may carry `binary` (a picture) or `plain` (text): `toolCommand` writes those to the guest as they are, `callTool` turns `binary` into `png_base64` and drops `plain`. `wrangler dev` would run the browser binding against a local Chrome; the tests play it instead. `worker/fake` is a Worker that plays GitHub and Google and keeps a dump of what it receives; the `test` environment of `wrangler.toml` binds it as `FAKE_PROVIDERS`, and `fake/check.mjs` runs the checks. No other deployment has that binding.

`worker/build.sh` builds `worker/src/sandbox_cf.wasm`, `worker/base.img` and `worker/src/image.json` (the image's identity and size, all the Worker bundles of it); `worker/put-image.sh <URL>` puts the image in the bucket of a Worker, also of a local `wrangler dev`, once for each place it keeps its state (specification §5.9). The image is BusyBox with `assets/packages/root` copied over it (`--overlay`), which `scripts/fetch-packages.sh` makes. The three files are ignored by git and must be rebuilt after a change to the Rust code. Any change to the image, a rebuilt package included, gives it a new identity, and sandboxes that stored files with the old one are then moved to it at their next command (specification §5.8). `worker/smoke/rebase.sh` tries that on a copy of `worker/` with a second image, with a bucket of its own, without touching `worker/base.img`. `--overlay` copies files and symbolic links; a hard link becomes a second copy, so check a package for hard links before adding it.

Stopping `wrangler dev` can leave its `workerd` child running and holding the port. A later `wrangler dev` then fails with "Address already in use", while requests still reach the old process. Check the listener's process id before concluding that a restart happened.

## 11. Recipes

**Add a system call.** Find its number in the RISC-V 64 (generic) table. Add an arm to `dispatch`, or a method on `Sandbox` for anything long. Read guest memory with `p.mem.read_*` and `path_arg`; return `Err(Errno::X.into())` for errors. If it can block, follow §7. Add a line to a test in `tests/busybox.rs` that makes a BusyBox applet use it. Structure layouts are those of the generic 64-bit ABI: check each offset against the kernel's headers, as `Stat::bytes` does.

**Find why a program fails.** Run it with `--trace`: one line per system call, as `[pid] number(arguments) = result`, and a line for an illegal instruction with its encoding and address. `--stats` lists the numbers of the calls that returned `ENOSYS`. An `Illegal instruction` message from the shell means `exec` is missing an instruction or decodes one wrongly; disassemble the address with `llvm-objdump -d --mattr=+m,+a,+f,+d,+c`.

**Try an Alpine package.** Download the `.apk` files of the package and its dependencies for `riscv64` (they are gzip tar archives), unpack them into one directory, and run `sandbox-cli … --overlay <dir> '<command>'`. A dynamically linked program needs the `musl` package for its loader. Leave out `coreutils` unless its dependencies are there too, as its programs come before BusyBox's in `PATH`.

**Change the interpreter loop.** Record `--stats` for a few commands first. Afterwards the output and the instruction counts must be identical, natively and under `wasmtime`; only the time may change.

**Write a test.** `sh(cmd)` runs a command in a new sandbox and requires exit code 0, empty standard error and no unknown system call. Use `run(&mut sandbox, cmd)` to look at the status and standard error yourself. The BusyBox shell prints `Terminated` on standard error when a job is killed.

## 12. What is missing

Stated in full in the specification, §3.4, §5 and §7. In short: threads, sockets, terminals, named pipes, shared mappings, interval timers, most of `/proc`, enforcement of page protections and of file permissions, and fuzzing. What was run on Cloudflare, and what Cloudflare does differently from local `workerd`, is in the specification, §7.
