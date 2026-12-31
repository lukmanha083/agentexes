# Sandbox specification

**Component:** sandbox — a place for an agent's shell commands to run
**Status:** First working version, 16 December 2026. It runs shell commands, gives them tools on other systems, a browser and web search (§9), and keeps checkpoints of its file system, with backups in object storage (§5.1 to §5.5). Its image holds BusyBox, bash, jq and git (§5.6), and files are handed to and from other systems as transfers (§5.7). A sandbox is moved to a changed image by path (§5.8). It is deployed on Cloudflare as the Worker `agentexes-sandbox` (deleted with its stored sandboxes and deployed again on 16 December 2026), with the R2 bucket `agentexes-sandbox-backups`. Not yet part of the agentexes repository.
**Inspired by:** [unkernel](https://github.com/pithings/unkernel), which compiles the Linux kernel to WebAssembly.

Markers used below: **Measured** (a number taken from a run), **Verify** (a platform fact not yet checked), **Later** (decided against for now).

---

## 1. Purpose

An agent needs a shell: `ls`, `grep`, `sed`, `git`, a short script. Giving each agent a Container costs a cold start of seconds and a machine per agent. The sandbox gives it a shell inside the Durable Object that already holds the agent, with a file system that survives eviction, in a 240 KiB WebAssembly module.

It is for short, I/O-shaped commands. Heavy computation still goes to a Container (RAVM specification §12.3); the sandbox and a Container are reached the same way, through an asynchronous host call with a capability.

## 2. Decisions

| # | Decision | Reason |
|---|---|---|
| S1 | No guest kernel: the sandbox answers Linux system calls itself | The Linux kernel is GPL-2.0, large, and wants threads and run-time code generation that a Durable Object does not have |
| S2 | Guest programs are RISC-V 64 (RV64GC) Linux binaries, run by an interpreter | The instruction set is small; Alpine and Debian ship it; an interpreter needs no run-time compilation, which Workers forbid |
| S3 | `sandbox-core` is `no_std` + `alloc`, without `unsafe`, clocks, randomness or I/O | The same rule as `ravm-core`: it runs natively, under Wasmtime and in a Durable Object, and gives the same result in each |
| S4 | Time is virtual: it advances with the instructions run | A command's result depends only on the request, the file system and the seed |
| S5 | One command at a time per sandbox; processes do not outlive their command | Only the file system needs to be durable; no process state is stored |
| S6 | The file system is the durable state, stored one inode per row | Fits the Durable Object's SQLite; a command's changes are one transaction |
| S9 | A checkpoint is a copy of the stored rows, kept in the same Durable Object | The rows are already the difference from the base image, so a checkpoint is small, is made inside SQLite, and needs no new format |
| S7 | The host's tools appear to the guest as executables ("host commands") | The agent composes tools with pipes like any other program; the host checks what each may do |
| S8 | No threads, no sockets, no terminals | Not needed for a shell tool; each is a large addition |

## 3. Structure

```
            ┌──────────────────────────── sandbox-core ───────────────────────────┐
 request ──▶│ Sandbox (kernel.rs)  processes, scheduler, signals, host commands   │──▶ result
            │   ├─ sys.rs   system calls                                          │
            │   ├─ cpu.rs   RV64GC interpreter        ├─ mem.rs  pages, copy on write
            │   ├─ elf.rs   program loader            └─ fs.rs   inodes, durable form
            └──────────────────────────────────────────────────────────────────────┘
 sandbox-cli: native and WASI runner      sandbox-cf: C interface for JavaScript ──▶ worker/ (Durable Object)
```

### 3.1 Interpreter (`cpu.rs`)

RV64IMAFDC with Zicsr and Zifencei. Each instruction is decoded once into a 64-bit slot (kind, registers, immediate) kept beside its page; the common integer, load, store and branch instructions run from the slot, the rest through a general path. A write to a page drops its decoded slots. The slots of a page are 16 KiB, four times the page, and no part of the guest's memory limit: a sandbox keeps them for 1,024 pages at most (16 MiB, `Limits::code_pages`), and with more pages run than that, those run longest ago are decoded anew when the run comes to them again. What that costs was measured natively with a shell loop and `seq | awk`, which run about 100 pages, 6,084 million instructions and the same output at every limit: 60 s with room for all of them and for 100, 63 s for 60, 70 s for 30, 127 s for 10 and 194 s for none; so a limit somewhat under what a command runs costs a few per cent, and one far under it two to three times. Python with a dozen modules of its library ran 492 pages, a commit of `git` 393 and a pipeline of BusyBox about 100 (measured natively, 31 December 2026), so the limit changes nothing for these; without it a program that ran code on every page of its 48 MiB would have held 192 MiB of slots beside them.

Floating point uses the host's IEEE operations and `libm`. Arithmetic always rounds to nearest-even and does not set the exception flags; conversions to integers honour the rounding mode. Every NaN produced is the canonical one. **Later:** the other rounding modes and the flags, if a program is found that needs them.

### 3.2 Memory (`mem.rs`)

A 4 GiB address space of 4 KiB pages in a two-level table. Pages and second-level tables are reference-counted: `fork` copies 1024 pointers, and a page is copied on its first write. A page inside a mapping is created on first use. Every live page counts against one budget per sandbox, so the memory limit is exact.

Page protections are not enforced: a mapped page can be read, written and executed. A guest can damage only itself; the boundary of the sandbox is the interpreter, not the page table.

### 3.3 Processes (`kernel.rs`)

Processes take turns of 20,000 instructions, in order of process id. A system call that cannot finish (an empty pipe, a child that has not exited) leaves the process blocked and is tried again on each of its turns. When no process can run, time jumps to the earliest deadline; if there is none, the command ends as a deadlock.

`fork` and `vfork`-style `clone` copy the process. `clone` with `CLONE_THREAD` fails with `EAGAIN`.

Signals: handlers, masks, `SA_RESTART`, `SA_NODEFER`, `SA_RESETHAND`, `rt_sigsuspend`, `rt_sigtimedwait`, process groups for `kill`. A handler returns through a page the loader maps. The registers saved for a handler are kept by the sandbox, not on the guest's stack, so a handler that reads its `ucontext` sees zeros. Stop signals are ignored: there is no job control.

### 3.4 System calls (`sys.rs`)

Answered with real behaviour: files and directories (`openat`, `read`, `write`, `readv`, `writev`, `pread64`, `pwrite64`, `lseek`, `sendfile`, `getdents64`, `newfstatat`, `fstat`, `statx`, `statfs`, `mkdirat`, `unlinkat`, `renameat2`, `linkat`, `symlinkat`, `readlinkat`, `faccessat`, `fchmod*`, `fchown*`, `utimensat`, `truncate`, `ftruncate`, `fallocate`, `chdir`, `fchdir`, `getcwd`); descriptors (`close`, `dup`, `dup3`, `fcntl`, `pipe2`, `ppoll`, `pselect6`, `close_range`, some `ioctl`); memory (`brk`, `mmap`, `munmap`); processes (`clone`, `execve` including `#!`, `wait4`, `exit`, `exit_group`, `kill`, `tkill`, `tgkill`, `setpgid`, the `get*id` family); signals (`rt_sigaction`, `rt_sigprocmask`, `rt_sigpending`, `rt_sigsuspend`, `rt_sigtimedwait`, `rt_sigreturn`); time (`clock_gettime`, `clock_nanosleep`, `nanosleep`, `gettimeofday`, `times`); and `uname`, `sysinfo`, `getrandom`, `prlimit64`, `getrusage`, `umask`.

Accepted and ignored: `mprotect`, `madvise`, `fsync`, `flock`, the `set*id` family, `setitimer`, `prctl`, `sigaltstack`.

Refused: the socket calls (`EAFNOSUPPORT`), `mremap` (`ENOMEM`, so the caller maps anew), everything else (`ENOSYS`). A command's result lists the numbers of the unimplemented calls it made.

Every process is root. Permission bits are stored and reported; only the execute bit is checked, by `execve`.

Not there, and missed by some programs: `/proc` beyond `/proc/self/exe`, `/proc/self/fd` and a `/proc/mounts` file; named pipes; `MAP_SHARED` (treated as private); interval timers.

### 3.5 File system (`fs.rs`)

A tree of inodes in memory: files, directories, symbolic links, hard links, four character devices. A quota bounds the bytes of file content. The file system records which inodes changed and which were removed since it was last asked; an inode encodes to bytes and back.

### 3.6 Host commands

`Sandbox::add_host_command("http-get", ..)` creates `/usr/local/bin/http-get`. A process that executes it runs no instructions: the sandbox hands the host its name, arguments, working directory and (if asked for) standard input, the host answers with standard output, standard error and an exit code, and the process writes those out and exits. Other processes run meanwhile. Only registered names work: a file that names another is not executable.

This is where capabilities are enforced. The Worker's `http` asks only hosts listed in `ALLOWED_HOSTS` (§5.11).

## 4. Limits of a sandbox

| Limit | Default | When reached |
|---|---|---|
| Instructions per command | Set by the request | The command ends with status `timeout` |
| Guest memory, all processes | 64 MiB (48 MiB in the Worker) | The process that asked is ended, as by the kernel's out-of-memory killer |
| Processes | 64 | `fork` fails with `EAGAIN` |
| File content, the image's counted in | Set by the image (in the Worker the image's 27.0 MiB and 14 MiB of a sandbox's own, 41 MiB together; §5.9 and §7, item 2) | `ENOSPC`. Every answer of `exec` says how full it is: `"files": {"used": n, "limit": m}`, in bytes |
| Output of a host command | What its standard output takes | If it cannot be written (the sandbox is full), the command exits with 1 and says `write error: No space left on device`. Until 17 December 2026 the output was dropped and the command exited with 0 |
| Standard input of a host command | 16 MiB | The command is given a little more than the limit, and refuses it (`transfer put`: "holds at most 16 MiB"). Until 16 December 2026 input over 8 MiB was cut off without a word |
| Captured output | 1 MiB per stream | The rest is dropped, and the result says so |
| A file read or written from outside (§5.13) | 16 MiB a request | `too_large` (413); a write past the sandbox's room `no_room` (507) |
| Requests of a guest to other systems (§5.11) | 32 a command; an answer of 8 MiB, a body of 1 MiB, 20 s | The command `http` exits with 1 and says which |
| The store (§5.14) | 1024 MiB and 1000 objects a sandbox; 8 MiB a `store get`; 64 MiB read by one command | `store_full` (507), `too_many_stored` (409); the command exits with 1 |
| Checkpoints; transfers | 16 a sandbox, each with a backup; 32 a sandbox of 16 MiB, deleted after 7 days | `too_many_checkpoints`, `too_many_transfers` (409), `too_large` (413) |
| Open files per process | 1024 | `EMFILE` |

A fault in a guest program (an invalid instruction, an unmapped address) ends that process with the signal Linux would send. Nothing a guest does should make `sandbox-core` panic by design; this is **not yet fuzzed**.

## 5. In a Durable Object

One Durable Object is one sandbox. `worker/src/index.js` instantiates the module, loads the base image (BusyBox, bash, jq, git and Python, 27.0 MiB, read from the bucket; §5.6, §5.9), and applies the rows this object has stored on top of it. It does so at the first request that needs the file system, not when the object starts.

| Table | Row |
|---|---|
| `inodes (ino, seq, data)` | An inode that differs from the base image, in chunks of at most 1 MB |
| `removed (ino)` | An inode of the base image that was removed |

After each command the changed and removed inodes are written in one transaction. A command runs to its end without a return to the event loop, except while a host command is carried out: until it ends the object hears no other request, and a deployment cannot cut it short. Until 16 December 2026 it returned to the event loop every 20 million instructions, which on Cloudflare lost the first long command of a new object (§7).

The stored rows refer to inode numbers of the base image, so they are valid only with the image they were made with. A sandbox records the image's hash with its rows (§5.6), and so does a checkpoint (§5.1); a backup keeps the image it needs (§5.2). On another image the rows are not used as they are: the sandbox, the checkpoint or the backup is moved to it by path (§5.8).

The file system is held in memory as well as in SQLite, so its size is bounded by the isolate's 128 MB, not by SQLite's 10 GB. **Later:** load file content from SQLite on first use.

### 5.1 Checkpoints

A checkpoint keeps the file system of a sandbox as it is between two commands, so that it can be put back later: before an agent tries something it may want to undo, or to return to a known state between tasks. A checkpoint a caller makes also has a backup in object storage, which outlives the sandbox (§5.2). The sandbox makes checkpoints of its own as well (§5.3), and old files can be read without restoring (§5.4).

| Request | Does |
|---|---|
| `POST /<name>/checkpoint` `{"name": "..."}` | Makes a checkpoint, and its backup; `name` is optional, at most 100 characters, and need not be unique. Answers `{"ok": true, "checkpoint": {"id", "name", "created", "inodes", "bytes", "auto", "backup"}}` |
| `GET /<name>/checkpoints` | The checkpoints, oldest first; `automatic` (the interval in minutes and the number kept) and `backups` (whether there is a bucket) |
| `POST /<name>/restore` `{"id": 1}` | Puts that checkpoint's file system in the place of the present one |
| `POST /<name>/restore` `{"backup": "...", "from": "<name>"}` | The same from a backup, of this sandbox or of another (§5.2) |
| `GET /<name>/backups` | The backups the bucket holds under this name |
| `DELETE /<name>/checkpoint?id=1` | Deletes a checkpoint and its backup; the file system is not touched |
| `POST /<name>/exec` `{"cmd": "...", "checkpoint": 1}` | Runs the command on the checkpoint's file system (§5.4) |

A checkpoint is a copy of the rows of `inodes` and `removed` under a number (decision S9):

| Table | Row |
|---|---|
| `checkpoints (id, name, created, image, inodes, bytes, auto, backup)` | A checkpoint: the time it was made in milliseconds, the SHA-256 of the base image, the number of inodes and bytes it holds, whether the sandbox made it, and the identifier of its backup |
| `checkpoint_inodes (id, ino, seq, data)` | Its copy of `inodes` |
| `checkpoint_removed (id, ino)` | Its copy of `removed` |
| `checkpoint_state (key, value)` | `changed`: whether the file system differs from the last checkpoint made or restored |

Rules:

- **Size.** A checkpoint holds what differs from the base image, not the whole file system: a sandbox that has written 2.5 MB has checkpoints of 2.5 MB. The copy is made by SQLite and does not pass through the Worker's memory. Each checkpoint is a full copy of that difference; two checkpoints share nothing.
- **Restoring** replaces the stored rows in one transaction and builds the file system in memory again from the base image and those rows, as a start of the object does. If that fails, the transaction is undone and memory is built again from the rows as they were. The checkpoint is kept, and so are all others: a sandbox can go back to an older checkpoint and then forward to a newer one. What the sandbox held and no checkpoint has is lost: make a checkpoint first if it may be wanted.
- **Order.** Checkpoint requests take their turn with commands (decision S5): a restore asked for while a command runs happens after it.
- **Numbers** are per sandbox, start at 1 and are not given again after a deletion, so a caller that kept an old number cannot restore something else by it.
- **Limit.** 16 checkpoints made by callers a sandbox; the seventeenth is refused (`too_many_checkpoints`, status 409) until one is deleted. With the file system's 32 MiB that is under 1 GB of the database's 10 GB. Automatic checkpoints are counted apart (§5.3).
- **Base image.** A checkpoint keeps the identity of the image it was made with, because its rows name inodes of that image. One made with another image than the present is read on its own image, and moved to the present one when it is restored (§5.8).

Not in a checkpoint:

- Processes. There are none between two commands (decision S5), so there is no running state to keep.
- The record of tool calls (`GET /<name>/calls`), which is a log and is not rewound.
- Anything a command did on another system: a message sent, a row appended to a sheet, a form submitted. Restoring does not undo it.

### 5.2 Backups

A checkpoint in the sandbox's database is an undo, not a backup: it is lost with the Durable Object, as every stored sandbox was when the Worker was deleted on 16 December 2026. With the R2 bucket `BACKUPS` bound (`worker/wrangler.toml`), every checkpoint a caller makes is also written to the bucket, and its record carries the identifier in `backup`. Without the binding checkpoints work as before and `backup` is `null`.

| Object | Content |
|---|---|
| `sandboxes/<name>/<backup>/part-00000` … | The checkpoint's rows, in parts of about 8 MiB |
| `sandboxes/<name>/<backup>/manifest.json` | Name, time, size, the SHA-256 of the base image, and each part's size and SHA-256 |
| `images/<sha256>.img` | The base image the backup was made with, stored once |

- **The identifier** is random, not the checkpoint's number: a sandbox that lost its database starts numbering at 1 again and must not write over what the bucket holds.
- **Whole or not at all.** The manifest is written last, and a backup without one is not listed. A failed upload removes its parts, leaves the checkpoint in the sandbox, and is reported as `backupError` in the answer.
- **Checked.** Each part is stored with its SHA-256 and compared with it when read; a part that is missing or differs is refused (`invalid_backup`, status 502) and nothing is taken in. Fly.io's Sprites lost the ability to checkpoint on some machines when metadata and stored chunks disagreed; here the rows of a checkpoint are written in one SQLite transaction, and a backup is not believed without its digests.
- **Restoring a backup** (`{"backup": "..."}`) uses the checkpoint in the sandbox if it is still there. Otherwise the parts are fetched and become a checkpoint of the sandbox, which is then restored. A sandbox that lost its database gets its files back this way: `GET /<name>/backups`, then restore one.
- **From another sandbox** (`"from": "<name>"`): the same, with the other sandbox's backup. This makes a copy of a sandbox ("fork"): the two share nothing afterwards, and the backup stays the other sandbox's. Every caller holds the one token of the deployment, so any caller can read any sandbox's backups, as it can run commands in any sandbox.
- **Deleting** a checkpoint deletes its backup. The base image is kept.
- **Base image.** A backup made with another base image is listed with `"moves": true`, and restoring it moves it to the present image (§5.8). The image it needs is in the bucket, at `images/<SHA-256>.img`. (`"usable"` is always `true`; it is from the time when such a backup was refused.)
- **Cost.** R2 bills what is stored and each request. A sandbox holds at most 16 backups of at most the size of its file system, written in parts of 8 MiB: at most about 650 MiB and a few requests a checkpoint. Automatic checkpoints have no backup. **Verify:** the bill.

### 5.3 Automatic checkpoints

Before a command, the sandbox makes a checkpoint itself if the file system has changed since the last checkpoint made or restored, and the last automatic one is at least `AUTO_CHECKPOINT_MINUTES` old (10; 0 turns them off). The answer of that command carries its number as `autoCheckpoint`. It holds the files as they were before the command, so a command that broke something can be undone without anyone having planned for it.

Automatic checkpoints have `"auto": true`, no name and no backup. The newest `AUTO_CHECKPOINT_KEEP` (4) are kept and older ones deleted; they do not count against the limit of 16, and a caller's checkpoints are never deleted this way. They can be restored, read and deleted like any other.

The cost is rows written to the Durable Object's database: one copy of the difference from the base image, at most every 10 minutes and only after a change.

### 5.4 Reading a checkpoint

Old files can be read without restoring, as on Sprites, where the last checkpoints are mounted read-only. Here a checkpoint is not mounted, because a mounted copy would count against the file system's 32 MiB and be stored again. Instead a second file system is built from the base image and the checkpoint's rows, used, and dropped:

- **From a guest program**, the host command `checkpoint` (decision S7): `checkpoint` lists the checkpoints, `checkpoint ls ID [PATH]` lists a directory, `checkpoint cat ID PATH...` prints files. It composes like any program: `checkpoint cat 3 /etc/hosts | diff - /etc/hosts`, or `checkpoint cat 3 notes.txt > notes.txt` to take one file back. A file of more than 8 MiB is refused, not cut short. A guest cannot make or restore a checkpoint: a restore would replace the file system under the command that asked for it.
- **From outside**, `exec` with `"checkpoint": 1` runs any command on that file system. Nothing the command changes is kept, neither in the checkpoint nor in the sandbox, and it has no host commands (`tool`, `http-get`, `checkpoint`).

The second file system has 16 MiB of guest memory. While it exists the isolate holds two file systems. **Measured** on Cloudflare with a full file system (§7, item 2).

### 5.5 What was measured

**Measured** on local `workerd`, 16 December 2026, by `worker/smoke/checkpoint.mjs` (13 checks): a checkpoint of a 2.5 MB file in three rows, a symbolic link, a changed mode, a changed and a removed file of the base image (7 inodes, 2,505,109 bytes); after changing, adding and removing files, a restore gave back the same paths, modes, link targets and contents; new files made after a restore did not collide with restored ones; a restore asked for during a running command happened after it; the guest's `checkpoint` command read text, a 2.5 MB file byte for byte, and refused a 9 MB one; a command run on a checkpoint left it and the sandbox unchanged; a second sandbox restored the first one's backup and then went its own way; an automatic checkpoint was made before a command that followed a change, restored, and pruned to 4; the refusals above. By hand: the checkpoints, and the file system a restore left, were read back unchanged after a restart of the runtime; and after the Durable Object's database was deleted with the bucket kept, the sandbox came back empty, listed its backup, and a restore gave back its files with the same checksum.

**Measured** on Cloudflare with the R2 bucket, 16 December 2026: the same 13 checks pass, once each sandbox has been through the reset of a new object (§7). With 10 MB in one file and 300 small files (303 inodes, 10,015,206 bytes), timed at the client: a checkpoint with its backup 2.2 s; a command on the checkpoint, with two file systems in the isolate, gave the same checksum; a new sandbox restored the backup from the bucket in 1.4 s and held the same files.

The time and the memory a checkpoint, a backup, a view and a restore take with a full file system were measured later (§7, item 2). **Verify:** a deployment without the bucket, which was not run; the bill for R2.

**Later:** checkpoints that share unchanged rows; restoring a backup made with another base image; backups of automatic checkpoints.

### 5.6 The image

A guest program cannot install a program: there are no sockets (decision S8), and what it fetches through the Worker (`http`, §5.11) is data. What an agent is to run must be in the image a sandbox starts from; a Python package without compiled parts is the exception (§5.10, §5.12). `scripts/fetch-packages.sh` fetches Alpine's RISC-V 64 packages, each checked against a pinned SHA-256, and `worker/build.sh` copies them into the image:

| Program | Version | Note |
|---|---|---|
| BusyBox | 1.37 | The shell `/bin/sh` and about 300 applets |
| bash | 5.2.37 | With readline and ncurses |
| jq | 1.8.2 | |
| git | 2.49.1 | Without the programs that reach a server (`clone`, `fetch` and `push` over HTTP): they need sockets, and their libraries are 9 MiB. `/etc/gitconfig` sets the branch `main` and the author `agent <agent@sandbox.invalid>`, which `git config --global` overrides |

Until 16 December 2026 the image was without Python and bundled with the Worker (since then: §5.9); what follows was measured with that image. It was 8.1 MiB (8,545,427 bytes); the Worker's bundle with it 8.7 MiB, 4.6 MiB compressed. **Measured** on local `workerd`, 16 December 2026, by `worker/smoke/packages.mjs` (5 checks): a bash script with associative arrays, functions and process substitution (4 million instructions); jq filtering and building JSON (25 million); git with two branches, a merge, a diff and `fsck` (23 million); the repository intact after a checkpoint was restored over a damaged one; the three in one pipe; `git clone` of an address failing with git's own error. **Measured** on Cloudflare the same day, with this image deployed: the same 5 checks pass, with the same instruction counts; the checkpoint smoke test passes on it (13 checks); a sandbox that had stored files with the BusyBox image answered `image_changed` with status 409.

**The image's identity.** The identity of an image is the SHA-256 of its file. Stored rows name inodes by number, and numbers belong to one image, so rows put on another image would land on the wrong files. Therefore:

- A sandbox records the identity with its rows (`sandbox_state`), at every command that stores something and at every restore.
- A sandbox that has stored rows and finds another image is moved to it before its next command (§5.8).
- A sandbox that cannot be moved refuses commands and new checkpoints with `image_changed` (status 409): one with no record of its image (rows stored before 16 December 2026), one whose old image is not in the bucket, and one in a deployment without a bucket. Its checkpoints can still be listed and deleted, and it becomes usable again by restoring a checkpoint or a backup, for instance another sandbox's (`"from"`), which replaces its rows.
- A sandbox that has stored nothing takes whatever image the Worker has.

An image large enough for Python, the memory budget and the boundary to a Container are planned in `contracts/01-images.md`. **Measured** on local `workerd`, before sandboxes could be moved: a sandbox with a file and a checkpoint made on the BusyBox image refused commands, a new checkpoint and the restore of its checkpoint on the new image, listed its backup as not usable, and worked again after restoring a backup of a sandbox made on the new image.

### 5.7 Transfers

A sandbox cannot do everything: work that needs sockets, threads, a compiler or much memory goes to a Container, which the platform starts (contract 01, §8). The two exchange files as **transfers**. A transfer is one named object in the bucket `BACKUPS`, at `transfers/<name of the sandbox>/<name>`; by convention it is a gzip tar archive, which every Linux can read and which a guest makes and unpacks with BusyBox `tar`.

| Side | Request | Does |
|---|---|---|
| A guest program | `transfer put NAME` | Stores its standard input as the transfer `NAME` |
| | `transfer get NAME` | Prints it |
| | `transfer`, `transfer rm NAME` | Lists them (name, bytes, time); deletes one |
| Outside | `PUT /<name>/transfer?name=NAME` | Stores the body of the request |
| | `GET /<name>/transfer?name=NAME` | Its bytes |
| | `GET /<name>/transfers`, `DELETE /<name>/transfer?name=NAME` | Lists them; deletes one |

```
tar -czf - -C /work project | transfer put project.tgz       # in the sandbox
transfer get result.tgz | tar -xzf - -C /work                # in the sandbox, later
```

Rules:

- **Names** are 1 to 64 letters, digits, `_`, `.` and `-`, and do not start with a dot or a dash: a name is neither a path nor an option of a command. A second transfer of a name takes the place of the first.
- **Limits.** 16 MiB a transfer (`too_large`, status 413), because it passes through the object's memory whole; 32 transfers a sandbox (`too_many_transfers`, status 409). The number is held against the transfers in the bucket and those on their way there, one put after another: every put of a sandbox, from a command or from outside, is admitted by one object of the sandbox's name (`Puts` in `index.js`, `worker/src/gate.js`), which stores nothing, so that puts at the same time cannot all take the last place. A put counts until it has ended; one whose writer was lost counts for 30 minutes more, and a put under way says every 10 minutes that it is. If that object is lost under a put, the put's writer has the object that follows count it again, without the look, since it is under way. The store's bounds (§5.14) are held the same way. A Container's puts (`cloudflare/runtime/src/files.ts`) do not pass that object and are checked each on its own.
- **Not the sandbox's state.** A transfer is not in a checkpoint or a backup, is not rewound by a restore, and is not deleted with anything. It stays until it is deleted, or until the bucket expires it: the bucket `agentexes-sandbox-backups` has the lifecycle rule `expire-transfers`, which deletes objects under `transfers/` 7 days after they were written (set on 16 December 2026 with `wrangler r2 bucket lifecycle add agentexes-sandbox-backups expire-transfers transfers/ --expire-days 7`). The rule belongs to the bucket, not to the Worker: a new bucket needs it again, and local `wrangler dev` has none. A transfer that must live longer is written again. Checkpoint backups and images are under other prefixes and never expire. **Verify:** that an object is gone after 7 days; R2 applies such rules within about a day of the date.
- **Access.** The outside routes need the Worker's token, like every route, and do not pass through the sandbox's Durable Object: they work while the sandbox runs a command. A guest reaches only the transfers of the sandbox it runs in. A caller with the token reaches those of any sandbox, as it can run commands in any.
- **What comes in is data.** The sandbox does not look into a transfer. An archive from elsewhere is unpacked by the guest's `tar` inside the sandbox, where a path that leaves the directory can reach only the sandbox's own files.

**Measured** on local `workerd` and on Cloudflare, 16 December 2026, by `worker/smoke/transfer.mjs` (5 checks), which plays the Container: a directory with a script, a symbolic link, a mode and 1.5 MB of random bytes was packed in the sandbox and handed out; outside, the host's `tar` unpacked it with the same checksum, a file was changed and one added, and the result handed back; the sandbox unpacked it and held it in the next command; one file was read from the archive without unpacking the rest; the refusals above; deletion from either side. On Cloudflare also: 20 of 20 new sandboxes kept a first command that fetched a transfer, computed and wrote (§7).

### 5.8 Moving to a new image

When the Worker is deployed with a changed image, every sandbox still has rows that name inodes of the old one. Such a sandbox is **moved**: what it did to the old image is found by path and done again in the new one (`Fs::rebase` in `crates/sandbox-core/src/fs/rebase.rs`; contract 01, §5, where it is called a rebase).

| The sandbox | The new image has at that path | Afterwards |
|---|---|---|
| Added a file, link or device | Nothing, or anything | The sandbox's |
| Added a directory | Nothing | The directory, with what the sandbox put in it |
| Added a directory | A directory | One directory with the sandbox's mode: the image's entries, and the sandbox's, which win by name |
| Changed the content, mode or owner of a file of the old image | The same file, changed or not, or nothing | The sandbox's whole file |
| Removed a path of the old image | Anything | Removed |
| Changed something in a directory of the old image | No such directory | The directory is made for the sandbox's changes, and holds nothing else |
| Made a file where the old image had a directory, or the reverse | Anything | The sandbox's |
| Did not touch a path | Anything, or nothing | The new image's: a program is updated, a new one appears, a dropped one is gone |

Rules:

- **What counts as touched** is decided by comparing with the old image, not by which rows are stored: a file written again with the content it had is not a change, and gets the new image's version. Times alone are not a change.
- **Whole files.** A file whose mode alone the sandbox changed keeps its old content with the new mode; the new image's content for it is not taken.
- **Names of one file.** Two names of a file the sandbox made are one file afterwards. A second name the sandbox gave to a file of the image becomes a file of its own, with the content the image's file had.
- **When.** Before the first request that needs the file system (a command, a new checkpoint), in the transaction that replaces the rows; if anything fails, the rows stay as they were and the request is refused with `image_changed`. The answer of that request carries `"rebased": {"from": "<old identity>", "to": "<new identity>", "paths": n}`, where `n` counts the paths carried over; later answers do not.
- **Undo.** The sandbox as it was is first kept as an automatic checkpoint named "before the move to a new image". It is of the old image, and counts among the automatic checkpoints, of which the newest few are kept (§5.3).
- **Checkpoints and backups are not moved with the sandbox.** Each keeps the identity of its image. Reading one (`checkpoint ls`, `checkpoint cat`, `exec` with `"checkpoint"`) builds it on its own image, so it shows what was there, with the old image's programs. Restoring one moves a copy of its rows to the present image, by the same table, and the answer of the restore carries `"rebased"`; the checkpoint itself stays as it was made, and so does a backup.
- **The old image must be had.** It is read from the bucket, at `images/<SHA-256>.img`, and checked against that name. The Worker puts its image there after a command, once for each of its starts (`keepImage`; not the sandbox's object, §7), and a backup has always done so. A deployment without a bucket cannot move sandboxes.
- **Room.** If the sandbox's files do not fit beside the new image (its own share is 14 MiB since the image holds Python, and was 24 MiB before; §5.9), the move fails with `image_changed` and nothing changes: such a sandbox answers no command until files are taken out of it by restoring a smaller checkpoint. **Later:** contract 01, steps I3 and I4, takes the image out of that quota.
- **Memory.** A move holds the old image, the sandbox's file system and the new image in the module at once, and then the sandbox's rows as they are written. For a sandbox near its quota that is more than a command needs. **Measured** on Cloudflare: a sandbox with one file of 15 MB was moved, with the same checksum. One of 30 MB could not be made in the first place, and the quota now stops a file at 25 MB (§7, item 2).

**Measured** on local `workerd`, 16 December 2026, by `worker/smoke/rebase.sh` (8 checks in two halves), which starts the Worker on the present image, then on a second one with a file added, `/etc/gitconfig` changed and `jq` dropped: a sandbox with a git repository of two commits, a link, a file of mode 600, 1.2 MB of random bytes, a changed `/etc/hostname` and a removed `/bin/unzip` answered its first command on the second image with `"rebased"` (38 paths) and its second without; all of it was there, and `git fsck` passed with the second image's git; the added file was there, `/etc/gitconfig` was the second image's, `jq` was not found; a checkpoint of the first image was read as it was, and a command on it ran the first image's `jq`; restoring it gave the earlier state on the second image, twice; its backup was restored into another sandbox. By hand: a sandbox that had run one command and made no checkpoint was moved to the second image, back to the first and to the second again, so the image a sandbox puts in the bucket by itself is enough. Tests of `Fs::rebase` build two images that differ in each way of the table. **Measured** on Cloudflare the same day, in a Worker made for the test (`agentexes-sandbox-test`, with the deployment's bucket, deleted afterwards) that was deployed with the first image and then with the second: the same 8 checks passed (38 paths); a sandbox with no checkpoint and its own script in `/usr/local/bin` was moved and still had the host commands; a sandbox with 15 MB was moved. The first request after the second deployment was once answered with an internal error of Cloudflare's; the request after it moved the sandbox, and there was one checkpoint "before the move", not two. The deployed Worker `agentexes-sandbox` has this code; its image has not changed since, so no sandbox of it has been moved yet.

### 5.9 The image in the bucket, and Python

Since 16 December 2026 the image holds Python 3.12 and is not bundled with the Worker: it is an object in the bucket, `images/<SHA-256>.img`, and the Worker bundles only its identity and size (`worker/src/image.json`, written by `worker/build.sh`). This is step I2 of contract 01 in its simplest form: one pack, loaded whole before the first command.

- **Why.** Alpine's Python with its libraries is 40 MiB. Cut down it is 18 MiB, 8 MiB compressed, which with the rest of the image is over what a Worker may bundle (§7, item 4).
- **What is cut** (`scripts/fetch-packages.sh`): tests, IDLE, tkinter, the installer of pip; `ssl` and OpenSSL (there are no sockets; `hashlib` keeps its own MD5, SHA-1, SHA-2, SHA-3 and BLAKE2); `asyncio`, `multiprocessing`, `concurrent` (decision S8); the codecs of Chinese, Japanese and Korean encodings other than UTF-8; and the source of the standard library, of which only the compiled files are kept (`json/decoder.pyc`), so a traceback into it shows no source lines.
- **What an agent has.** The standard library: `json`, `csv`, `re`, `sqlite3`, `decimal`, `statistics`, `datetime`, `pathlib`, `subprocess`, `zipfile`, `tarfile`, `gzip`, `xml`, `unittest`, `hashlib`, `argparse` and the rest. Not `pip`: nothing can be downloaded. A package written in Python only can be brought in as files (a transfer, §5.7) and imported from `/work`; one with compiled parts (numpy, pandas) cannot, and belongs in a Container.
- **Reading the image.** `ready` reads the image from the bucket before the first command of an object computes anything, checks its SHA-256, builds the file system and drops the bytes; they are read again for a restore, and for a view of a checkpoint. A wait for the bucket before a command is not what resets an object (§7); a wait after one is, and there is none.
- **Putting it there.** `worker/put-image.sh <URL>` sends `worker/base.img` to `PUT /image`, which stores it under the SHA-256 the Worker computes; an image that is there is not written again, and any version of the Worker takes any image, so the image is put before the deployment that uses it. A sandbox whose image is not in the bucket answers `image_missing`, status 503. A deployment without the bucket binding starts no sandbox.
- **The price: a sandbox's own files are 14 MiB, not 24.** The image is held in memory whole, and the 19 MiB it grew by come out of what was measured to fit (§7, item 2). `LIMITS.fsBytes` is the image's size and 14 MiB.

**Measured** on 16 December 2026. The image is 28,276,014 bytes; the Worker's bundle 357 KiB, 121 KiB compressed. Locally: `python3 -c pass` 54 million instructions and 8 MiB of guest memory; the script of `worker/smoke/packages.mjs` (json, csv, re, sqlite3, statistics, hashlib, a call of git) 201 million and 19 MiB; a script importing 40 modules 543 million and 24 MiB. On Cloudflare, in a Worker made for the test and deleted afterwards:

| What | Result |
|---|---|
| Putting the image (27 MiB through the Worker) | 4.6 s |
| `true` in a new sandbox, timed at the client | 2.3 s the first, then 0.7 s; again at once 0.4 to 1.1 s; after 75 s idle 0.7 to 1.0 s (0.6 s with the bundled image) |
| `python3` printing its version, new sandbox | 3.0 s; a second command 1.2 s |
| The three smoke tests | packages 6 checks (Python among them, 201 million instructions as locally), transfer 5, checkpoint 12 |
| A sandbox with a git repository, a changed and a removed file of the image, made on the image without Python | Moved at its next command, 29 paths, all as it was, and Python there; its checkpoint read on its own image and restored onto the new (28 paths) |
| A sandbox with a file of 12 MB, made on the image without Python | Moved, same checksum, in 3.2 s |
| One command writing 20 MB | Stopped at 14,767,375 bytes with an error to the program; stored; read back by the next command |
| That full sandbox: a checkpoint with a backup, a restore, a read of the checkpoint from inside, the file written again (14 MB) | All answered |
| That full sandbox: Python importing 30 modules and holding 12 MB (31 MiB of guest memory); Python reading and hashing the 14 MB file | Both answered |

Deployed to the live Worker the same day. There the transfer test (5 checks) and the checkpoint test (12) passed at once; the packages test failed once in its Python check, 10 s after the deployment, with an answer that was not kept, and then passed 7 times of 7; a Python command as the first command of 20 new sandboxes was answered 20 times.

**Not verified.** What that one failure was. A sandbox made on the earlier image with more than 14 MiB of its own files, which cannot move (§5.8, "Room"): none is known to exist. The time of the first command when many sandboxes start at once. A guest at its full 48 MiB with a full sandbox.

### 5.10 Python packages brought in by transfer

A sandbox has no `pip`, and when this was written could not download (since then: `http`, §5.11, and `pyinstall`, §5.12, which does what follows by itself). A package that is written in Python only can still be used: whoever is outside fetches its wheel (a file `…-none-any.whl` from PyPI, which is a zip archive) and hands it in as a transfer (§5.7); the agent unpacks it where Python looks for a user's packages. Nothing was built for this: it is a use of transfers, `unzip` and Python as they are.

```sh
# Outside: PUT /<name>/transfer?name=tabulate-0.10.0-py3-none-any.whl, with the file as the body.
# In the sandbox:
D=/root/.local/lib/python3.12/site-packages
mkdir -p $D
transfer get tabulate-0.10.0-py3-none-any.whl > /tmp/p.whl && unzip -q -o /tmp/p.whl -d $D && rm /tmp/p.whl
python3 -m compileall -q $D    # once, in a command of its own
python3 -c 'import tabulate'
```

- **Dependencies** are not resolved: each package the wanted one imports is handed in the same way (openpyxl needs et_xmlfile, dateutil needs six).
- **Compile once.** Python compiles a package when it is first imported, which for a large one costs more than the import: a script's first run reached the limit of 2,000 million instructions, and its second run, with the compiled files kept, did not. `compileall` in a command of its own keeps that out of the agent's script; a very large package is compiled a directory at a time.
- **Space.** The packages are the sandbox's own files, in its 14 MiB, and are stored, checkpointed and moved to a new image with it.
- **Not possible:** a package with compiled parts (numpy, pandas, matplotlib, scipy, lxml, and whatever needs them): there is no wheel for this machine and no compiler. That work belongs in a Container (contract 01, §8). For grouping and joining tables, `sqlite3` of the standard library is compiled and much faster than a package written in Python.

**Measured** on local `workerd`, 16 December 2026, with wheels fetched from PyPI and checked against its SHA-256: et_xmlfile 2.0.0, openpyxl 3.1.5, tabulate 0.10.0, python-dateutil 4.0.0, six 1.17.0, pypdf 7.4.0. Times are instruction counts; on Cloudflare about 95 million are done in a second (§7).

| What | Instructions | Guest memory |
|---|---|---|
| Unpacking the six wheels | 174 million | 3 MiB |
| Compiling tabulate, dateutil, six, et_xmlfile | 340 million | 17 MiB |
| `import tabulate` and a table | 356 million | 16 MiB |
| `dateutil.parser` and a date | 286 million | 15 MiB |
| `import openpyxl` | 598 million | 19 MiB |
| openpyxl writing 500 rows; reading them | 799 million; 746 million | 20 MiB |
| A script: a workbook of 500 rows written, read, grouped, printed with tabulate, dates with dateutil | 1,297 million (timeout at 2,000 million on its first run, before the compiled files were kept) | 27 MiB |
| `import pypdf`, and compiling it | Killed at the limit of 48 MiB of memory | 48 MiB |
| Five packages on disk, compiled | 5.1 MiB of the sandbox's 14 | |

**Measured** on Cloudflare the same day, on the deployed Worker, by `worker/smoke/pypackage.mjs`, which makes a small wheel itself, hands it in, unpacks, compiles and imports it, restores a checkpoint over its removal and uses it from a script (4 checks), and was given the five wheels above without pypdf as well. All of it was answered at the first attempt, with the instruction counts of local `workerd`; the whole run took 86 s. Compiling openpyxl is the longest command, 1,579 million instructions. Python runs slower there than the 95 million instructions a second of §7:

| What, on Cloudflare | Instructions | Time at the client |
|---|---|---|
| The script of the table above, three runs | 1,298 million | 23.0 to 23.3 s (56 million a second) |
| `import tabulate` and a table | 356 million | 5.7 s |
| The same grouping of 500 rows with `sqlite3`, no package | 85 million | 1.8 s |

So small work with a spreadsheet, a table or dates is possible, at 6 s for a small package and 20 s and more for openpyxl, and pypdf is not. What the standard library does itself is ten times faster. **Not verified:** other packages; more than five packages in one sandbox.

### 5.11 Requests to other systems

A guest program has no sockets. Since 17 December 2026 it has the command `http`, which the Worker carries out for it (`worker/src/http.js`; the exact behaviour is contract 02):

```sh
http https://api.example.com/v1/items?q=a | jq '.items[].name'        # GET
http post https://api.example.com/v1/items -j '{"name": "x"}'         # needs "allowWrites": true
http-body put https://api.example.com/v1/files/a < /work/a.bin        # the body from standard input
http https://api.example.com/v1/items -i                              # the status and headers first
```

- **Hosts.** Only `https`, only hosts of the deployment's `ALLOWED_HOSTS` (names, `*.example.org`, or `*` for every public host), never a host that is a number or a name that is not public; a redirect is checked the same way. The list is empty by default: the command is there and refuses everything.
- **Changes.** GET and HEAD are always allowed for an allowed host; any other method needs `"allowWrites": true` in the request of `exec`, as the tools do.
- **Keys.** The caller sends them with the request, `"http": {"headers": {"api.example.com": {"Authorization": "Bearer …"}}}`; they are added for that host alone, are not stored, and the guest is not shown them (but a host that echoes what it was sent shows them: contract 02, §4).
- **Limits.** 32 requests a command, 8 MiB an answer, 1 MiB a body sent, 20 s a request. An answer over the limit is refused, not cut.
- **Exit code** 22 for a status of 400 and above, with the body printed.
- **From Python:** `subprocess.run(["http", url], capture_output=True)`; `urllib` and `requests` cannot work, having no socket.
- With `pypi.org` and `files.pythonhosted.org` allowed, an agent fetches a wheel itself and installs it as in §5.10, without anyone outside; `worker/guest/pyinstall` does all of it (§5.12).

**Measured** on local `workerd`, 17 December 2026: the 12 tests of `http.js`, one for each rule, with a stand-in for `fetch`; `worker/smoke/http.mjs`, 8 checks against PyPI's JSON interface and httpbin.org: JSON read with jq, headers shown, a 404 with its body, a call from a Python script, a loop over standard input, a refused change, a wheel fetched with the checksum PyPI states, unpacked and imported (531 million instructions with the import), a POST and a PUT with a caller's header that the next command no longer had. With no host allowed, 1 check: everything is refused.

**Measured** on Cloudflare, 17 December 2026, on the deployed Worker with `ALLOWED_HOSTS` of `pypi.org,files.pythonhosted.org,httpbin.org`: `worker/smoke/http.mjs` passes its 8 checks, and the four other smoke tests pass. Then first commands of new sandboxes, 10 of each kind, to see what a request in a command does to the object (§7):

| The command | Answered | Of them at the Worker's second attempt | Failed |
|---|---|---|---|
| Python computes (about 220 million instructions), then a request, then files are stored | 10 (and 20 of 20 in an earlier run) | 10 (18 of 20) | 0 |
| The same in a sandbox that had run a command before | 10 | 9 | 0 |
| The same with `"allowWrites": true`, which forbids the second attempt | 2 | | 8, with `sandbox_restarted` |
| The request first, then the computation, then files are stored | 10 | 0 | 0 |
| The request alone, files stored | 10 | 0 | 0 |
| Python starts only (66 million instructions), then a request, files stored | 10 | 0 | 0 |
| Computation, then a request, nothing stored | 10 | 0 | 0 |
| A POST alone with `"allowWrites": true`, its answer stored | 10 | 0 | 0 |
| Computation, then `transfer` in place of `http` (the bucket), files stored | 10 | 7 | 0 |

So a command that computes for two seconds or more, then waits for a host command, then stores files loses its object nearly every time. It is the finding of §7 again, and not one of `http`: `transfer` does it too, and `tool` must. What reads is answered all the same, by the second attempt, at twice the time and with its GET sent twice. What changes something elsewhere is not run again and fails 8 times of 10 with `sandbox_restarted`, its change possibly made. Until that is solved, a request that changes something belongs at the start of a command, or in a command of its own: both were answered every time.

**What it is, and what was done** (17 December 2026, in a Worker made for the test and deleted afterwards). The restart comes once in the life of a sandbox: at its first command that computes for about two seconds and then returns to the event loop. The same command run six times in a row in each of five new sandboxes was restarted the first time in four of them and never again; sandboxes that had had their restart were answered after idling 200 s. It does not depend on the sandbox's age (a light command first, then 0, 5, 30 or 90 s: restarted in 19 of 24), nor on memory (30 MB held after a short computation: 7 of 8 answered). Nothing tried prevents it: storing before the wait, `blockConcurrencyWhile` around it, `storage.sync()` or a timer after it, or a deliberate restart of the new object (`ctx.abort`) before the command.

So it is made harmless. Before the first host command of a command, `run` returns to the event loop by a timer of 1 ms, then notes in storage that the command is about to act outside the sandbox (`outside_exec`), and waits until that is stored. The restart, if it is due, then comes at that write, before any request was sent, and the Worker runs the command again whatever it is: `execRoute` asks the new object whether the note of this request is there. A restart after the note is as before: a command that only reads is run again, one with `allowWrites` is not. Nor is one that had come to a host command that changes what the bucket keeps of the sandbox (`transfer put`, `transfer rm`, `store-put`, `store rm`), which needs no `allowWrites`: it is noted before the first of them (`changed_exec`), since the same command again would not find what the first run found. A note names the last 16 requests, so that the command of another request that ends meanwhile does not take the place of the one that is asked about. The timer is needed: with `storage.sync()` alone the note was stored and the restart came after the request (18 of 20 failed).

| First command of a new sandbox, with the note | Answered | Of them at the second attempt | Failed |
|---|---|---|---|
| Computation, a POST, files stored (`allowWrites`) | 20 of 20 | 20 | 0 |
| Computation, `transfer put`, files stored (`allowWrites`) | 20 of 20 | 18 | 0 |
| Computation, a GET, files stored | 20 of 20 | 17 | 0 |
| Computation, a GET, computation, a POST (`allowWrites`) | 9 of 10 | 8 | 1 |
| A POST without computation (`allowWrites`) | 10 of 10 | 0 | 0 |
| Computation alone | 10 of 10 | 0 | 0 |

Deployed the same day (version e52132e1). On the deployed Worker the five smoke tests pass, and of first commands of new sandboxes that compute and then act outside, 40 of 40 were answered, 26 of them at the second attempt: a POST with `allowWrites` 20 of 20, `transfer put` with `allowWrites` 10 of 10, a GET 10 of 10.

What is left: the first such command of a sandbox takes twice its time, and 1 command of 110 was restarted after its note and failed.

**Not verified.** Why a new object is restarted so, and why once. Where between 66 and 220 million instructions the object begins to be lost. What Cloudflare's `fetch` does with a host name that resolves to a private address (the rules here refuse numbers and private names, not what a public name resolves to).

### 5.12 Packages installed for a task, and removed after it

A sandbox has 14 MiB for its own files, so a package is best there only while a task needs it. `worker/guest/pyinstall` is a shell script that does §5.10 without anyone outside, with the guest's `http` (§5.11). It is **not in the image**: whoever starts a task that needs a package writes the script into the sandbox first, with a command, and it stays there like any file of the sandbox.

```sh
# Outside, once a sandbox: exec  cat > /usr/local/bin/pyinstall <<'EOF' … EOF; chmod +x /usr/local/bin/pyinstall
pyinstall openpyxl tabulate      # fetches, checks, unpacks; also what they need
pyinstall --compile              # a command of its own (§5.10)
python3 report.py
pyinstall --remove openpyxl et-xmlfile tabulate
```

| Step | What the script does |
|---|---|
| Finds | Runs the Worker's command `pypi NAME` (or `NAME==VERSION`), which asks `https://pypi.org/pypi/NAME/json` and prints the newest release's wheel for Python 3 on any machine (`…-none-any.whl`, not withdrawn) with its SHA-256, and what the package requires |
| Checks | The SHA-256 of the fetched file against the one PyPI states; no file named `.so` in it; no name that leaves the directory or is one of the script's records, no directory of its names that is a link in the sandbox, and no link among its members: the guest's `unzip` makes a link and writes the members after it through it, so the list at the archive's end is read for one before anything is unpacked, by Python without its `zipfile` |
| Unpacks | Into `/root/.local/lib/python3.12/site-packages`, and keeps the list of its files in `.pyinstall/NAME` there, written before the files, which `--list` and `--remove` read, and in `.pyinstall/.done/NAME`, written last, the packages it requires: a package without the second was cut off, and the next run takes its files away and installs it again |
| Skips | A package that is installed: but `NAME==VERSION` for another version than the installed one is an error (remove it first; the versions are compared as written, so `1` is not `1.0`), and what an installed package requires is looked at again, so a run that ended between a package and its requirement is made whole by the next |
| Removes | Only the files its list names, what Python compiled of them, and the directories that are then empty; a file that another package's list names too stays (two packages may share a directory, as `jaraco.context` and `jaraco.functools` share `jaraco/`). What the list names under a directory that has become a link is not removed, nor what Python compiled in a `__pycache__` that has, since it is a file of another place: the rest goes, the list stays without its end, so that the package counts as cut off, and `--remove` ends with 1 and says so. The same when unpacking fails |
| Follows | The packages it requires. A condition (`python_version < "3.11"`, `sys_platform == "win32"`) is decided for the image's Python 3.12 on Linux; an extra is not taken; a requirement whose condition is not understood is named and not installed |
| Refuses | A package with compiled parts (numpy, pandas), one whose wheel requires another Python than the image's (`Requires-Python`, of the file or else of the release; one that is not understood refuses nothing; only with the Worker's `pypi`: the script's own search with `jq`, for a Worker without it, does not look), one PyPI does not know, one that does not fit: nothing of that package stays |

- **Needs** `pypi.org` and `files.pythonhosted.org` among `ALLOWED_HOSTS`, and two of a command's 32 requests a package.
- **Finding is the Worker's work** (`worker/src/pypi.js`, the guest's command `pypi`). PyPI's answer lists every release of a project: 3.8 MB for numpy, 2.5 MB for charset-normalizer, and `jq` in the guest takes about 150 million instructions a megabyte, 561 million to learn that numpy is refused. The Worker reads the same answer in no guest instructions and prints three lines: the wheel (`ok`, address, SHA-256, file name; or `compiled`; or `python` and the Python the wheel requires, when that is another than the image's; or `none`), what is required, and what was not decided. It asks through `request` of `http.js`, under the same list of hosts and count of requests as `http`. On a Worker without the command the script does it with `jq`, without deciding conditions (every requirement with one is left out). A copy of PyPI's metadata in the bucket was considered and not made: a bucket is not searched, and the copy would need filling and renewing for every package.
- **Removing** deletes the package's files and compiled files; the room is the sandbox's again at once. A checkpoint made before the installation and restored after it does the same, but takes the task's other files with it.
- **Not handled:** versions a requirement asks for (the newest is taken); a package PyPI holds only as source or only compiled, though it would run without its compiled part (PyYAML).
- **pandas does not fit**, also not for one task. Alpine 3.22 has it for this machine: pandas 26.3 MiB compiled, numpy 10.6 MiB, OpenBLAS 8.4 MiB, the C++ library and time zones about 4 MiB, 50 MiB in all against 14 MiB; numpy alone with OpenBLAS is 19 MiB. The memory its import takes was not measured. It stays work for a Container.

**Measured** on local `workerd`, 17 December 2026, by `worker/smoke/pyinstall.mjs` (5 checks then, 9 since 31 December 2026, with those of the table's rows "Skips" and "Removes" and one with wheels made in the sandbox that a package must not be: names outside it, a record, a link; 1 when PyPI is not allowed) and by hand; "before" is the script finding the wheel itself with `jq` (the figures are of 17 December; with the checks of 31 December `pyinstall tabulate` took 61 million instructions on local `workerd` and openpyxl with et-xmlfile 228 million, most of the difference Python started once a package to look for a link):

| What | Instructions | Time | Before | The sandbox's files after |
|---|---|---|---|---|
| `pyinstall tabulate` | 26 million | 0.4 s | 47 million | |
| `pyinstall requests`, with charset-normalizer, idna, urllib3, certifi | 197 million | 1.9 s | 697 million, 8.0 s | 1.4 MiB |
| `pyinstall openpyxl`, with et-xmlfile | 112 million | 1.1 s | 158 million | 1.0 MiB |
| `pyinstall python-dateutil rich`, with tzdata, markdown-it-py, pygments, mdurl | 730 million | 6.4 s | | 6.8 MiB (pygments 4.5) |
| Refusing numpy, pandas and PyYAML | 4 million | 0.2 s | 1,032 million, 11.2 s | |
| Compiling tabulate and et-xmlfile; openpyxl | 566 million; 1,576 million | 6.6 s; 18.9 s | The same | 3.6 MiB |
| Removing eight packages | 65 million | 0.8 s | The same | As before the first |

requests installs but cannot ask anything: the image has no `ssl`; a script calls `http` instead (§5.11). `worker/test/pypi.test.mjs` tries the conditions and the choice of the wheel (6 tests).

**Measured** on Cloudflare the same day: before `pypi` was deployed, with `jq`, the 5 checks passed at the first attempt in 27 s; with it (version d812b363) they pass in 16 s, with the instruction counts of local `workerd`. **Not verified:** a sandbox moved to a new image with the script in `/usr/local/bin`.

**Excel files, measured** on local `workerd`, 17 December 2026, with a sheet of 5 columns (two of text, two numbers, a date as text). The limit is rows, not megabytes: Python handles every cell itself, at about 30,000 instructions a cell.

| What | 5,000 rows (111 KB) | 20,000 rows (399 KB) |
|---|---|---|
| openpyxl, read-only, summing a column | Over the limit of 2,000 million (500 rows: 746 million, §5.10) | Over the limit |
| xlsx2csv 0.8.8 (73 KiB installed), to CSV | 1,827 million | Over the limit |
| A script of 40 lines with `zipfile` and `xml.parsers.expat` of the standard library, to CSV | 1,001 million | Over the limit |
| The same with regular expressions in place of the parser | 952 million | Over the limit |
| XlsxWriter 3.3.6 (921 KiB), writing the file | 1,885 million | Over the limit |

A sheet of 100,000 rows (2 MB) ended the reader at the 48 MiB of guest memory. pylightxl has no wheel on PyPI and is refused by `pyinstall`. So no library written in Python makes a spreadsheet of more than about 5,000 to 10,000 rows usable here, and choosing a smaller one changes that by a factor of two at most. What does: a compiled program that turns `.xlsx` into CSV, which `awk` and `sqlite3` then read at megabytes a command (`xlsx2csv`, §5.15); or the conversion done outside, with the CSV left in the store (§5.14).

### 5.13 Files from outside, and deleting a sandbox

Whoever holds the Worker's token reads and writes a sandbox's files without a command, and deletes a sandbox it no longer needs.

| Request | Does |
|---|---|
| `GET /<name>/file?path=/work/report.csv` | The bytes of the file, as `application/octet-stream` |
| `PUT /<name>/file?path=/work/data/in.csv` | Makes or replaces the file with the body of the request, and makes its missing directories (mode 755). `&mode=755` sets its permission bits; without it a new file gets 644 and a replaced one keeps what it had |
| `DELETE /<name>/file?path=/work/old.txt` | Removes a file, a symbolic link (not what it points to), or an empty directory |
| `GET /<name>/files?path=/work` | What the directory holds, in name order: `name`, `type` (`file`, `directory`, `link`, `device`), `mode` in octal, `bytes`, `modified` in milliseconds. Without `path`, `/work` |
| `DELETE /<name>` | Deletes the sandbox |

Rules for the file routes:

- **Paths** are absolute. Symbolic links in a path are followed, inside the sandbox's file system, which is all there is.
- **Not a command.** No guest program runs: the module reads and writes its file system itself (`sb_file_read`, `sb_file_list`, `sb_file_write`, `sb_file_remove`; `Fs::put_file` and `Fs::remove_path`), so a file is binary-safe and not bounded by the megabyte a command may print. The limit is 16 MiB a request (`too_large`, 413), like a transfer, since the file passes through the object's memory whole.
- **In the queue.** A request waits for the command that is running and is done between two commands, like a checkpoint action.
- **A write is a change like a command's**: stored in one transaction (`persist`), counted against the 14 MiB (`no_room`, status 507, and then nothing is changed, the directories included), preceded by an automatic checkpoint when one is due, and part of later checkpoints and backups. The answer carries `files`, as a command's does.
- **Sent again by the Worker** if the object was restarted under a write or a removal: both give the same result when repeated.
- **Errors:** `no_file` (404), `is_a_directory`, `not_a_directory` and `invalid_path` (400), `not_empty` (409), `no_room` (507), `too_large` (413).
- **Or a transfer?** A file route reaches into the sandbox and waits for it; a transfer (§5.7) lies in the bucket, is there while the sandbox computes, and is what a guest program hands out itself. One file in or out: a file route. A directory, or something a Container fetches later: a transfer.

Deleting a sandbox:

- **What goes:** its files, its checkpoints, the record of its tool calls (everything the object stored, `storage.deleteAll()`), its backups in the bucket (`sandboxes/<name>/`) and its transfers (`transfers/<name>/`). The answer counts them: `{"ok": true, "deleted": {"checkpoints": 2, "backups": 1, "transfers": 1}}`.
- **It cannot be undone.** Nothing is kept, also no automatic checkpoint. A sandbox that restored another's backup holds a copy and is not touched; a sandbox that still wants to restore from this one's backups (`"from"`) no longer can.
- **The name is free again.** A later request under it makes a new sandbox from the image. Deleting a name that holds nothing is no error and answers with zeros.
- **Order.** The bucket first, then the object's storage: if the bucket fails, the sandbox is whole and the request is sent again. It waits for a running command.
- **Images** are not a sandbox's and stay. There is no list of sandboxes: the caller knows the names it used. The smoke tests delete the sandboxes they make; about 500 made before 17 December 2026 on the deployed Worker, whose names are in no record, stay until Cloudflare is asked otherwise.

**Measured** on local `workerd`, 17 December 2026, by `worker/smoke/files.mjs` (7 checks): a file of 3 MB written with two new directories had the same SHA-256 in a command; a script written with mode 755 ran; a file of 2.5 MB a command made was read byte for byte, more than a command prints; a name with a space and UTF-8 content; a file of the image; the listing; replacing kept the mode; a link was removed and its target kept; the refusals above, and 12 MB more than fit refused with nothing left of it; a written file came back with a restore; the sandbox was deleted with its checkpoints, backup and transfer, and its name then held an empty `/work`, no checkpoints and no backups. By hand: a file written by the route was there after a restart of the runtime. `Fs::put_file` and `remove_path` have a test in `fs.rs`; deleting all of one sandbox in the bucket, and nothing of a sandbox whose name starts the same, has one in `worker/test/transfers.test.mjs`. **Measured** on Cloudflare the same day, on the deployed Worker (version cad34fe7): the 7 checks pass in 14 s, and the other six smoke tests pass and delete their sandboxes. A file of 14 MB, which fills a sandbox, was written by the route in 2.2 s and read back in 0.7 s with the same SHA-256; a command then gave the same checksum (with an automatic checkpoint of the full sandbox before it) and Python held 20 MB beside it; a second such file was refused with `no_room`; the sandbox was deleted. With a sandbox so filled, Python held 38 MB and 41 MB (44 and 47 MiB of guest memory) at the first attempt; asking for 60 MB was killed at the limit of 48 MiB (exit code 137) and the object lived on: the file had the same checksum afterwards and a checkpoint with a backup of the full sandbox was made. A sandbox with 16 checkpoints, each with a backup of 1 MB, and a transfer was deleted in 0.7 s (`{"checkpoints": 16, "backups": 16, "transfers": 1}`); its name then listed no backups, checkpoints, transfers or files.

### 5.14 The store: files kept outside the sandbox

A sandbox's 14 MiB are in the memory of its object and cannot grow (§5.9). The **store** is room outside them: named objects in the bucket at `store/<name of the sandbox>/<name>`, which stay until they are deleted (`worker/src/store.js`; contract 03, which fixes the details).

| Side | Request | Does |
|---|---|---|
| A guest program | `store-put NAME < file` | Keeps its standard input as `NAME` (at most 16 MiB at a time) |
| | `store get NAME [OFFSET [LENGTH]]` | Prints it, or a range of it (at most 8 MiB a call) |
| | `store`, `store size NAME`, `store rm NAME` | Lists (name, bytes, time); the size; deletes |
| Outside | `PUT /<name>/store?name=NAME` | Keeps the body, passed on to the bucket as it arrives: it may be larger than a sandbox |
| | `GET /<name>/store?name=NAME` (`&offset=`, `&length=`) | Its bytes, or a range |
| | `GET /<name>/store`, `DELETE /<name>/store?name=NAME` | The objects, the bytes used and the bound; deletes one |

```sh
store-put january.csv < /work/january.csv && rm /work/january.csv   # make room
store get january.csv > /work/january.csv                           # take it back
store get big.csv 0 4194304 | awk -F, '{ s += $3 } END { print s }' # the first 4 MiB of what is too large to be a file (a CSV without quoted fields)
```

What it is and is not:

- **Room to keep, not room to work.** A file must fit in the sandbox to be opened there. What is larger was put from outside and is read a range at a time through a pipe, where it never is a file.
- **Bounded, because the bucket is billed and nothing at Cloudflare caps it.** A sandbox keeps `STORE_MAX_MB` (1024 MiB; 0 turns the store off) in at most 1000 objects; one command of `exec` reads at most `STORE_READ_MB` (64 MiB) from it. Past a bound the command exits with 1 and says which (`store_full`, status 507, from outside).
- **What one command can process is less than what it may read.** Reading costs the guest nothing; what it does with the bytes does. Measured (contract 03, §7): counting lines manages 59 MiB in a command's 2,000 million instructions, `grep` 8 MiB, `awk` or `sort` 5 MiB. Analysing a large file is a Container's work (contract 01, §8); the store is where the two can leave it for each other.
- **Not the sandbox's state:** not in a checkpoint or a backup, not rewound by a restore, not expired by the bucket. Deleted by name, or with the sandbox (`DELETE /<name>` answers with `"stored": n`).
- **No index of its own:** the list is the bucket's listing.

**Measured** on local `workerd`, 17 December 2026, by `worker/smoke/store.mjs` (6 checks): a guest put a file of 3 MB, removed its own copy and read it back with the same SHA-256; an object of 20.3 MB, more than a sandbox holds, was put from outside, read back whole and in a range from outside; a command counted its 700,000 lines through one pipe in three ranges and summed a column of the first 20,000, with nothing stored in the sandbox; one `get` of more than 8 MiB was refused; the ninth `get` of 8 MiB in one command was refused and the next command read again; writing the object to a file filled the sandbox and failed with an error; a restore left the store as it was; deleting the sandbox emptied it. `worker/test/store.test.mjs` tries the names, the ranges and the bounds (6 tests). **Measured** on Cloudflare the same day, on the deployed Worker (version 8777259c): the 6 checks pass in 35 s. An object of 100 MB (3,500,000 lines), seven times what a sandbox holds, was put from outside, read back with the same SHA-256, and its lines counted by two commands of 48 MiB each in 52 s. A range of 4 MiB took `awk` 31 s and 1,656 million of a command's 2,000 million instructions, `grep` 19 s, Python 22 s, and `sort` did not finish. The bounds refused as on local `workerd`, and deleting the sandbox removed the object.

**What this means for where work is done** (contract 03, §7, has the table): a sandbox takes a file apart at about 5 MiB a command and half a minute. A file of more than about 20 MiB that must be parsed, one of more than about 4 MiB that must be sorted or loaded into `sqlite3`, and one of more than about 100 MiB that must only be counted or hashed, is work for a Container, which reads the same object from the store and puts its result back there.

**Not verified:** an object of a gigabyte; what the bucket costs when many sandboxes use their bound.

### 5.15 A compiled guest program: `xlsx2csv`

A sandbox has no compiler, and Python is too slow there for a spreadsheet (§5.12). A program can still be **compiled outside and run inside**: it is built on the development machine for the machine the sandbox emulates (RISC-V 64, Linux, the C library musl, linked statically), which gives one file with no dependencies, and that file is written into a sandbox like any other and runs there. `xlsx2csv`, in the crate `crates/guest-office`, was the first such program; `docx2txt` and `docxfill` for Word documents (§5.16) are in the same crate and share its code for archives and XML.

```sh
scripts/build-guest.sh                      # once, outside: writes worker/guest/xlsx2csv (388 KB), docx2txt and docxfill
# Outside, once a sandbox: PUT /<name>/file?path=/usr/local/bin/xlsx2csv&mode=755, with that file as the body.
xlsx2csv --sheets report.xlsx               # in the sandbox: the names of the sheets
xlsx2csv report.xlsx > report.csv           # the first sheet
# Python's csv, not awk -F,: a field with a comma in it is written in quotes.
xlsx2csv report.xlsx Sales | python3 -c 'import csv, sys; rows = csv.reader(sys.stdin); next(rows); print(sum(float(r[3]) for r in rows))'
```

- **Not in the image**, like `pyinstall` (§5.12): whoever runs a task with a spreadsheet writes the program into the sandbox first, where it takes 0.4 MiB of the 14. It goes into the image when the image next changes.
- **No dependencies.** The archive, its decompression (DEFLATE) and the XML are read by the crate's own code, as far as office files need them, without `unsafe`. The sheet is decompressed and scanned in pieces, so memory stays at a few megabytes whatever the size.
- **What it writes:** text as it is; numbers as the file has them; booleans as `TRUE` and `FALSE`; a number whose format is a date or a time as `2026-12-17`, `2026-12-17 08:30:00` or `08:30:00`, also in workbooks that count from 1904; a formula as the value the spreadsheet program last computed (empty if a library wrote the file and computed nothing). A field is quoted when it holds a comma, a quote, a line break or a space at an end.
- **What it leaves out:** a row the file does not have is not printed, so line numbers are not row numbers when rows are empty; merged cells, colours and everything else that is not a value; the old `.xls` format; files with a password.
- **Damaged files** end with an error message and exit code 1, not with a crash (a test cuts and garbles a file in eleven ways).

**Measured**, 17 December 2026, with sheets of 5 columns (two of text, two numbers, a date as text). On local `workerd` and on Cloudflare the instruction counts are the same; times are at the client, on Cloudflare:

| Rows (size of the file) | `xlsx2csv` to a file | Python, the fastest of §5.12 |
|---|---|---|
| 6,000 (229 KB, text that repeats little) | 76 million | Over 1,000 million |
| 20,000 (399 KB) | 183 million, 2.5 s | Over the limit of 2,000 million |
| 100,000 (2.1 MB; 17.6 MB of XML inside) | 901 million, 12.3 s, 3 MiB of memory | Killed at 48 MiB of memory |
| 200,000 (4.1 MB) | Over the limit | |

So one command converts about 150,000 rows of this width, some 750,000 cells, where Python managed 5,000 to 10,000 rows. What is done with the CSV is bounded as before (§5.14): `awk` grouped the 100,000 rows by a column in a second command (1,650 million instructions, 29.5 s), and in one command, conversion and `awk` together, 20,000 rows took 507 million and 8.4 s; `sqlite3` loaded and grouped 20,000 rows in 692 million. The work in the program: a third is decompression, the rest the scanning of tags and the cells.

By `worker/smoke/xlsx.mjs` (3 checks, on local `workerd` and on the deployed Worker, which needed no deployment): the program written into a sandbox by the file route, the spreadsheets of the program's own tests giving the CSV those expect, 6,000 rows converted and then read by `awk` and `sqlite3`. By hand: workbooks written in the sandbox by XlsxWriter and by openpyxl, with dates, times, a formula, booleans, quotes, line breaks and non-Latin text, came out right. `cargo test` runs the program on four spreadsheets and on damaged ones (5 tests), and on a spreadsheet LibreOffice 26 wrote from a CSV file, whose dates, quoted text and booleans came out right.

**When a spreadsheet goes to a Container.** These are bounds of the sandbox, not faults to repair in it: work past them belongs in a Container (contract 01, §8), which reads the file from the store and puts its result back there (§5.14). For the platform that decides:

| The task | In the sandbox | What is seen when it does not fit | To a Container |
|---|---|---|---|
| Read a sheet of an `.xlsx` file | About 150,000 rows of 5 columns (750,000 cells) a command with `xlsx2csv`; with `--rows 1,100001-200000` a larger sheet in parts, as far as about row 200,000, because the rows before a part are read to be passed over | The command ends with status `timeout` at 2,000 million instructions, its CSV incomplete | A sheet of more than about 200,000 rows, or of fewer and wider rows with as many cells |
| Read the old format `.xls`, or a file with a password | Not at all: both are another container format than `.xlsx` | `xlsx2csv: not a .zip archive, which an .xlsx or .docx file is`, exit code 1 | Always |
| Keep the row numbers of the sheet | Not kept: a row the file leaves out is not printed, so line 40 of the CSV may be row 43 of the sheet | Nothing: the CSV is shorter than the sheet is long, without a message | When the task names cells or rows by their place (`B43`), or needs merged cells, colours, comments or formulas as text |
| Write an `.xlsx` file | With `csv2xlsx` (§5.17) about 125,000 rows of 5 columns a command, from CSV: values, dates, formulas, several sheets, looks by range (bold, colours, borders, number formats, alignment, merged cells, widths, filter buttons), conditional formats and charts of seven kinds. With XlsxWriter by `pyinstall` (§5.12), for what `csv2xlsx` does not write, 5,000 rows | Status `timeout`, and no file | More than about 125,000 rows; pivot tables, drop-down lists, other kinds of chart on more than about 5,000 rows |
| Change an existing `.xlsx` file and keep what is in it | With `xlsxedit` (§5.18): set cells, add a column, rows or a sheet, give ranges a look and merge cells, in a sheet of up to about 100,000 rows of 5 columns (95,000 if `csv2xlsx` wrote it); put rows in or take them out with every reference rewritten (`--insert-rows`, `--delete-rows`), sort a sheet (`--sort`), delete or rename one, add conditional formats and charts of seven kinds (`--when`, `--chart`); formats, charts and the other sheets are kept. The formulas are computed by `xlsxcalc` (§5.23: 119 functions, and no value where it is not sure of Excel's), or when the file is opened | Status `timeout`; or `more than 24 MiB`; or the refusal of a cell that other cells take their formula from, of a range that shares cells with a merged one, of rows in a sheet with a table, comments, a pivot table or page breaks, or of a sort of a sheet that has formulas, merged cells, links or comments or that formulas, a table or a name mention; or the formulas `xlsxcalc` names as left without a value | A larger sheet; columns put in or taken out; rows or a sort that are refused; the value of a formula `xlsxcalc` does not compute; pivot tables, charts of other kinds |

The sandbox does not tell the platform by itself that work must move: there is no command for it, and none is planned inside the sandbox, which does not know that Containers exist. What the platform has are the signs in the answer to a command: the status `timeout`, the exit code 137 of a program stopped at the memory limit, the exit code 1 of `xlsx2csv` with its message, and before a command the size of the file and, from `unzip -l`, the size of the sheet inside it (about 175 bytes of XML a row of 5 columns). A rule from these, or a tool by which the agent itself asks for a Container, is the platform's (contract 01, §8).

**Not verified:** a file written by Excel itself (the test files are from Python's `zipfile`, XlsxWriter, openpyxl and LibreOffice); a file with shared strings read in parts (the parts were measured on one `csv2xlsx` wrote).

**Rows in parts** (added 17 December 2026). `xlsx2csv --rows 1,100001-200000 FILE` prints only the rows named, by the numbers Excel shows; several ranges are parted by commas, so the first row with the names of the columns can go with every part, and reading ends after the last row asked for. The rows before a part are still decompressed and read: passing a row over costs a little over half of printing it. Measured in the native emulator on a workbook `csv2xlsx` wrote from 300,000 rows of 5 columns (10.7 MB): rows 1 to 100,000, 1,394 million instructions; 100,001 to 170,000, 1,798 million; 170,001 to 215,000, 2,019 million, over the limit. So parts reach about as far as row 200,000 of such a sheet, not any size: beyond that a Container reads it.

### 5.16 Word documents: `docx2txt` and `docxfill`

Office work on Word documents, of the kind a legal task has: read a contract, find a clause, compare two versions, produce a document from a firm's template. A `.docx` file is, like an `.xlsx` file, an archive of XML, and the library Python has for it (python-docx) needs a compiled part (lxml) that a sandbox cannot install (§5.10). Two compiled guest programs do the work instead, built and delivered like `xlsx2csv` (§5.15): `scripts/build-guest.sh` writes `worker/guest/docx2txt` (412 KB) and `worker/guest/docxfill` (389 KB then; 422 KB with the lists added later), and whoever runs the task writes them into the sandbox, `PUT /<name>/file?path=/usr/local/bin/docx2txt&mode=755`. They are not in the image.

```sh
docx2txt contract.docx > contract.txt        # one paragraph a line
docx2txt contract.docx | grep -n '^## 7\.2'  # a clause by its number
docx2txt --changes --comments draft.docx     # tracked changes and comments shown
docx2txt v1.docx > v1.txt; docx2txt v2.docx > v2.txt; diff v1.txt v2.txt

docxfill --list template.docx                # the placeholders of a template
docxfill template.docx out.docx client='Acme Ltd' date='17 December 2026'
docxfill template.docx out.docx --values values.txt   # lines KEY=VALUE; \n is a line break
docxfill invoice.docx out.docx --rows items lines.csv number=2026-041   # a row for every line of the CSV file
```

**`docx2txt`** prints the text of the body:

| In the document | In the text |
|---|---|
| A paragraph | One line, so that `grep`, `diff` and `awk` work by paragraph. A line break inside a paragraph is a line break |
| A heading (by the name of its style, `heading 1` to `heading 9` and `Title`, which is the same in every language of Word, or by its outline level) | `#` once for each level, as in Markdown |
| A paragraph Word numbers | The number Word shows: `1.`, `7.2`, `(a)`, `(iv)`, `Article IV`. Counted from the list's definition: several levels, numbers, letters and Roman numerals, a start other than 1, a list that begins anew, numbering that comes from the paragraph's style, and "legal" numbering. A bullet is `-` |
| A row of a table | `\| cell \| cell \|`; paragraphs in a cell are parted by ` / ` |
| A footnote or an endnote | `[^1]` in the text, in the order of the text, and a line `[^1]: …` after it |
| Tracked changes | Read as accepted: what was inserted is there, what was deleted is not; a paragraph whose end is deleted is one line with the next, and is what the first was (its heading, its number), as Word has it. With `--changes`: `{+inserted+}` and `[-deleted-]`; a moved text is both |
| A comment | Nothing; with `--comments`, `[c1]` where it is attached and a line `[c1] Author: …` at the end |
| A text box | Its paragraphs, after the paragraph it is anchored in |
| Fields, links, content controls | Their text as last shown |

**`docxfill`** replaces `{{key}}` (letters, digits, `_`, `.`, `-`; spaces inside the braces are allowed) in the body, tables, headers, footers, footnotes and text boxes, and writes a new file in which everything else is as in the template: styles, numbering, images, and every part it did not touch, copied as it was.

- **A placeholder in pieces.** Word often stores `{{client}}` as several pieces of text, because a part was typed later, checked for spelling or formatted. The texts of a paragraph are read as one, so such a placeholder is found; its value takes the formatting of the place where it began.
- **A value** is written as text: `&` and `<` cannot break the file, and a line break becomes a line break of Word.
- **A row or a block for every item of a list** (added 17 December 2026). `--rows items lines.csv` gives a list named `items`: the first line of the CSV file names its columns, every further line is an item. A row of a table that has a placeholder `{{items.name}}` (the list, a dot, a column) is written once for every item in the place of the one row, with the row's own cells, borders and type. What stands between a paragraph that is only `{{#items}}` and one that is only `{{/items}}` is written once for every item too, be it paragraphs or whole tables, and the two paragraphs are taken out; both must be in the body or in the same cell, and what is between them must be whole elements, or the program refuses and says so. A list without items leaves nothing of the row or block. Placeholders of the list are filled from the item, all others as before, also inside a repeated row (`{{currency}}`). `--list` names them as `items.name`. Refused, with nothing written: a column the CSV file does not have (the message lists those it has), a placeholder of a list outside a table and outside a block, `{{#items}}` without its end, and a list that would make more than 24 MiB of a part. Not done: a list inside a list, conditions, repeated columns, sums (the caller computes a total and gives it as a value).
- **A placeholder without a value is an error** and nothing is written (`no value for title, unknown; nothing was written`, exit code 1), because a contract that still says `{{party}}` should not leave unnoticed; `--keep-missing` leaves such placeholders for a later run. A value the template has no place for is named on standard error.
- **Bounds:** a part of the document of more than 8 MiB of XML is refused (`more than 8 MiB`, exit code 1): it is in memory whole. The parts it changes are compressed by the crate's own code, with the format's fixed codes, to about a quarter.

**Measured**, 17 December 2026, on Cloudflare, with generated contracts of numbered clauses (times at the client):

| Document | `docx2txt` | `docxfill`, then `docx2txt` of the result |
|---|---|---|
| The contract of the tests, read five times | 6 million instructions | |
| 3,000 paragraphs (1.1 MB of XML, 369 KB of text: some 150 pages) | 50 million, 0.7 s | 3,000 placeholders: 179 million, 2.2 s |
| 18,000 paragraphs (6.6 MB of XML, 2.2 MB of text: some 900 pages) | 303 million, 3.9 s | 18,000 placeholders: 1,077 million, 12.1 s, 14 MiB of memory |
| 60,000 paragraphs (22 MB of XML), native emulator only | 825 million | Refused: more than 8 MiB |

A document of law is far inside these bounds, unlike a spreadsheet of data: the instruction limit is reached at some 50 MB of XML.

By `worker/smoke/docx.mjs` (4 checks, on local `workerd` and on the deployed Worker, which needed no deployment): the programs written into a sandbox by the file route; a contract read as the expected text, with and without its changes, and a clause found by its number; a template filled, the result unpacked without a checksum error by `unzip` and by Python's `zipfile`, all its XML parsed by Python, and read back as expected; two versions compared with `diff`. `cargo test` (5 tests, and 1 of the compression) also runs both programs on 27 cut and garbled files, which end with an error and not a crash. A document LibreOffice 26 wrote from a page of HTML is among the test files: its nested list came out numbered as LibreOffice numbers it, a placeholder that a change to italics had cut in two was filled, and LibreOffice opened the filled file and showed the values.

**When a Word task goes to a Container.** As for spreadsheets (§5.15), these are bounds, and the platform decides from them:

| The task | In the sandbox | What is seen when it does not fit | To a Container |
|---|---|---|---|
| Read a `.docx` file as text | Any real document | Status `timeout` beyond some 50 MB of XML | Practically never for size |
| Read `.doc`, `.rtf`, `.odt`, a PDF, or a file with a password | Not at all (a presentation `.pptx` is read by `pptx2txt`, §5.20) | `not a .zip archive…` or `not a document in the .docx format`, exit code 1 | Always (LibreOffice converts them) |
| Read what is not text: bold and italics (a defined term in bold), images, headers and footers, page and line numbers, cross-references by page | Not shown by `docx2txt` | Nothing: the text is whole, the rest is absent without a message | When the task depends on it |
| Fill a template | Parts up to 8 MiB of XML; values are text. A row or a block for every item of a list, measured to 10,000 items; no conditions, no list in a list | `more than 8 MiB`; or the placeholders `--list` shows do not cover the task | A template with conditions or nested lists, or values that are images |
| Write a new document | With `md2docx` (§5.21), from Markdown: headings, numbered clauses, lists, tables and their look, bold and italics, links, pictures (PNG, JPEG), charts of seven kinds, numbered captions, a list of headings (`[[toc]]`), a header, a footer and page numbers, the paper and its margins. One plain look; a firm's own is a template for `docxfill` | | A letterhead, columns, footnotes, anything laid out by hand |
| Change a document and keep it a Word file | With `docxedit` (§5.19): replace a text, give a paragraph a new text, take one out, add one; all of these as tracked changes; comments; bold, italics, underlining, highlight; a paragraph's style; rows of a table. Parts up to 8 MiB of XML | `… is not in the document`, `… is in the document 3 times`, `there is no paragraph 99`, `it is in a tracked change already` (exit code 1, nothing written) | Accepting or rejecting single tracked changes (all of them at once: `--accept-all`, `--reject-all`), a change of formatting that is itself tracked, text moved across paragraphs with its formatting, a table's columns, images |
| Compare two versions | `diff` of the two texts, by paragraph | | When the result must be a Word file with tracked changes |
| Give a PDF, or anything laid out in pages | Not possible | | Always |

Lists (17 December 2026), measured in the native emulator on an invoice template LibreOffice wrote, with a block of two paragraphs for two parties and a row of three cells: 1,000 items filled and read back in 130 million instructions; 10,000 items filled in 929 million, 26 MiB of memory, a document of 238 KB, read back by `docx2txt` in a further 356 million. Some 20,000 rows are therefore the bound of one command. `cargo test` fills that template (one placeholder of the row cut in three by a change of type), reads the result back, checks that the styles and settings are copied unchanged, that an empty list leaves the header and the total alone, and that the refusals write nothing; templates damaged at every 5th to 1,553rd byte give an error or a file. LibreOffice 26 opened the filled invoice with its three rows in the table's own borders, and so did Word for the web (17 December 2026), with the two blocks for the parties.

**Not verified:** a document written by Microsoft Word itself (the test files are written by hand after the format's specification, and by LibreOffice); numbering by a list style that another style links to, and number formats other than numbers, letters and Roman numerals (`ordinal`, `cardinalText`), which are shown as plain numbers; a placeholder cut by a tracked change.

### 5.17 Writing Excel files: `csv2xlsx`

The other direction of §5.15, and the fourth guest program of `crates/guest-office`: an agent does its work on CSV, with `awk`, `sqlite3` or Python, and gives the result as a workbook. `scripts/build-guest.sh` writes `worker/guest/csv2xlsx` (392 KB); it is written into a sandbox like the others and is not in the image.

```sh
csv2xlsx report.xlsx result.csv                       # one sheet, named after the file
csv2xlsx --header report.xlsx --sheet Summary summary.csv --sheet Rows rows.csv
sqlite3 -csv -header data.db 'select …' | csv2xlsx --header report.xlsx --sheet Query -
csv2xlsx --header --formulas report.xlsx sales.csv    # a field "=D2*E2" is a formula
```

- **What a field becomes:** a number if it is one (`19.99`, `-7`, `1e3`); a date for `2026-12-17` and a date with a time for `2026-12-17 08:30:00`, shown in that form; a boolean for `TRUE` and `FALSE`; text otherwise. A number with zeros in front (`007`) or of more than 15 digits stays text, because it is a code and not a quantity and a sheet would change it; a date before March 1900 stays text. `--text` makes every field text.
- **`--header`** makes the first row bold and keeps it in view when the sheet is scrolled. Columns are as wide as the content of the first 200 rows, between 6 and 60 characters.
- **`--formulas`** makes a field that begins with `=` a formula; a function newer than the file format gets the prefix a file needs for it (`=IFS(…)` is written `_xlfn.IFS(…)`, or Excel shows `#NAME?`; §5.23), here and in `xlsxedit`. The file holds no value for it: the program that opens the file computes it, which the workbook asks for. Without the option such a field is text: data from elsewhere must not become formulas of the reader's spreadsheet program. `xlsx2csv` shows a formula that was never computed as an empty field.
- **Input** is CSV as `xlsx2csv`, Python and `sqlite3 -csv` write it: quotes, doubled quotes, line breaks in quotes, either line ending; `--delimiter ';'` or `tab` for other separators. What `xlsx2csv` printed comes back as the same workbook content (a test compares 40,000 rows).
- **Looks**, each for the sheet of the FILE it stands before. `--style RANGE=PROPERTIES`: the range is cells (`A1:E1`), columns (`C`, `C:D`) or rows (`1`, `2:9`); the properties, parted by commas, are `bold`, `italic`, `border` (a thin line around the cell), `wrap`, `left`, `center`, `right`, `color=RRGGBB` for the type, `fill=RRGGBB` for the cell and, last because it may hold commas, `format=` with a number format as Excel writes one (`#,##0.00`, `0.0%`, `dd/mm/yyyy`). Of two styles for a cell that say the same property the later counts, so a rule for a column and one for a row add up in the cell where they cross; a number format for a column does not make its dates numbers. `--merge A1:D1` shows cells as one, `--width C=30` sets a column's width in characters, `--filter` gives the first row the buttons that filter and sort. At most 64 styles a sheet. With three styles and a filter, 100,000 rows cost 1,614 million instructions against 1,518 million without (native emulator).
- **Conditional formats** (added 20 December 2026; `when.rs`), each for the sheet of the FILE it stands before: `--when RANGE CONDITION LOOK`, three arguments, as `--when C2:C99 '>100' fill=FFC7CE`. The condition is `>N`, `>=N`, `<N`, `<=N`, `=N`, `<>N` with a number or a text, `10..20` (both included), `contains:TEXT`, `duplicate`, `unique`, `blank`, `not-blank`, `top:3`, `bottom:3`, `top:10%`, `above-average`, `below-average`, or `formula:$C2>$F$1`, a formula written for the first cell of the range, as Excel wants it (so `$C2` with `A2:E99` colours whole rows). The look is `bold`, `italic`, `border`, `color=` and `fill=`; alignment, wrapping and a number format are refused, as Excel's dialog has none for a condition. `--when C2:C99 scale F8696B:FFEB84:63BE7B` colours each cell between two or three colours by its value, `--when C2:C99 bar 638EC6` draws a bar in each. A condition is one `conditionalFormatting` element after the merged cells, its look an entry of `dxfs` in the styles; the earlier of two has the higher priority. At most 64 a sheet. After the colour of `bar` may stand, parted by commas, `min=N` and `max=N`, the values of no bar and of a full one in place of the least and the greatest of the cells, `solid`, one colour throughout in place of one that fades to the right, and `negative=RRGGBB`, a colour for the bars of values below 0, which then go to the left of a line: `--when D2:D99 bar '63BE7B,solid,min=0,negative=FF0000'` (added 20 December 2026). `solid` and `negative=` are of the format after 2007 and are written twice, as Excel does: the bar of 2007 in the rule, which a program that knows no more shows, and the rest in the list of extensions at the end of the sheet (`extLst`, `x14:conditionalFormatting`), joined by a name made of the numbers of the sheet and the rule. `--when C2:C99 icons 3TrafficLights1` puts one of a set of small pictures into each cell by its value, in thirds, quarters or fifths of the span of the values; the sets are the 17 of the 2007 format (`3Arrows`, `3ArrowsGray`, `3Flags`, `3TrafficLights1`, `3TrafficLights2`, `3Signs`, `3Symbols`, `3Symbols2`, `4Arrows`, `4ArrowsGray`, `4RedToBlack`, `4Rating`, `4TrafficLights`, `5Arrows`, `5ArrowsGray`, `5Rating`, `5Quarters`), and `:reverse` after the name turns the order, for values of which the small ones are the good ones. After the name may stand, parted by commas (added the same day, later): `reverse`; `only`, the pictures without the values; `at=50:80`, where the second picture begins and each one after it, one number fewer than the set has pictures, rising, in parts of a hundred of the span of the values, or, with `numbers`, as values (`icons '3TrafficLights1,at=50:80,numbers'`: red under 50, green from 80). The three sets of the format after 2007, `3Stars`, `3Triangles` and `5Boxes`, are written at the end of the sheet only (`x14:cfRule` in `extLst`), as Excel writes them: a program that knows the format of 2007 alone shows nothing for them. Not written: a picture chosen for each step from several sets, steps by a formula or a percentile, "stop if true".
- **Charts** (added the same day; `chart.rs`): `--chart 'KIND; x=A; y=C,D; title=Units by region'`, one argument whose parts are parted by semicolons. Kinds: `column`, `bar`, `line`, `area`, `pie`, `doughnut`, `scatter`. `x=` is the column of the names along the axis (of the x values for `scatter`, where it is required), `y=` the columns of the values (`C,D` or `C:E`), a series each, named by its cell in the first row under `--header`; a pie or a doughnut takes one column. Further parts: `stacked` (column, bar, line, area); `labels`, each value beside its bar or point, and the share beside each part of a pie; `colors=4472C4,ED7D31`, the colours of the series, or of the parts of a pie, in place of the usual six; `line=D`, columns of a column chart drawn as lines over it; `right=D`, series read from an axis of their own at the right and drawn as lines (in a column chart they are named in `line=` too; a line chart must not be stacked), with `rtitle=` for that axis; `xtitle=`, `ytitle=`, `rows=2:20` for other rows than all the sheet has, `at=H2` for the upper left cell and `size=8x15` for the columns and rows it covers; without `at` the charts stand right of the data, one below the other. At most 16 a sheet, 50 series a chart. A chart is four parts of the file: `xl/charts/chartN.xml`, which names the cells (`'Sales'!$C$2:$C$9`) and keeps no copy of their values, so the program that opens the file reads them from the sheet; `xl/drawings/drawingN.xml`, which places the charts of one sheet on it; and the two relationship parts that lead from the sheet to the drawing and from the drawing to the charts. The colours of the series, the sizes of the titles and the grey of the grid lines are written out: the workbook has no theme, and without them LibreOffice drew no bars at all and Excel drew titles in its largest size and grid lines in black (found by opening the first files there). A chart with `line=` or `right=` holds two or three plots and, for the right axis, a second pair of axes whose axis of names is not shown; this is how Excel writes its combination charts. `trend` (added 20 December 2026) draws a straight line through the values of every series, `trend=C` of the series named, in column, bar, line and scatter charts that are not stacked: dotted, in the colour of its series, computed by the program that opens the file. A series of bars says that a bar below 0 has the colour of the others (`invertIfNegative`), and the names along the axis stand at its low end (`tickLblPos`): without the first LibreOffice drew a bar of -40 to the side of +40, without the second the names stood on the bars below 0 (found on 20 December 2026). With `trend`, `fit=` says the kind of the line (added the same day, later): `linear`, `exp`, `log`, `power`, `poly2` to `poly6` (a polynomial of that order) and `avg2` and more (the mean of so many values, up to 255); `equation` and `r2` write the equation and how well the line fits beside it. `errors=` puts bars of error up and down from every value of column, bar, line and scatter charts: `errors=5` a number, `errors=10%` a part of each value, `errors=sd` one standard deviation of the series, `errors=se` its standard error; in grey, said so because there is no theme. Not written: other combinations than lines over columns, a trend line drawn on beyond the values or through a given point, error bars to one side or of values in cells, labels with other content or in another place, a chart on a sheet of its own, a pivot chart, the kinds Excel got after 2007 (waterfall, treemap, histogram), which are another format.
- **Not written:** pivot tables, drop-down lists, pictures, a different font or size, borders of one side only, and what the two entries above leave out. For those, on small files, there is XlsxWriter (§5.12). `xlsxedit` (§5.18) writes the same looks, but for widths and the filter, into a workbook that exists.
- The sheet is written and compressed in pieces of 1 MiB, so memory is the CSV and the finished file, not the 18 MB of XML between them. The compression is the crate's own, with the format's fixed codes: a file is about the size of its CSV (3.6 MB for 100,000 rows, which the usual compression library makes 2.1 MB).

**Measured**, 17 December 2026, on Cloudflare, with the rows of §5.15 (5 columns; times at the client):

| Rows (CSV) | `csv2xlsx --header` | The file |
|---|---|---|
| 20,000 (684 KB) | 288 million instructions, 4.8 s | 713 KB |
| 100,000 (3.5 MB) | 1,453 million, 13.1 s, 11 MiB of memory | 3.6 MB |
| 140,000 (4.9 MB) | Over the limit of 2,000 million | |

So one command writes about 125,000 rows of this width (130,000 before the looks were added, which cost every cell a little), where XlsxWriter wrote 5,000 (§5.12): about what one command reads (§5.15). Of the work, two fifths are making the XML and three fifths compressing it; the sandbox's machine has no instructions for unaligned loads or for counting bits, so compression costs about three times what it does natively.

By `worker/smoke/xlsx.mjs` (now 4 checks; on the deployed Worker, which needed no deployment): a workbook of two sheets, one of 6,000 rows, written with a header and formulas, read back by `xlsx2csv` as what went in, unpacked without a checksum error by `unzip` and by Python's `zipfile`, its XML parsed by Python. `cargo test` (3 tests): kinds, names of sheets and formulas; 40,000 rows with quotes and line breaks coming back as they went in; input that is no CSV, not UTF-8 or too wide giving a readable file or an error. LibreOffice 26 opened a workbook the program wrote, showed dates as dates and computed the formulas (`=D2*E2` as 59.97), and read the 20,000 rows written on Cloudflare back as the same CSV.

**Not verified:** a file opened in Excel itself; a sheet near Excel's limit of 1,048,576 rows, which the instruction limit forbids in one command.

### 5.18 Changing a workbook: `xlsxedit`

The third task on Excel files: a workbook exists, with its formats, formulas and charts, and some of its cells are to change. `xlsxedit`, the fifth guest program of `crates/guest-office` (`worker/guest/xlsxedit`, 480 KB, delivered like the others), writes the one sheet anew and copies every other part of the file as it is, the way `docxfill` treats a document.

```sh
xlsxedit in.xlsx out.xlsx C2=1300 'A3=Power & gas' B7=         # set cells of the first sheet; B7 is emptied
xlsxedit in.xlsx out.xlsx --sheet Budget --values cells.txt    # a line CELL=VALUE for each cell
xlsxedit in.xlsx out.xlsx --column F notes.txt                 # line 1 is F1, line 2 is F2
xlsxedit in.xlsx out.xlsx --rows more.csv                      # below the last row
xlsxedit in.xlsx out.xlsx --add-sheet Rates rates.csv          # a new sheet, as csv2xlsx writes one
xlsxedit in.xlsx out.xlsx --formulas 'E9==SUM(E2:E8)'          # the value "=SUM(E2:E8)" as a formula
xlsxedit in.xlsx out.xlsx --style 'A1:F1=bold,fill=DDEBF7' --style 'C=format=#,##0.00' --merge A8:C8
```

- **A value** is typed as `csv2xlsx` types a field (§5.17). A cell that is written over keeps its format, so a price stays a price; a date keeps the cell's format if that is a date format, and otherwise gets the workbook's short date format, which the program adds to the styles (two formats, for a date and for a date with a time, shown as the reader's country writes them).
- **What is kept:** every member of the archive the change does not concern, byte for byte (a test compares them): other sheets under `--keep-results`, shared strings, theme, charts, drawings, images, macros. In the changed sheet: every other cell, the rows' heights, the columns' widths, merged cells, conditional formats.
- **The results of formulas are taken out**, on every sheet, when the command changes a value (a cell, a column, added rows or a sheet; since `--sort` and `--delete-sheet` were added, a command of looks, names, a deleted sheet or a sort alone leaves them, because nothing they were computed from has changed, and the sheets it does not change are then copied as they are), because they were computed from the cells as they were, and a total that is no longer true is worse than none. The workbook is marked to be computed when it is opened (`fullCalcOnLoad`), which Excel and LibreOffice do. Until then a formula has no value: `xlsx2csv` shows an empty field. `--keep-results` leaves the old results in, and then only the named sheet is written anew. `xlsxcalc` computes them again (§5.23).
- **Also taken out:** the calculation chain (`xl/calcChain.xml`), which lists the cells with formulas and would name cells that no longer have one; the spreadsheet program makes it again. And the sheet's `dimension`, which is no longer true and is optional.
- **Looks.** `--style RANGE=PROPERTIES` takes the ranges and properties of `csv2xlsx` (§5.17). The style a cell gets is **its own with the properties changed**: the program copies the cell's style in `xl/styles.xml`, with its font, and changes in the copy what was asked, so a bold cell that gets a fill is bold with a fill, and a price that gets a border keeps its number format. The styles the workbook had are not touched (a test compares them), new ones follow them, and one is made once for each old style and combination of rules, not for each cell. A date under a number format that is not a date's stays a date. A range of cells (`A1:E9`) gets the look whole: cells the sheet does not have are made, empty, at most 50,000 a command. Of a whole column or row (`C`, `2:3`) the cells the sheet has get it, and those the same command writes (`--rows`, `--column`). `border` replaces the borders a cell had by a thin line on four sides. `format=` must be the last property; `C=format=0.0%,right` is refused, since the rest would be part of the format.
- **`--merge A8:C8`** adds a merged range to those of the sheet. A range that shares a cell with one that is merged already, in the sheet or in the same command, is refused and nothing is written (`I3:J4 cannot be merged: H2:I3 is merged already and shares cells with it`): Excel calls a file with such ranges damaged. The cells keep their values; Excel shows the first.
- **Refused:** a cell from which other cells take their formula (the origin of a shared formula, as filling a formula down makes them): `C1: other cells take their formula from this one; it cannot be written over`, exit code 1.
- **`--rename-sheet OLD NEW`** gives a sheet another name, if nothing in the workbook names it. The program looks in every part under `xl/` for `Old!` and `'Old'!`, as a formula, a chart or a named range writes a sheet, and refuses if it finds one (`the sheet "Budget" is named in xl/worksheets/sheet2.xml …; it keeps its name`), because those would point at a sheet that is not there: it does not rewrite formulas.
- **`--sort` on a sheet a chart shows** is no longer refused (20 December 2026): a chart shows the cells of its range in whatever order they are, and is right afterwards, as in Excel. A sheet that a formula, a named range or a table names is still refused.
- **`--delete-sheet NAME`** (added 17 December 2026) takes a sheet out: its entry in the workbook's list, its relationship, its content type, its part, and with it the part's own relationships, a printer's settings no other sheet uses, and (since 20 December 2026) its drawing with the charts on it, what says how those look (`chartStyle`, `chartColorStyle`), the pictures no other part shows, and the content types of all of them. The names that belong to the sheet (its print area, the range of its filter) go with it, and those of the sheets after it are numbered anew (`localSheetId`), as is the sheet in front (`activeTab`). Refused, with nothing written: a sheet that a formula, a chart, a pivot table's source or a named range names (the search of `--rename-sheet`, and `sheet="…"` in a pivot cache); a sheet with a table, comments or anything else of its own beyond links, printer settings and a drawing of charts and pictures, and a drawing that leads to anything else (a chart with a workbook of its own inside, a diagram), because those parts would be left without an owner and are not followed further; the sheet's own charts name it and are no reason to keep it, another sheet's chart is; the last sheet that is shown; the sheet the same command changes.
- **`--sort COLUMN[:desc]`** (added the same day) puts the rows of the sheet in the order of a column, and of further `--sort` where the first leaves rows equal (eight at most); `--header` keeps the first row. Numbers come before texts, texts before TRUE and FALSE, a cell without a value last in either direction; texts are compared in lower case by code point, which is not the alphabet of every language (`é` comes after `z`); dates are numbers. The order is stable. Whole rows of cells move, with their styles, and each cell is given its new address; the row elements stay, so a row's height belongs to its place, as in Excel. Refused, with nothing written: a sheet with a formula (its references would point at other rows), merged cells, links or comments (which are kept by address outside the cells), and a sheet that any other part names, save by the names a spreadsheet program makes for a filter's range and a print area. `--sort` is not combined with changes to cells in one command, since addresses mean something else afterwards. The texts of shared strings are looked up where the sort needs them (`sorted.rs`).
- **`--insert-rows FIRST[:LAST]` and `--delete-rows FIRST[:LAST]`** (added 20 December 2026; `rows.rs`) put empty rows where the rows FIRST to LAST are, which go down with all below them, or take those rows out, so that the rows below come up. Every reference to a cell that has another row afterwards is written anew, as Excel does it:

  | A reference | After `--insert-rows 5:6` | After `--delete-rows 5:6` |
  |---|---|---|
  | `A4`, `A7`, `$B$8` | `A4`, `A9`, `$B$10`: a fixed row (`$`) moves too | `A4`, `A5`, `$B$6` |
  | `A5` | `A7` | `#REF!` |
  | `SUM(A1:A9)` | `SUM(A1:A11)`: a range the rows are put into grows | `SUM(A1:A7)`: one that loses rows shrinks |
  | `SUM(A5:A6)`, `SUM(5:6)` | `SUM(A7:A8)`, `SUM(7:8)` | `SUM(#REF!)` |
  | `SUM(A:A)`, a name, `Other!A7`, `[1]Data!A7`, `"A7"` | As they are | As they are |

  This holds for the formulas of the sheet, for those of every other sheet that name it (`Data!A7`, `'My data'!A7`, without regard to capitals), for named ranges, and on the sheet itself for merged cells, the rules for a look (conditional formats) and for what a cell may hold (their ranges and their formulas), links on cells and the cells links lead to, the range of the filter with its name, the extent, the selection and the first cell below rows that stay in view. A merged range that is one cell afterwards is no longer merged; a rule, a link or a filter all of whose cells went goes with them; the order rows were last sorted in (`sortState`) is forgotten. A formula is not parsed for this but searched for references, so one with a function `xlsxcalc` does not know is rewritten as well: texts in quotes, names of functions (`LOG10(`), references to other workbooks and to columns of tables are passed over. A formula several cells share (`t="shared"`) is written out as each cell's own first, on the sheet itself always and on another sheet when it names the sheet, because the cells of such a group no longer differ by their place alone. New rows get the look of the row above them (its height and the styles of its cells), as in Excel. The results of formulas are taken out as for a changed value. The output counts the references that were to nothing but deleted rows and names the first (`8 references were to nothing but those rows and are #REF! now, the first in Data!B10`): the agent decides whether that was meant.
  **Charts and pictures follow** (added 20 December 2026). Every chart of the workbook (`xl/charts/chartN.xml`) that names the sheet has its ranges rewritten like a formula's, so a chart over `$C$2:$C$9` shows `$C$2:$C$11` after two rows were put in, and what is written into them appears in it; the values a chart kept beside a range that changed (`numCache`, `strCache`) are left out, because they are those of other cells now, and the spreadsheet program reads them from the sheet; a range that lost all its rows is `Sheet!#REF!` and is counted in the output. What lies on the sheet, charts and pictures, is moved by the corners of its anchor in the drawing: below new rows it moves down, over them it grows, and likewise for rows taken out; an anchor that moves with its cells but keeps its size (`editAs="oneCell"`) keeps it, one that is fixed (`absolute`) stays, and what lay only on rows that went keeps its height. A conditional format or a validation rule whose first row is taken out has its formula written for the row that is first afterwards, as Excel does it: the rule `$E2>$D2*0.65` on `A2:E9` is the same rule on `A2:E7` after rows 2 and 3 went, not `#REF!` (it was `#REF!` until this was found while testing what `csv2xlsx` now writes).
  **Refused, with nothing written:** a sheet with a table, comments, a pivot table, page breaks between rows, a data table, small charts in cells and rules of the newer kind (`extLst`) other than bars and icons whose ends and steps are numbers, which are rewritten as the older rules are; one all of whose cells go is left out, and with the last of them the list that held them and, if nothing else is in it, the sheet's list of extensions (`pruned` in `rows.rs`): Excel repaired a file that kept the empty list (found on 20 December 2026 with `office-check/11b`), a shape that shows the text of a cell, or any element with a range the program does not know; a sheet a table, a pivot table or a chart of the newer kinds (`chartEx`) names from elsewhere; a formula over several cells (an array formula) that the rows would cut; a reference through several sheets that include the sheet (`Jan:Mar!A7`); rows that would go past row 1,048,576; more than 10,000 new rows in a command; together with any other change, and more than one such option in a command, because the rows have other numbers afterwards. Columns are not put in or taken out.
  **Checked** (20 December 2026): on six workbooks, 172 times rows were put in at one place and another; computed by `xlsxcalc`, every formula had the value it had before, but those that count empty cells or rows of a range that grew (`COUNTBLANK`, `ROWS`, `INDEX` by number), and after the same rows were taken out again every formula and named range was the text it had been. LibreOffice 26 opened six of the results and computed the values `xlsxcalc` computed (1,078 formulas in the largest), with one difference that is LibreOffice's: it reads a `#REF!` that stands alone in a formula as a name and shows `#NAME?` where Excel shows `#REF!`. 4,800 workbooks with XML changed at random ended with a file or an error; one crash that came up was in the older code that takes results out (a result before its cell), and is corrected. Measured in the sandbox: 20,000 rows of 5 cells with 40,000 formulas, 943 million instructions and 14 MiB (803 million with `--keep-results`; setting a cell of the same sheet costs 461 million); 20,000 rows of values, 653 million. About 40,000 rows of that shape are the most for one command. **Verified in Excel for the web** (20 December 2026; `office-check/7a-rows-inserted.xlsx` and `7b-rows-deleted.xlsx`): a workbook of two sheets with 42 formulas that name the other sheet, a filter and merged ranges, after rows were put into both sheets, and after the new rows were filled and taken out again, opened without a repair, and all 42 formulas had the value they had before. Two more the same day: `7c`, with a conditional format, two validation rules, two links, a named range and the filter's name, after two rows were put in (no repair; 30 formulas with their values; the format colours the same three numbers, a new row offers the validation list and has the rule for whole numbers up to `=$C$12`, the total that moved, the link leads to the cell that moved and the link on a cell that moved still leads to the other sheet, the name selects the range that grew, the filter lists blanks for the new rows); and `7d`, where two rows that formulas name were taken out (no repair; the 8 formulas that named only those rows show `#REF!`, the other 22 the values `xlsxcalc` computed). Excel for the web answered the first opening of `7c` with "We ran into a problem completing your request" and opened it on reloading; it was not seen again.
- **`--when` and `--chart`** (added 20 December 2026; `adorn.rs`) add conditional formats and charts to a sheet of a workbook that exists, with the arguments of `csv2xlsx` (§5.17); with `--header` the first row names the series. In a command of their own: no cell changes, so every part but those named here is copied as it is and every result of a formula stays. A condition is put after those the sheet has, with a priority after theirs, so the sheet's own are asked first; its look is added to the list of such looks in the styles (`dxfs`), which is made if there is none. A chart is a new part `xl/charts/chartN.xml` under a number no part has. If the sheet has a drawing, the chart's anchor is added to it, with its own declarations of the namespaces because another program's drawing may name them otherwise, and a number after the greatest any shape there has; if it has none, a drawing is written and the sheet gets the element that leads to it, in the place the format wants it (before `legacyDrawing`, `tableParts` and the like; the program finds that place among the children of the sheet's root, not by searching the text, since `extLst` also stands inside a rule). The relationship parts and the content types get their entries. Without `at=` a chart stands right of the sheet's columns, which may be where the sheet already has one: say `at=`.
- **`--rows FILE.csv --extend`** (added the same day): what ended at the last row the sheet had takes the new rows in. After the rows are written the result is read again and rewritten by the code of `--insert-rows` with a third kind of change (`Change::Extend` in `rows.rs`) under which no cell has another place and a range that ended at that row ends at the new last row: in the formulas of every sheet (`SUM(Sales!B2:B9)`), in charts, named ranges, conditional formats, validation rules and the filter. A range that ended above the last row stays, as do single cells, merged cells and links. Excel does not do this for rows typed below a range, so it is an option, and it is for a sheet whose last row is data: below a row of totals the totals would count themselves in, and `--insert-rows` above that row is the way. Not with `--rename-sheet` or `--delete-sheet`; a sheet `--insert-rows` refuses (a table, comments) is refused here too.
- **Not done:** inserting or deleting columns, sorting a sheet with formulas, renaming or deleting a sheet that formulas name, anything that would move cells that formulas and charts point at, but rows put in or taken out; rows added at the end of a sheet (`--rows`) are not taken into a chart's range, as they are in no formula's (put rows in above the last one for that); no width or filter is made in a workbook that exists; a merged range is not parted again. `--style` needs a workbook with styles (`xl/styles.xml`), which every spreadsheet program writes.
- **Bounds:** a sheet of more than 24 MiB of XML is refused (`more than 24 MiB`), because it is in memory whole.

**Measured**, 17 December 2026, on Cloudflare (sheets of 5 columns; times at the client):

| The change | Instructions | Time, memory |
|---|---|---|
| The budget of the tests (LibreOffice's, 2 sheets): cells, a column, a row and a sheet of 6,000 rows | 218 million | |
| 2 cells in 20,000 rows | 595 million (with `xlsx2csv` of the result) | 5.3 s, 7 MiB |
| A new column of 50,000 cells in 50,000 rows | 1,173 million | 11.7 s, 17 MiB |
| 1 cell in 100,000 rows | 1,788 million | 16.5 s, 27 MiB |
| In a workbook `csv2xlsx` wrote from 20,000 rows: 1 cell; a look for a row and a column (20,005 cells) and a merged range | 408 million; 433 million | native emulator, 8 MiB |
| In one it wrote from 100,000 rows: 1 cell; a number format for a column (100,001 cells) | 2,056 million; 2,169 million: both over the limit | native emulator, 33 MiB |
| Sorting by two columns, in workbooks `csv2xlsx` wrote with two columns of text, two of numbers and a date: 20,000 rows; 50,000; 80,000 | 746 million; 1,884 million; 3,032 million and 52 MiB, over both limits | native emulator, 13 and 33 MiB. Some 50,000 rows of 5 columns are the bound; most of the cost is compressing the sheet again |
| Deleting, or renaming, a small sheet of the workbook of 80,000 rows | 865 million | native emulator, 29 MiB: the large sheet is read to see that it does not name the other, and copied |

A look costs little beside the reading and writing of the sheet: about 1,100 instructions a cell. A workbook `csv2xlsx` wrote holds its text in the sheet and costs more to change than one with shared strings: about 95,000 rows of 5 columns a command.

The cost is that of the sheet, read and written, not of the change: one cell costs what a whole column does. A sheet of 100,000 rows of 5 columns is the bound of a command; and since the results of formulas are taken out of every sheet, the bound is on all sheets of the workbook together unless `--keep-results` is given.

By `worker/smoke/xlsx.mjs` (5 checks now, on local `workerd` and on the deployed Worker, which needed no deployment): LibreOffice's budget changed in cells, a column, a row and a sheet, read back by `xlsx2csv` as expected, unpacked without a checksum error, its theme identical to the original's. `cargo test` (3 tests): the same on the host with every kept part compared byte for byte and the checksum of every member verified; a workbook with a chart, an image, a calculation chain, rows and cells without references and a shared formula; 24 damaged workbooks, which give an error or a file and no crash. LibreOffice 26 opened the changed budget and computed it: the row's total 15,600 from the new price, the sum 16,866 with the new rows inside its range, and on the other sheet, which was not named, the yearly 16,866 and monthly 1,405.5 that depend on it.

Sorting and deleting a sheet: `cargo test` sorts by numbers, texts and dates in both directions with empty cells, in a workbook `csv2xlsx` wrote and in one LibreOffice wrote with shared strings, a filter and a print area, deletes sheets there and checks the names that follow, and checks every refusal; the smoke test (9 checks now) does so in a sandbox, on local `workerd` and on the deployed Worker. LibreOffice 26 opened the sorted and the reduced workbooks and wrote them again with the same rows and sheets.

**Verified in Excel for the web** (20 December 2026, after that; the files are `office-check/11a` and `11b`): in the first, after `--insert-rows 4:5`, stars by values of one's own (empty under 100, half from 100, full from 250), boxes in fifths and triangles in the other order, each in the rows it had; a line of the mean of three values and bars of the standard error on columns; a curve of the second order through points with `y = -0.002x² + 21.256x - 81.265` and `R² = 0.9991` beside it and bars of a tenth of each value; a line chart with bars of 300 and a logarithmic line named "Log. (Revenue)"; bars with a standard deviation and an exponential line. The second, a sheet from which all rows under a bar of one colour and under icons were deleted, was first opened with "Workbook repaired": the list of newer rules was left empty. With that list taken out it opens without a message. The smoke test has 15 checks.

**Verified in Excel for the web** (20 December 2026, last but one; the files are `office-check/10a` and `10b`): two workbooks opened without a repair. In the first, after `--insert-rows 4:5`: traffic lights, arrows in the other order and green bars of one colour that end at 8000 in the rows they had; a dotted line through the columns of a chart and through one of two series of points, named "Linear (Revenue)" in the legend; on the second sheet bars to the left in red for -40 and -15, arrows added by `xlsxedit`, and a bar chart with those two bars to the left of 0 and the names at the left edge. The second is that workbook with a picture, after `--delete-sheet` of the sheet with two charts and the picture: one sheet, its chart and its bars. Seen there: an icon takes room in the cell, so a column as wide as its numbers shows `##`; widen it (`--width`). The smoke test has 14 checks.

**Verified in Excel for the web** (20 December 2026, later; the files are `office-check/9a` to `9d`): four more workbooks opened without a repair. A sheet with a picture and a chart after `--insert-rows 4:5`: the picture stands two rows lower, at row 14. The seven charts after `--delete-rows 2:3`: six bars in place of eight, a pie of two parts in place of four, the upper charts two rows shorter and the lower ones two rows higher. A workbook of two sheets to which `xlsxedit` added two conditions and two charts and then, with `--rows … --extend`, two rows: columns with two lines over them, one read from an axis at the right with its title, values beside the marks, the colours asked for, the new rows in the chart and under both conditions, the filter over all rows, and on the other sheet `SUM` over the longer ranges (1865 and 38000, as `xlsxcalc` computed). And a workbook LibreOffice wrote, with seven charts and its own conditional formats, to which a condition and an eighth chart were added: all eight are shown. Seen there: the parts of a pie that came in by `--extend` have Excel's colours, not those of `colors=`, because a pie's colours are said for each part it had when it was written.

**Verified in Excel for the web** (20 December 2026, charts and conditional formats; the files are `office-check/8a` to `8d`): four workbooks opened without a repair. One with twelve conditions on two sheets showed each as LibreOffice 26 did (cells over 200, between 100 and 200, with a text, empty, the two largest, below the average, equal to a text, a formula for whole rows, duplicates, two colour scales, bars). One with seven charts showed a column, a stacked bar, a line, a stacked area, a pie, a doughnut and a scatter chart with their titles, axis titles and legends. The same after `xlsxedit --insert-rows 4:5` and values written into the new rows: the column chart has ten bars with the two new ones, the pie six parts in place of four, and the charts are two rows taller. And the conditions after `--delete-rows 2:3`, the first rows of every range: each row has the look it had. The smoke test `worker/smoke/xlsx.mjs` (13 checks now, on local `workerd` and on the deployed Worker, which needed no deployment) writes three charts and three conditions in a sandbox, reads every part as XML with Python, and takes a row out; then adds a chart and a condition to that workbook, adds rows with `--extend`, and sorts the sheet.

**Verified in Excel for the web** (17 December 2026): a workbook `csv2xlsx` wrote with styles, a filter and a formula, then changed by `xlsxedit` (a cell, a merged range, a look for a row), opens for editing without a message, the header bold on blue with its filter buttons, prices with two decimals, dates as dates, and the total computed anew from the changed cell (1,800); the workbook sorted by `--sort C:desc` has its rows by units, 300 first, under the header; the one with a sheet deleted and the other renamed has the one sheet `Orders`. **Not verified:** a workbook written by Excel itself; the desktop Excel; a real chart surviving (the test's chart is a part with a chart's name and place, which is copied untouched as any part is); pivot tables and tables with a header (`ListObject`), whose ranges, like a chart's, do not follow added rows.

### 5.19 Changing a Word document: `docxedit`

The task `docxfill` (§5.16) leaves open: the document is not a template, and a clause in it is to be reworded, struck or added. `docxedit`, in `crates/guest-office` (`worker/guest/docxedit`, 462 KB, delivered like the others), changes text in the XML where it stands and copies the rest of the file.

```sh
docxedit --list contract.docx                      # every paragraph of the body with its number
docxedit in.docx out.docx --replace 'thirty (30) days' 'forty-five (45) days'
docxedit in.docx out.docx --all --replace 'the Supplier' 'the Vendor'
docxedit in.docx out.docx --set 41 'The Buyer shall pay within 45 days of invoice.'
docxedit in.docx out.docx --delete 57 --insert-after 41 'Late payment bears interest at 4% a year.'
docxedit in.docx out.docx --track --author 'J. Smith' --replace 'thirty (30) days' 'forty-five (45) days' --delete 57
docxedit in.docx out.docx --comment 41 'Is 45 days agreed with the client?'
docxedit in.docx out.docx --bold 'Confidential Information' --style 12 'Heading 2' --add-row 30 'Cable|€ 5' --delete-row 28
docxedit --styles contract.docx                    # the paragraph styles the document has
```

- **`--replace OLD NEW`** looks for OLD within a paragraph, in the body, tables, headers, footers and notes, also where Word stores it in several pieces. OLD must stand in the document **exactly once**, or nothing is written: `"…" is in the document 3 times … (give more of the text, or --all for every place)`, `"…" is not in the document`. So a change cannot land in a clause that was not meant, and a text the agent only believes is there is reported. `--all` allows every place.
- **`--set N TEXT`**, **`--delete N`**, **`--insert-after N TEXT`** work on paragraphs of the body by the numbers `--list` prints. The numbers are always those of the document that is read, whatever else the same command changes, so several changes can be given at once without counting anew.
- **Formatting.** New text takes the formatting of the place where the old began; a paragraph that is added is formatted like the one it follows, and numbered with it: after a deletion or an addition Word renumbers the clauses, as it would by hand (`docx2txt` of the result shows it). A line break in TEXT is a line break in the document.
- **What must stay** stays: the only paragraph of a table cell and a paragraph that ends a section are emptied, not taken out (`emptied 1` in the answer), because a document without them does not open.
- **Tracked changes** (`--track`, with `--author NAME`, by default `Agent`, and `--date YYYY-MM-DD`, by default the sandbox's clock). The same changes are then proposals: a replaced text stays in the file as deleted (`w:del`) and the new one follows it as inserted (`w:ins`), in the type of the place where the old began; a deleted paragraph keeps its text as deleted, and the end of the paragraph **before** it is marked deleted; an added paragraph has its text marked inserted, and the end of the paragraph it **follows** is marked inserted (of several added in one place, each end but the last); an added or deleted row carries the mark in its properties. The end of a paragraph is thus marked for what follows it. The reason is Word's rule, seen in Word for the web: when the end of a paragraph goes, the paragraph and the next become one **with the properties of the first**. Until 17 December 2026 the program marked a deleted or added paragraph's own end, which LibreOffice and this project's own reading took as meant, and which Word resolved wrongly: accepting the deletion of a list item made the clause after it an item of the lower list, and rejecting an added clause made the bullet after it a numbered clause. A paragraph that follows no paragraph (the first of the body or of a cell, one after a table, one after the end of a section) cannot be taken out so: it is emptied, with its text as deleted, and counted as `emptied`. The reader accepts or rejects each in Word. To write them the program cuts the runs of the paragraph where the text begins and ends, so a text Word stored in three pieces is three deletions and one insertion. Every change gets a number above the largest in the document, so a second round does not repeat those of the first. **Refused:** a text that is itself in a tracked change (`it is in a tracked change already; accept or reject that first, or change the text without --track`). `docx2txt` reads the result as accepted, and with `--changes` shows both sides.
- **Comments.** `--comment N TEXT` puts a comment on paragraph N, with the author and the date. The part `word/comments.xml` gets it, or is made, with its entry in the list of parts and of relationships.
- **Type.** `--bold TEXT`, `--italic TEXT`, `--underline TEXT` and `--highlight TEXT` (yellow) find a text as `--replace` does, once unless `--all`, and make it a run of its own with that property; what the text had (a font, a size) it keeps. They are not tracked: `--track` does not make them proposals.
- **Style.** `--style N NAME` gives paragraph N a paragraph style the document has, by its name as Word shows it or its id (`Heading 2`, `heading 2`); `docxedit --styles FILE` lists them. A style the document does not have is refused: the program does not invent one.
- **Rows.** `--add-row N 'A|B|C'` adds a row after the row of the table that paragraph N is in: a copy of that row, with its widths and borders, and in each cell the text given (fewer texts leave cells empty, more are refused). `--delete-row N` takes the row out; the only row of a table stays. A row whose cell holds a table is not copied.
- **A comment on some words** (added 17 December 2026). `--comment-on TEXT COMMENT` finds a text of the body as `--replace` does, makes the runs it is in end and begin at its ends, and puts the comment's range around it. The text must stand in the body exactly once, also with `--all`. It may be in a tracked change, also with `--track`: only replacing such a text is refused.
- **Accepting or rejecting all changes** (added the same day; `revisions.rs`). `--accept-all` and `--reject-all`, each in a command of its own, resolve every tracked change in the body, headers, footers and notes:

  | In the file | Accepted | Rejected |
  |---|---|---|
  | Inserted text (`w:ins` around runs), a text moved to here (`w:moveTo`) | The mark goes, the text stays | Taken out |
  | Deleted text (`w:del`), a text moved from here (`w:moveFrom`) | Taken out | The mark goes, and `w:delText` is `w:t` again |
  | The end of a paragraph marked as inserted | The mark goes | The paragraph is joined to the next one, and the result has the properties of the first, as in Word |
  | The end of a paragraph marked as deleted | Joined to the next one, likewise | The mark goes |
  | A row of a table marked as inserted; as deleted | The mark goes; the row goes, and the table with it if all its rows go | The row goes; the mark goes |
  | A change of formatting (`w:rPrChange`, `w:pPrChange` and the like, which hold what the properties were) | The record of the old goes | Left as a tracked change, counted and reported: putting the old properties back is not done |

  The marks around moved text go either way. Tracked changes of table cells (`w:cellIns`, `w:cellDel`, `w:cellMerge`) are refused with nothing written. A paragraph that ends a section keeps its end. Comments are not touched. The output says how many changes were resolved; a second run finds none.
- **Not done:** accepting or rejecting some changes and not others; rejecting or tracking a change of formatting; replies to comments; columns of a table; a text that runs over two paragraphs is not found; fields such as cross-references to a clause number keep their old text until Word updates them.
- **Bounds:** parts up to 8 MiB of XML, as `docxfill`.

**Measured** in the native emulator, 17 December 2026 (instruction counts are the same on every host): `--list` of 3,000 paragraphs, 49 million instructions; 999 replacements, a paragraph set and one deleted among 3,000 paragraphs, 59 million; one replacement among 18,000 paragraphs (6.6 MB of XML), 407 million and 23 MiB of memory (317 million before the program knew the runs of a paragraph, which tracked changes need); the same as a tracked change, 596 million; 999 tracked replacements, a tracked deletion and a comment among 3,000 paragraphs, 150 million.

By `worker/smoke/docx.mjs` (5 checks then, 7 since `md2pptx` and the lists of `docxfill`, on local `workerd` and on the deployed Worker, which needed no deployment): in the document LibreOffice wrote, a text replaced, a placeholder that was cut in three replaced, a list item deleted and one added, the result read back with the list renumbered and unpacked without a checksum error, and a text that stands twice refused with nothing written. `cargo test`: the same with the parts that were not touched compared byte for byte, a clause reworded where it carries tracked changes, a footnote changed, an empty paragraph given text; and both new programs on 30 damaged files without a crash. LibreOffice 26 opened the edited document and showed the changes, the list renumbered.

Tracked changes, comments, type, styles and rows (added the same day): `cargo test` reads a tracked result back as accepted and with its changes, checks that the numbers of a second round are new, that a second comment joins the first, and the refusals; the smoke test (6 checks) does the same in a sandbox. LibreOffice 26 read the result with 4 insertions and 4 deletions by the author and date given, the comment, the bold and italic words, the highlight, the heading and the new row. The bug found on the way: a paragraph added after one, with the next one deleted in the same command, was lost when the two touched in the file; the order of changes at one place is now fixed (`apply` in `docx.rs`).

Accepting, rejecting and comments on words: `cargo test` writes tracked changes into the document LibreOffice wrote (replacements, a paragraph set, one deleted, one added, a row added and one deleted: 16 changes), and checks that accepted it reads, with `--changes`, exactly as the tracked document read without, that rejected it reads exactly as the document before the changes, paragraph numbers included, that the comment and the untouched parts are kept, and that a second run finds nothing; on the contract with a moved text, an inserted paragraph end and a change of formatting it checks the joined paragraph and the count that is left; documents damaged at every 5th to 1,553rd byte give an error or a file. The smoke test (8 checks now) does the same in a sandbox, on local `workerd` and on the deployed Worker. Measured in the native emulator: 4,000 tracked replacements among 3,000 paragraphs (8,000 changes) written, then accepted, in 440 million instructions together, 11 MiB; the text of the rejected document has the checksum of the original's. LibreOffice 26 opened the accepted and the rejected document with no change left in either, and showed the comments on words as annotations.

**Verified in Word for the web** (Microsoft 365, 17 December 2026; the files of `office-check/`, uploaded to OneDrive and opened for editing): the tracked document opens without a message about repair, with the insertions and deletions under the author's name, the added row and the deleted row marked, the comment on the paragraph and the comment on the words `Client shall pay` beside them. "Accept All Changes" gives the clauses 1, 2, 3 with one item under the first, and "Reject All Changes" the document as it was, the bullet a bullet: both as `--accept-all` and `--reject-all` give them, after the correction above, which this check brought about (`cargo test` now holds the marks and the numbering of the neighbours). **Not verified:** the desktop Word, which may be stricter; a document with changes Word itself made, resolved by `--accept-all` and `--reject-all`; one change accepted and another rejected in Word, one by one.

### 5.20 PowerPoint presentations: `pptx2txt`

A presentation (`.pptx`) is the same kind of file as a Word document. `pptx2txt` (`worker/guest/pptx2txt`, 371 KB) prints its text, so that an agent can read, search and summarise a deck.

```sh
pptx2txt deck.pptx              # every slide: "# Slide 3", then its text
pptx2txt --notes deck.pptx      # with the speaker's notes, each line after "Note: "
```

Slides come in the order of the presentation, which is not that of the files in the archive. A paragraph is a line; the title of a slide follows `## `; a lower level of a list is two spaces further in for each level; a row of a table is `| cell | cell |`. The slide number, the date and the footer, which are on every slide, are left out, and so is the text a file carries a second time for older readers.

**Not read:** pictures, charts and diagrams (SmartArt), which are not text; the layout; the master's and the layouts' own text. **Not possible:** changing a presentation; a new one is written by `md2pptx` (§5.22).

By the same smoke test and `cargo test`: a presentation written by hand after the format, with slides in another order than their files, a title, three levels of a list, a table and notes, gives the expected text; one LibreOffice 26 wrote, with a nested list, a table and notes, is read whole. Reading costs under 7 million instructions for these. **Not verified:** a presentation written by PowerPoint itself; a large deck.

### 5.21 A new Word document from Markdown: `md2docx`

For a letter, a memo or a first draft there is no template to fill. `md2docx` (`worker/guest/md2docx`, 418 KB) writes a document from the text an agent writes most easily.

```sh
md2docx draft.md draft.docx
md2docx --number-headings --page-numbers contract.md contract.docx
printf '# Note\n\nShort **text**.\n' | md2docx - note.docx
```

What is read: headings `#` to `######`; a title (`% Title` as the first line); paragraphs; lists with `-` or `1.` in levels by indent, each numbered list counting from 1, its lower levels as `(a)` and `(i)`; tables of lines that begin with `|`, the first row a header if a line of dashes follows it; quotations (`>`); code between lines of three backticks; `---` alone as a page break; in a line `**bold**`, `*italic*`, `` `code` ``, `~~struck~~`, `[text](address)` as a link, and `\` before a character that stands for itself. A mark that is not closed is text, and `_` or `*` within a word is a character (`file_name`, `2*3`).

**Pictures, charts and captions** (added 20 December 2026; contract 04, steps R1, R2 and R4). A line `![Caption](photo.jpg)` is a picture: a PNG or a JPEG, seen from the folder of the Markdown file, copied into the document as it is and not compressed again (`zip::Writer::store`). The program reads only its size (`picture.rs`: of a PNG from its first part, of a JPEG from the part that begins the picture) and gives it that size at 96 points an inch, the width of `{width=12cm}` after the line (cm, mm, in), and never more than the width of the text or four fifths of its height. A picture named twice is in the file once. A block that begins with ` ```chart ` and the words of `csv2xlsx --chart` (§5.17) is a chart of the CSV lines in it: all seven kinds and every option, without `at=` and `rows=`, with `size=14x8` in centimetres (15 by 8 without it), `caption=` and `noheader`. The chart part is the one `chart.rs` writes for a sheet, with the values kept beside every reference (`numCache`, `strCache`; `Chart::with_values`), because Word has no sheet to read them from; the references name the sheet `Sheet1` of a workbook of those figures inside the document (step R3, added the same day): `word/embeddings/Microsoft_Excel_WorksheetN.xlsx`, written by the code of `csv2xlsx` (`figure::workbook`), stored without compression again, with an `Override` content type, and named by the chart's `externalData` through `word/charts/_rels/chartN.xml.rels`, so that "Edit Data" opens it. The test reads every such workbook back with `xlsx2csv`; LibreOffice draws the charts with it. **Verify**: "Edit Data" in Word, which was not tried (the browser could not hand a file to Word for the web's upload; `office-check/CHECKLIST.md`, section 12). A caption is a paragraph of the style `Caption` under its picture or chart, which is kept on its page; it begins "Figure 1: " with a field (`SEQ Figure`) that holds the number the program counted, so that a program that computes no fields shows it and Word renumbers it; `--no-caption-numbers` leaves that out. A document without pictures and charts is what it was before, to the byte: the namespace of drawings, the style and the content types are written only when used. Refused, by line: a file that is not a PNG or a JPEG whose size can be read, one over 4 MiB, more than 64 pictures or 10 MiB of them, more than 32 charts or 2,000 lines in one, a column the figures have not. **Measured** in the sandbox: a report of two pictures and a chart, 231 million instructions with the commands that check it. **Verified in Word for the web** (`office-check/12a-report-pictures-charts.docx`, 20 December 2026): no message about repair; a chart of columns and a line with a second axis, a pie, points with a curve, its equation and error bars; a photograph as wide as the text and a mark 4 cm wide; "Figure 1" to "Figure 4" with the numbers as fields.

**The look of tables, a list of headings, header and footer** (added 20 December 2026; contract 04, steps R5 and R6). A line `{table: style=bands; header; widths=4,2,2; align=l,r,r; caption=Sales}` directly before a table sets its look: `grid` (lines around every cell, as without the line), `plain` (no lines) or `bands` (a line above and below, every second row grey); `header` makes the first row a shaded header also without a line of dashes; a header row repeats on every page the table reaches (`tblHeader`); `widths=` are the widths of the columns as parts of the width of the text, written as fixed widths; `align=` puts a column left, centre or right, and without it a column whose cells are all numbers stands at the right, its header with it; `caption=` writes "Table 1: …" over the table, counted apart from the figures and kept with the table. Such a line that no table follows is text, and a table without one is written as before, to the byte. A line `[[toc]]` is the list of the headings to the third level: a field (`TOC \o "1-3"`) that holds the headings without page numbers, which the program cannot know, and is marked as to be computed, so Word on a computer asks on opening whether to update the fields and then writes the pages; Word for the web shows the list as written. `--header TEXT` and `--footer TEXT` put a line at the head and foot of every page, in which `{page}` is the page's number and `{pages}` the number of pages; `--page-numbers` is `--footer '{page}'`, and the two together are refused. `--landscape` turns the page, `--paper a4|letter` names it (`--letter` remains), `--margins 2.5cm` sets all four margins, from 0.5 cm to 7 cm; pictures, charts and the widths of tables follow the width that is left. **Verified in Word for the web** (`office-check/12b-report-tables-contents-header-footer.docx`, 20 December 2026): no message about repair; the list of headings indented by level; a table of 60 rows in bands whose header repeats on the next page, numbers at the right; "Table 1" and "Table 2" over their tables and "Figure 1", "Figure 2" under theirs; the header on every page and "Page 2 of 4" at the foot. **Not verified**: that Word on a computer fills in the pages of the list.

Options: `--number-headings` numbers the headings as clauses (1., 1.1, 1.1.1), by a list of Word's, so that they renumber when a clause is added in Word or by `docxedit`; `--page-numbers` puts the page number at the foot; `--letter` for US Letter (A4 without it); `--font NAME` and `--size POINTS` (Calibri 11 without them).

The document has styles of Word's names (`heading 1`, `List Paragraph`, `Table Grid`), so `docx2txt` reads it back with its headings and numbers, and `docxedit` changes it like any other, also with `--style`.

**Not written:** footnotes, columns, colours of text, a firm's look: for that a template is filled (`docxfill`). Pictures, charts, a list of headings, a header and a footer are written (below). **Bounds:** 8 MiB of text.

**Measured** in the native emulator: a text of 440 KB (2,000 clauses, each with a heading, a paragraph, a list and a table: 16,000 lines when read back) written and read back in 661 million instructions, 14 MiB. By `cargo test` and the smoke test: a memo with every element is read back by `docx2txt` as expected, changed by `docxedit --track`, and odd input (unclosed marks, a spreadsheet's bytes) gives a document, not a crash. LibreOffice 26 opened the memo with its numbered headings, lists counting from 1, the table and the page break. **Verified in Word for the web** (17 December 2026): the memo opens for editing without a message, with the title, the headings numbered 1., 1.1, the list 1., 2., 3. with (a), (b) under it, bold, italic, struck text, code and the link. **Not verified:** the desktop Word.

### 5.22 A new presentation from Markdown: `md2pptx`

PowerPoint was the one office format a sandbox could read and not write. `md2pptx` (`worker/guest/md2pptx`, 414 KB) writes a presentation from Markdown, reading a line's marks with the code `md2docx` uses (`markdown.rs`).

```sh
md2pptx deck.md deck.pptx
md2pptx --4x3 deck.md deck.pptx
printf '# One\n\n- point\n\nNote: say it\n' | md2pptx - one.pptx
```

| In the text | In the presentation |
|---|---|
| A heading, `#` to `######` | A new slide, with the heading as its title. The level makes no difference |
| `% Title` as the first line, and the lines after it | The title slide: title and subtitle, centred |
| A heading with nothing under it | A title slide too, for a part of the deck |
| `---` alone on a line | A new slide without a title |
| `-` or `1.` items, further in for a lower level (five levels) | Points with a bullet, or numbered |
| A paragraph | A paragraph without a bullet |
| Lines that begin with `\|`, the first a header if a line of dashes follows | A table, under the text if the slide has both; one a slide, of at most 20 columns and 13 rows, 10 under a text: a larger one is refused with its line, not cut, since it would stand below the slide |
| Lines between two of three backticks | Lines in Courier New, as they are |
| `Note: …` | The speaker's notes of the slide |
| A line `![Caption](photo.png)`, with `{width=8cm}` after it if wanted | A picture, with its caption under it in small italics |
| A block that begins with ` ```chart ` and the words of `csv2xlsx --chart`, and holds lines of CSV | A chart of those lines, as in `md2docx` (§5.21) |
| `**bold**`, `*italic*`, `` `code` ``, `~~struck~~`, `[text](address)` | Type and links, in titles, points and cells |

The file has what PowerPoint requires of one: a master, two layouts (title slide; title and content), a theme, and a notes master when a slide has notes. Titles and texts stand in the layouts' placeholders, so that a design applied later in PowerPoint moves and restyles them, and `pptx2txt` reads the result back with titles, levels, tables and notes. Slides are 16:9, or 4:3 with `--4x3`. A text too long for its slide is marked to be made smaller by the program that shows it (LibreOffice did; PowerPoint does so when the text is next edited); nothing is parted over two slides, and a table is as tall as its rows.

**Pictures and charts** (added 20 December 2026; contract 04, step R7) are read by the code `md2docx` reads them with (`figure.rs`: the same files, limits, words and refusals; `md2docx` writes after the move what it wrote before, to the byte). A slide takes up to four. If it has a text or a table, that has the left half and the pictures and charts the right one, one under the other; if not, they share the room under the title side by side, four as two rows of two. A picture is as large as its room lets it be and keeps its shape, or as wide as `{width=}` says if that is smaller; a chart fills its room, and `size=` is read and not used. The captions are not numbered. A picture on the slide of the title (`% Title`) begins a slide of its own. A fifth on a slide is refused with its line, since a slide does not go on as a page does. The parts are `ppt/media/imageN` (stored, not compressed again) and `ppt/charts/chartN.xml` with the values beside every reference, as in a document; each chart leads to a workbook of its figures, `ppt/embeddings/Microsoft_Excel_WorksheetN.xlsx`, as in a document (step R3); **Verify**: "Edit Data" in PowerPoint. **Verified in PowerPoint for the web** (`office-check/12c-deck-pictures-charts.pptx`, 20 December 2026): no message about repair; a chart of columns and a line beside three points; a photograph under a title; a pie and points with a curve side by side; a table with two pictures at its right; four on a slide without a title. The type of a chart is as small as in a document (9 points), which is small on a projected slide.

**Not written:** diagrams, a second table on a slide, two columns, transitions, a design or colours other than black on white. **Not possible:** changing an existing presentation, or writing into a firm's template. **Bounds:** 8 MiB of text, 2,000 slides.

**Measured** in the native emulator: 301 slides (eight points each in two levels, a table on every fifth, notes on all; 328 KB of Markdown) written in 279 million instructions, a file of 823 KB, and read back by `pptx2txt` in a further 167 million; 1,500 slides of eight points in 750 million, 9 MiB of memory. By `cargo test`: a deck with every element is read back as expected, its XML is checked for the placeholders, the type, the link and its address, the table and the numbering, every part the list of content types names is in the archive, and odd input (unclosed marks, a spreadsheet's bytes) gives a presentation, not a crash. By the smoke test, on local `workerd` and on the deployed Worker: the same deck written and read back in a sandbox, and one from standard input in 4:3. LibreOffice 26 opened both decks, the large one as 301 pages of PDF, with bullets in levels, numbers, bold, italic, the link, the table with its header row and borders, and long texts made smaller. **Verified in PowerPoint for the web** (17 December 2026): the test deck opens for editing without a message about repair, with its six slides, the title slide centred, three levels of points, bold, italic and the link, the table under its sentence with the header row and borders, and the speaker's notes of slide 2. **Not verified:** the desktop PowerPoint; a large deck there.

### 5.23 Computing formulas: `xlsxcalc`

A workbook holds, beside every formula, the result its last program computed. `xlsxedit` takes those out when it changes a value (§5.18), and a formula it or `csv2xlsx` writes has none: until 17 December 2026 an agent that changed a cell could not see what the workbook's own formulas then gave, and such a task went to a Container. `xlsxcalc` (`worker/guest/xlsxcalc`, 621 KB) computes them.

```
xlsxcalc in.xlsx out.xlsx                  # computes every formula, writes the results into the workbook
xlsxcalc --check book.xlsx                 # writes nothing: compares what it computes with the results the file holds
xlsxcalc in.xlsx out.xlsx --date 2026-12-31   # the day TODAY() gives; by default the sandbox's clock
xlsxcalc in.xlsx out.xlsx --as libreoffice    # the results LibreOffice computes, not Excel's
```

**The rule: no value rather than a wrong one.** Where the program is not sure to compute what Excel computes, the formula is left without a result, and so is every formula that uses it; the output names up to twelve of them with the reason, and counts the rest. The workbook is then told to compute everything when it is opened (`fullCalcOnLoad`), so Excel fills in what is missing. A result the file held for such a formula is taken out: it was computed from other values.

```
computed 20 formulas in 1 sheets
not computed: 9 formulas, and 4 that use them; they have no value in the result
  Calc!A6: XIRR is not a function this program has
  Calc!A10: a lookup by approximation in a range that is not in order (for an exact one, give FALSE or 0 as the last argument)
  Calc!B10: the text "1/2/2026", which Excel may or may not read as a number or a date
```

**What it computes:**

- The signs `+ - * / ^ & %` and the comparisons, with Excel's order (`-2^2` is 4) and Excel's kinds of value: `TRUE` is more than any number and no number is equal to it, a text that is a plain number counts as one in arithmetic (`"3"+4`), as does a date written `2026-03-01`, a text without a digit is `#VALUE!`, texts are compared without regard to capitals.
- Cells and ranges, of other sheets too (`Data!C2:C9`, `'My sheet'!A:A`, `1:1`), with `$`; names the workbook defines for cells or constants; formulas shared by a range of cells (as Excel writes a column that was filled down); errors (`#DIV/0!`, `#N/A`, `#VALUE!`, `#REF!`, `#NAME?`, `#NUM!`), which pass through formulas as in Excel.
- 119 functions. Numbers: `SUM AVERAGE MIN MAX COUNT COUNTA COUNTBLANK PRODUCT SUMSQ MEDIAN LARGE SMALL STDEV STDEV.S STDEV.P STDEVP VAR VAR.S VAR.P VARP ABS ROUND ROUNDUP ROUNDDOWN INT TRUNC MOD SQRT POWER EXP LN LOG LOG10 SIGN CEILING FLOOR MROUND PI SUMPRODUCT`. With conditions: `SUMIF SUMIFS COUNTIF COUNTIFS AVERAGEIF AVERAGEIFS MAXIFS MINIFS`, with `>`, `<=`, `<>` and the patterns `*` and `?`. Logic: `IF IFS AND OR XOR NOT IFERROR IFNA SWITCH CHOOSE TRUE FALSE NA ISBLANK ISNUMBER ISTEXT ISNONTEXT ISLOGICAL ISERROR ISERR ISNA`. Lookup: `VLOOKUP HLOOKUP INDEX MATCH XLOOKUP ROW COLUMN ROWS COLUMNS`. Text: `CONCATENATE CONCAT TEXTJOIN LEFT RIGHT MID LEN UPPER LOWER PROPER TRIM SUBSTITUTE REPLACE FIND SEARCH VALUE TEXT EXACT REPT T N`. Dates: `DATE YEAR MONTH DAY HOUR MINUTE SECOND TIME TODAY NOW EDATE EOMONTH WEEKDAY WEEKNUM ISOWEEKNUM DATEDIF DAYS NETWORKDAYS WORKDAY YEARFRAC DATEVALUE`.
- Dates as Excel counts them, with the 29 February 1900 that never was, and from 1904 in a workbook that says so.
- Numbers in the 15 digits Excel keeps: `0.1+0.2=0.3` is `TRUE`, `=0.1+0.2-0.3` is 0, `ROUND(2.675,2)` is 2.68, `INT(0.57*100)` is 57.

**What it leaves without a value,** each with its reason in the output:

| What | Why |
|---|---|
| A function that is not in the list (`XIRR`, `OFFSET`, `INDIRECT`, `RAND`, the financial and statistical ones) | Not written |
| An array formula that fills several cells, the cells it fills, and a range where one value is expected (`SUMPRODUCT((A1:A9>1)*B1:B9)`, `{=SUM(A1:A3*B1:B3)}`) | The program computes single values; an array formula in one cell is computed if nothing in it needs an array |
| A reference to another workbook, into a table (`Table1[Amount]`), to a list in braces, several sheets at once (`Jan:Dec!A1`), a name that means other cells for every cell | Not read |
| A formula that needs its own result | A circular reference, which Excel refuses too |
| A text that Excel may read as a number or a date by the user's language: `"1/2/2026"+1`, `"1,000"+1`, `"12:00"+0`, and such a text as a condition (`">1/2/2026"`) | Excel's answer depends on the computer's regional settings; only `2026-03-01` and plain numbers are certain |
| `VLOOKUP`, `HLOOKUP` or `MATCH` by approximation (the last argument left out, `TRUE`, 1 or -1) in a range that is not in order, or holds values of several kinds | Excel searches such a range by halves, and what it finds is not defined |
| `<` and `>` between texts that differ in a sign or a letter outside a to z | The order is the language's |
| `TEXT` with a format other than digits (`0.00`, `#,##0`, `0%`, `000`) or a date of `y m d h s`, `AM/PM` and the signs `- / . , :` | Not written; the names of months and days are the English ones |
| `SEARCH` with `*` or `?`, `XLOOKUP` that is not exact, `INDEX` of a whole row, `DATEDIF` with `"MD"` or `"YD"`, `YEARFRAC` by the days of the years (basis 1), `LARGE` and `SMALL` with a place between 0 and 1 | Not written, or not known for certain |

**How it works** (`formula.rs`, `calc.rs`, `functions.rs`, 5,200 lines with the program). The cells of all sheets are read into memory, 24 bytes each; texts stay in one piece of memory until a formula uses one. A formula is read into a tree once: one that is the formula above it or before it, moved (a filled column), is recognised by its text and shares the tree, which is what keeps 90,000 formulas in 25 MiB. The formulas are computed each after the cells it uses, with a list of the waiting ones in place of recursion: a chain of 20,000 formulas, each of the next, is no deeper than a short one, and a formula met again while it waits is the circular reference. A column that `VLOOKUP` or `MATCH` searches exactly gets an index the second time it is asked, and a `SUMIF` or `COUNTIF` with a text as its condition a table of sums by text: a lookup or a sum by category in every row costs each row once, not every row for every row. The results are written into the XML of the sheets at the places of the formulas; everything else of the workbook is copied.

**Checked against LibreOffice 26,** which computed the same formulas: 279 formulas over a sheet of data, at least one for every function (`formulas.xlsx`, in `cargo test`), all equal. Of another 536 of edge cases (`office-check/6-formulas-check.xlsx`) 60 differ, each a place where LibreOffice is not Excel, and the program follows Excel: `TRUE>5` is `TRUE` and `TRUE=1` is `FALSE`; `SUM(A1:A3,"5",TRUE)` counts the text and the truth; an error of a number is `#NUM!` and of a place `#REF!` where LibreOffice says `#VALUE!`; `CONCATENATE` writes `TRUE`; `DATE(1900,1,1)` is 1, and a year below 1900 is counted from 1900; `0^0` is `#NUM!`; `COUNT` does not count an error; the product of no numbers is 0. By the same test: formulas shared by cells, names of the workbook and of a sheet, a branch of `IF` that is not taken and names what is not computed, and everything of the table above left without a value. 4,800 formulas and 3,200 workbooks changed at random gave no crash (with overflow checks on), and no result unlike LibreOffice's but in such places.

**Checked against Excel** for the web, 17 December 2026: `6-formulas-check.xlsx`, then of 513 formulas, each beside the value the program computed and a formula that says `ok` or `DIFF` once Excel has computed the sheet. 479 were as Excel computes, 19 had been left without a value, and 15 differed. Two of the 15 were the test's own (Excel takes no number above 9.99999999999999E+307 in a formula and removed them, with a message that it repaired the file). The others were the program's, and are corrected, with 62 more cases typed into Excel to find the rule of each (`results_are_those_excel_gave` in `cargo test`, 79 results as Excel gave them):

| What Excel does | Before |
|---|---|
| Takes the result of `+` or `-` for 0, where only the last of 15 digits is left of it, **only when it is the last step of the formula and not in brackets**: `=0.1+0.2-0.3` is 0, `=(0.1+0.2-0.3)` is 5.55E-17, `=0.1+0.2-0.3=0` and `=IF(A1-B1=0,…)` on such numbers are `FALSE`. `SUM` does it at every addition | Every addition and subtraction was corrected, so the comparisons were `TRUE` |
| `INT` rounds to 15 digits first, as `ROUNDDOWN` and `TRUNC` do: `INT((0.1+0.7)*10)` is 8, `INT(0.57*100)` 57; `INT(8-2E-15)` is 8 and `INT(8-1E-14)` 7. `MOD` does not: `MOD(0.3,0.1)` is 0.1 less a hair, `MOD(0.57*100,1)` 0.999999999999993 | `INT` took the number as it is; `MOD` gave 0; the rounding functions took for whole what was within 4E-15 of it |
| Writes a number into a text in full up to 20 characters: `10^15&""` is `1000000000000000`, `1E+19&""` twenty digits, `1E+20&""` `1E+20`; `0.000123456789012345&""` in full and `0.0000123456789012345&""` `1.23456789012345E-05` | Powers of ten from 15 |
| Reads 15 digits of a number written in a formula and drops the rest: `123456789012345678` is 123456789012345000 | Read to the nearest number |
| February 1900 has 29 days in `DATE` too: `DATE(1900,2,29)` is 60 | 61 |
| An odd root of a negative number is a number: `(-8)^(1/3)` is -2, `(-8)^0.2` -1.5157…; `(-8)^(2/3)` and `(-8)^0.5` are `#NUM!` | `#NUM!` for all |
| A text that is no truth among the arguments of `AND`, `OR`, `XOR` is passed over: `AND("x",1)` is `TRUE`; `AND("x")` is `#VALUE!` | `#VALUE!` |
| `FIND("","abc",4)` is 4, the place after the end; `TIME` with a part above 32,767 is `#NUM!`; `SMALL(…,1.9)` is the first and `LARGE(…,1.5)` the second; a result above 9.99999999999999E+307 is `#NUM!` | `#VALUE!`; a time; no value; a number |
| `YEARFRAC` on the 30/360 basis has 31 days from the end of a February to a 31st | 30 |
| Shows `#NAME?` for a newer function a file names without its prefix (`IFNA(` for `_xlfn.IFNA(`) | `csv2xlsx` and `xlsxedit` wrote the formula as given. They now add the prefix (`prefixed` in `formula.rs`: `IFS`, `IFNA`, `XLOOKUP`, `TEXTJOIN`, `CONCAT`, `SWITCH`, `MAXIFS`, `MINIFS`, `XOR`, `DAYS`, `ISOWEEKNUM`, `STDEV.S`, `VAR.P` and 21 more) |

What Excel showed for the 19 left without a value confirms that they are the computer's settings or Excel's own ways: `"1/2"+1` was 46025 (2 January of this year, in American order), `"1,000"+1` 1001, `"a-b"<"ab"` `FALSE`, `DATEDIF(…,"MD")` -2.

**Measured** in the native emulator, 17 December 2026: a sheet of 20,000 rows of 6 columns with three formulas a row (a product, an exact `VLOOKUP` into 500 rows of another sheet, an `IF`) and sums below, 60,003 formulas in 120,000 cells: 1,317 million instructions, 17 MiB, of which reading the sheet is some 270 million (what `xlsx2csv` needs for it) and writing it 600 million (what `xlsxedit` needs: compressing); 30,000 such rows, 90,003 formulas: 1,987 million, 25 MiB, **the most one command computes**; 5,000 rows: 328 million. `SUMIF` by a text in each of 3,000 rows over those rows: 97 million (11,378 million before the table of sums). A column of running totals (`SUM(A$1:A2)`, …) of 2,000 rows, 2 million cells read: 262 million; of 4,500 rows it is refused (`the formulas of this workbook read more cells than a command here can`), after 20 million cells. The 279 formulas of the test: 12 million. On Cloudflare the smoke test (`worker/smoke/xlsx.mjs`, 10 checks) passes, as on local `workerd`, with no deployment.

**Limits:** 400,000 cells in the workbook; about 90,000 formulas, or 180,000 cells, by the instruction limit, fewer where formulas read long ranges; a formula of 8,192 characters, nested 64 deep.

The workbook made again after the corrections, of 554 formulas, was opened there the same day: no repair, 534 as Excel computes, 18 left without a value, and 2 that differed, both a small number as a text (`1.5E-12&""` is `0.0000000000015` in Excel: in full up to 20 characters, however small), corrected as well.

**The rules of LibreOffice: `--as libreoffice`.** The two programs do not compute the same: of the 821 formulas of the test that both rule sets compute, 168 have another result in LibreOffice. The results are **Excel's by default, whoever wrote the file** (decided on 18 December 2026: the format is Excel's, and most readers open it there); a workbook that names LibreOffice as its writer (`docProps/app.xml`) gets one more line of output, `LibreOffice wrote this workbook; the results are Excel's (--as libreoffice for LibreOffice's)`, and nothing else changes. With `--as libreoffice`, for a reader who will open the workbook there, the output says `by the rules of LibreOffice` and:

| | Excel | LibreOffice |
|---|---|---|
| A truth | Its own kind: `TRUE=1` is `FALSE`, `TRUE>5` is `TRUE`, `TRUE&""` is `TRUE`, `ISNUMBER(TRUE)` is `FALSE` | The number 1: `TRUE`, `FALSE`, `1`, `TRUE` |
| Days | 1 is 1 January 1900, 60 is a 29 February 1900; none before 0; a year below 1900 is counted from 1900 | 1 is 31 December 1899, 60 is 28 February 1900; days of the calendar back to 15 October 1582, as negative numbers |
| A sum of nearly opposite numbers | 0 only as the last step of a formula | 0 everywhere, and for numbers that differ by less than one part in 2^48: `(0.1+0.2-0.3)=0` is `TRUE`, `1E+15+0.3-1E+15` is 0 |
| `MOD(0.3,0.1)` | 0.1 less a hair | 0 |
| A text among the arguments of `SUM`, `AND`, `OR` | `SUM(1,"5")` is 6; `AND("x",1)` is `TRUE` | `#VALUE!` |
| An argument a function does not take (`SQRT(-1)`, `LOG(-1)`, `LARGE(…,0)`, `DATE(-1,1,1)`, a column beyond the table of `VLOOKUP`) | `#NUM!`, `#DIV/0!` or `#REF!` | An error of its own, `Err:502`, which a file holds as `#VALUE!` |
| `0^0`; `FIND("","abc")`; `TIME(0,0,86400)`; a sheet that is not there | `#NUM!`; 1; `#NUM!`; `#REF!` | 1; `#VALUE!`; 0; `#NAME?` |
| Hours, minutes and seconds | The nearest second, then its parts: `HOUR(0.99999999)` is 0 | Each by itself: 23; `TEXT` writes the second that has begun |
| `WEEKNUM` in the last days of December | 53 | 1, if 1 January is in that week |
| A number of more than 15 digits in a formula | 15 digits read | Read to the nearest number |

Left without a value there in addition: a number of 1E+15 or more, or below 1E-10, as a text (LibreOffice writes `1E+016`); a year of two digits in `DATE` (as the reader's LibreOffice is set); a day before 15 October 1582; `VALUE` of a truth; `MROUND` of two signs; the date format `y`. The kind of an error may be another where one function's error passes through another (`SQRT((-8)^0.5)` is `#NUM!` in LibreOffice and `#VALUE!` here); `IFERROR` and `ISERROR` do not depend on it. One flag in the program (`as_libreoffice` in `calc.rs`) is asked at each of these places.

Checked against LibreOffice 26, which this machine has: 840 formulas (`libreoffice-rules.xlsx`, in `cargo test`: the 554 of the Excel check and 286 written to find the rules), of which 787 are computed and all are as LibreOffice computed them, 53 left without a value; the 279 of `formulas.xlsx` are the same by both rules. 4,800 formulas changed at random gave no crash by either. The cost is the same (60,003 formulas: 1,319 and 1,323 million instructions).

**Not verified:** desktop Excel, which may differ from Excel for the web; a computer with other regional settings. How near to 0 a sum must be to be taken for 0 (here less than 1E-15 of the larger number). `SUMIF`, `AVERAGE` and the other sums are taken to add as `SUM` does. A formula that names a newer function without its prefix is computed here, where Excel shows `#NAME?` until the formula is entered again. A workbook written by Excel, with its shared formulas, has been read only as LibreOffice and the test's own files write them.

## 6. Measurements

On a Ryzen 7 PRO 5850U, 16 December 2026. **Measured.**

| | Native | Wasmtime 48 | `workerd` 1.20260312 |
|---|---|---|---|
| BusyBox workloads, million instructions per second | 120 to 160 | about 95 | 57 to 69 |
| Tight loops (`examples/calibrate`) | 240 to 420 | — | — |

| Command | Instructions | Peak guest memory |
|---|---|---|
| `echo hello; ls /bin \| wc -l` | 2.4 million | 3 MiB |
| `git init`, two commits, `diff`, `log` | 11 million | 9 MiB |
| `python3 -S -c 'print(1)'` | 78 million | 9 MiB |
| `python3 -c pass` | about 70 million | 10 MiB |
| Shell loop, 5,000 iterations of `i=$((i+1))` | 91 million | 1 MiB |
| `seq 1 20000 \| sort -rn \| head -2` | 1,036 million | 4 MiB |

BusyBox and musl are built for size: number parsing and formatting cost thousands of instructions each, which is why `sort -n` and `awk` on many lines are slow.

Sizes: `sandbox_cf.wasm` 258 KiB (263,753 bytes); the image 27.0 MiB, of which BusyBox is 1 MiB and Python 18 MiB (§5.6, §5.9).

The interpreter spends most of its time in one indirect branch per instruction, which the processor predicts badly on real programs. **Later:** fusing common pairs of instructions, and decoding basic blocks. A just-in-time compiler is not possible in a Worker.

## 7. On Cloudflare

Deployed on 16 December 2026 to a Workers Paid account. **Measured**, with times taken at the client, which include about 0.15 to 0.35 s of network:

| Command | Instructions | Time |
|---|---|---|
| `true` | 30 thousand | 0.35 s |
| Endless loop, stopped at 300 million | 300 million | 3.5 s |
| Endless loop, stopped at 1,500 million | 1,500 million | 16.3 s |
| Shell loop of 5,000 and `seq \| awk` on 20,000 lines | 271 million | 3.2 s |

That is about 95 million instructions per second, faster than local `workerd` on the development machine. A command that computed for 16 s was not cut off.

A 3 MB file, a symbolic link, a changed mode and the removal of a file of the base image were all read back unchanged after the Durable Object was reset by a new deployment.

Four things were learnt:

- **A new Durable Object lost its first long command; a command therefore no longer returns to the event loop.** Found on 16 December 2026 while testing checkpoints, and present before them (the same with the checkpoint code switched off). In an object that was just made, a command that computes long enough to return to the event loop (more than one slice, about 0.3 s) and then stores something fails with "Durable Object reset because its code was updated", though no code was updated; nothing of it is stored. 31 of 40 new sandboxes lost such a first command, 15 minutes after the last deployment as well as right after one. The object that is built again is not affected: the same command then runs, and so did every later one. What was established: the request is lost at its first storage write after a return to the event loop (the log ends before `persist` finishes); it makes no difference whether that write is in a transaction or how large it is; a short command never fails; a long command that stores nothing answers normally; and with slices so large that a command never returns to the event loop, 5 of 5 new sandboxes kept their first command. Local `workerd` does not do this. The cause inside Cloudflare is not known. Decided the same day: a command runs without returning to the event loop (`run` in `index.js`). **Measured** after that change: 30 of 30 new sandboxes kept their first long command; the smoke test passed twice on new sandboxes with no retry; a command stopped at 1,500 million instructions ran for 20 s in a new sandbox, and the file it had written first was stored. The price: a sandbox answers nothing else while a command computes (`GET /<name>/tools` waits), and a request that returns to the event loop for another reason, a host command or the bucket, is not covered by this. A command that waits for the bucket is not lost either: in 20 of 20 new sandboxes a first command that fetched a transfer, then computed and wrote files, was kept (§5.7). **Verify:** the same for a host command that waits for another system (`tool`, `http-get`).

- **A command that computed for seconds, then waited, then wrote to storage is sometimes reset; the Worker therefore runs it again when that is safe.** Found on 16 December 2026 (evening), and the general form of the item above. The pattern is: some seconds of computation in the object (about 36 million instructions never failed, about 360 million did), then a return to the event loop (waiting for the bucket in the measurements), then a storage write. The answer is "Durable Object reset because its code was updated"; the object starts again from what it had stored. It is not caused by deployments: it happened 20 minutes after one as well as 2 minutes after. **Measured**, each line 8 to 16 sandboxes: long then store, with no wait: never failed; wait then long then store: never failed; long, wait, nothing stored: never failed; long, wait, store: 0 of 16 failed in one run and 11 of 40 in another, in new sandboxes and in used ones. Two consequences:
  - *Nothing in the object may wait and then write after a command.* For an hour the object put its base image in the bucket after a command and then noted that in its storage: about 9 of 10 first commands of some seconds were answered with a reset, though their changes were stored. The Worker does it now, outside the object (`keepImage`), and 24 of 24 passed.
  - *A command that uses a host command after long computation can still be reset*, before its changes are stored. The Worker gives each `exec` an identifier, which the object stores with the command's changes. After a reset the Worker asks the restarted object whether they were stored. If not, and the request did not allow changes on other systems (`allowWrites`) and its command had not come to a host command that changes the sandbox's transfers or store, it runs the command again, up to twice, and the answer carries `"attempts"`. Otherwise it answers with status 503 and `sandbox_restarted`: with `"stored": true` the command's changes are in the sandbox and only its output is lost, and it must not be run again; with `"stored": false` nothing is in the sandbox, but a tool may have changed data elsewhere, or the command the sandbox's transfers or store. A request that only reads (`GET`) is sent again by the Worker. **Measured** on the deployed Worker: of 48 commands of some seconds, 24 of them with a wait for the bucket before storing, all 48 answered, 12 after a second attempt; the three smoke tests passed 9 s after a deployment.
  - *A command with a key is answered with what came of its first run.* A caller that gives a command a key and a time by which it takes the answer (`exec` of the class with `until` in its request, as the shard of a RAVM actor does, RAVM contract 09 §4.5; the header `Idempotency-Key` at `POST /<name>/exec`, which is given 15 minutes: a key at the door is good for those and a minute, and names a new command after them) has the object keep the result under the key, in the transaction of the command's changes or in one of its own when nothing changed (the table `kept`, and each stream of the output a row of `kept_output`, since a row holds 2 MB), until a minute past that time. The same key again is answered with that result and `"again": true`, and nothing is run; a key that is not kept is run, since nothing of it was stored; a key whose command was lost after it came to act outside the sandbox, which its row says from then until the result is written, is `unknown_exec` (409), and a command that arrives past its time is not run (`too_late`, 408). The answer again is the result alone: how full the sandbox was (`files`) and an automatic checkpoint made before the command are not kept with it. A command on a checkpoint is not kept, since it changes nothing and may be run again. The result is written without a wait before it, so the pattern above is not made. **Measured** on local `workerd` and on the deployed Worker, 26 December 2026, by `worker/smoke/keyed.mjs`: a command that counts its runs, asked five times under one key and under others, and one that prints over a megabyte to each stream.
  - The cause inside Cloudflare is not known. A second run of a command costs its time again, and a transfer written by it is written twice (the same bytes).
- The clock of a Worker stands still while it computes, so the Worker cannot time a command. Time it from the client.
- A deployment, or a change of a secret, resets running Durable Objects: a request in flight can fail with "Durable Object reset because its code was updated" (answered as `sandbox_restarted`, above). Cloudflare lets an object in use keep its old code for up to 300 seconds by default (`durable_objects.code_update_strategy`). Failures that were put down to this on 16 December, and a rule to wait after a deployment, had the cause above instead; no failure was seen that waiting cured. With `mode = "immediate"` nothing was better. Once, 5 s after a deployment, a request was answered with Cloudflare's "internal error" and status 500; the same request then succeeded.
- Every request must carry the Worker's secret token (`SANDBOX_TOKEN`); the endpoint runs shell commands.

Still to verify:

0. The resets above: their cause; and the same measurement for a command that waits for a tool on another system, which is taken to behave like one that waits for the bucket.
1. CPU time beyond 16 s: the Worker asks for `limits.cpu_ms = 300000`.
2. Memory. The isolate has 128 MB for the Worker, the file system and the guest's memory together, and Cloudflare ends an object that takes more: "Durable Object's isolate exceeded its memory limit and was reset", with nothing of the request stored. **Measured** on 16 December 2026 in a Worker made for the test, with the quota then at 40 MiB (32 MB of a sandbox's own files):

   | What | Result |
   |---|---|
   | One command writes one file of 18, 21, 24 or 27 MB | Stored; read by the next command |
   | One command writes one file of 30 MB | The object is ended for memory; nothing stored |
   | A sandbox holding one such file (18 to 27 MB): checkpoint with backup, restore, `checkpoint ls` from inside | All worked, 2 to 3 s for the checkpoint with its backup, under 1 s for the restore |
   | 27 MB, then 5 MB more in another command (32 MB) | Stored and loaded |
   | A new sandbox filled in steps of 6 MB | Full at 32 MB with an error in the guest; loaded by the next command |
   | The full sandbox: 24 MB of it written again by one command, in four files | Stored |
   | The full sandbox, with a program holding 18 MB of memory; and with 28 MB while it read a checkpoint from inside | Worked (the programs then ran into the instruction limit, not into memory) |

   So what ends an object is the size of one file as it is stored, between 27 and 30 MB, not the total: a changed file is held several times while it is stored (in the file system, encoded, and as the bytes handed to JavaScript). Decided the same day: the quota is 32 MiB, so that a sandbox's own files are 24 MiB and no file can reach the size that failed; a full sandbox is then an error in the guest and not a lost command. **Measured** with that quota, on Cloudflare: a command writing 30 MB stopped at 25,055,180 bytes with an error and exit code 1, and its file was stored, loaded, kept in a checkpoint with a backup and restored. An object that is ended for memory all the same is answered with status 507 and `out_of_memory`. **Not measured:** a program that holds the guest's whole 48 MiB while the sandbox is full (no test program got there within the instruction limit); the margin between 25 and 30 MB is therefore what protects, and contract 01, §4, is to replace it by limits that add up. The decoded instructions of a program (§3.1: 16 KiB for a page that is run) were in none of these measurements and had no limit until 31 December 2026; they are 16 MiB at most since. **Measured** that day on Cloudflare, in a Worker made for the test with this limit, the image of 27 MiB and the quota of today: in four sandboxes filled to 97 % (a file of 13.5 MB of their own), one command ran two Python programs at once, each with some twenty modules of the library and megabytes of data, which held 47 MiB of the guest's 48 at their peak and ran code on more pages than are kept (seen natively: one such program stays under 1,024 pages, two do not), and then wrote the file of 13.5 MB again. All four were answered in 19 to 26 s and their file was read by the next command. So the guest's whole memory, the decoded instructions at their limit, a full file system and the storing of its largest file fit together; the run with more than 1,024 pages was 7 % slower natively than one program alone by its instructions a second. Whether sandboxes of one class share an isolate is not known (the same question as RAVM specification §18, item 12).
   Once in these runs a command of 36 s in a new sandbox was answered with "Durable Object storage operation exceeded timeout which caused object to be reset": a third way an object is ended, not looked into.
3. Row size: chunks of 1 MB were stored and read back; the documented limit of a SQLite value is 2 MB.
4. Bundle size: an image with Python and `git` is 46 MiB unpacked, over what a Worker may bundle. It comes from R2 since 16 December 2026, cut down to 27.0 MiB (§5.9).
5. Cost per command, from the account's billing data.

## 9. Tools on other systems

The tools of AgentEx's connectors (`../agent_ex`, `lib/agent_ex/connectors/`), without its OAuth machinery: obtaining, storing and renewing grants belongs to the platform, agentexes. The sandbox only uses a grant it is handed. The code is `worker/src/tools.js`.

**C1. The caller brings the grant.** An `exec` or `call` request may carry `grants`: per provider an access token and, optionally, the capabilities it is for. They are checked (`readGrants`), held in memory for that one request, and dropped when it ends. Nothing about them is stored. The sandbox has no consent page, no client secret, no refresh token and no key to guard.

**C2. Tools run in the Worker, not in the guest.** A tool call is a name and arguments. The Worker checks the arguments against the tool's schema, adds the token and sends the request to a host fixed by the tool; a redirect is returned, not followed. The guest has no network and never receives the token. AgentEx also puts `GH_TOKEN` in the environment of the agent's shell, where an injected `curl` can send it away; this design has no equivalent of that, deliberately.

**C3. Capabilities.** A provider's tools are grouped into capabilities, each with the scopes its token must have: GitHub `api` (`repo`, `read:org`); Google `gmail` (`gmail.readonly`, `gmail.send`), `drive` (`drive.readonly`), `sheets` (`spreadsheets`). A grant without a `capabilities` list covers all of its provider's. The sandbox cannot see a token's scopes: a token with too few shows as the provider's refusal.

**C4. Expiry is the platform's.** A token the provider no longer accepts gives the provider's own answer, status 401, as the tool's result. The platform renews the token and sends the request again.

**C5. Changes need permission.** Each tool is `read` or `write`. A guest program may call a `write` tool only when its `exec` request carries `"allowWrites": true`; `POST /call` always may, because its caller is the party that decides. This is where the platform puts its human approval.

**C6. Record.** The last 1,000 calls are kept: time, tool, kind, who asked (`api` or `guest`) and the outcome. Arguments, results and tokens are not kept.

**Measured:** 8 tests of `tools.js` with the providers played by the test (grant checking, host pinning, no token in results or in the database, capability and write permission, a rejected token, the forms of results). In local `workerd`: the routes and the guest's `tool` command; a call with a made-up token reached GitHub and returned GitHub's 401; a grant given to one command was absent from the next.

On Cloudflare, 16 December 2026: the 9 checks of `worker/fake/check.mjs` passed against a test deployment whose tool requests went to stand-ins for GitHub and Google (`worker/fake`, reached through the service binding `FAKE_PROVIDERS` of `wrangler deploy --env test`). They cover all ten tools, the exact requests the providers received, tools called and piped from a shell command in the sandbox, that the guest cannot find a token, `allowWrites`, a rejected token, and the record. Both test Workers were deleted afterwards; the deployed `agentexes-sandbox` has no such binding and reaches the real providers.

**Verify:** each tool with a real token against the real service.

### 9.1 The browser

A browser cannot run in the guest: it needs threads, sockets and several hundred megabytes. `browser_fetch` and `browser_screenshot` therefore use Cloudflare Browser Run from the Worker, through the binding `BROWSER`: a page is opened in a session of its own (B2), and its text is made Markdown by the binding's `quickAction` method ("markdown"), which is given the page's HTML and not its address. That method needs no API token and a compatibility date of 2026-03-24 or later, which is why the Worker's date was raised.

**B1. No grant.** The browser belongs to the deployment, not to a person, so the tools exist for every request once `BROWSER_HOSTS` is not empty.

**B2. One page per call, in a session.** A call opens a session, does one thing and closes it (`visit` in `tools.js`); a session kept open between calls would be billed while idle and counted as a concurrent browser. The two tools used the quick actions "markdown" and "screenshot" with the page's address until 31 December 2026. A quick action is not held to a list of hosts (Cloudflare's guardrails are "unavailable for Quick Actions"), reports where a page led only for "markdown", and for a picture not at all: a page of the list could send the browser to any host, and the picture of that host was returned. A session has guardrails (B3), and where the page is is asked of the page itself, before its content is taken and after. A page that is read has 30 s to load, as it had with a quick action, and is no result after them; with `"wait": "network"` it is then given up to 10 s more, until at most two of its requests have been under way for half a second, counted from the browser's own events (`Network.requestWillBeSent` and the two that end a request), not from what the page lists of itself, which names only what was answered. That count was tried with a browser played by the test, not on Cloudflare. The quick action "markdown" is still used, on the HTML the session read, with scripts off and every request refused (`rejectRequestPattern`), so that it opens nothing.

**B3. A list of hosts.** The address must be `http` or `https`, without a user name, on a host in `BROWSER_HOSTS` (a name, `*.name`, or `*`). The session may reach only those hosts and the common content networks (its guardrails, `browserSession` in `index.js`), also when a page sends it on; and if the page it ended on is off the list, the result is withheld. This matters because the guest otherwise has no network: with `*`, a command could send anything it can read to any server by putting it in an address. The list limits pages, not what a page itself loads.

**B4. A budget of time.** Cloudflare's spending limits do not cover this service. The Durable Object `Meter`, one for the whole deployment, adds up the browser time of each call per calendar month, taken from the response header `X-Browser-Ms-Used` or, without it, the time waited. A call is refused once the sum has reached `BROWSER_BUDGET_HOURS` (9; the plan includes 10, then $0.09 an hour). The check comes before the call, so the sum can pass the budget by the calls then in flight. Cloudflare's month is the billing period, not the calendar month, and it rounds to whole hours: the budget is a guard, not an account.

**B5. Results.** A page is returned as Markdown, cut at 50,000 characters (a page of more than 4 MiB of HTML or of Markdown is refused, `result_too_large`); a picture as PNG up to 5 MB. A picture of the whole page (`full_page`) is of its first 4,096 pixels of height, and one the browser does not hand over is refused the same way: over the session's connection a picture of about a megabyte came back and larger ones did not. To the guest's `tool` command the text or the picture is written as it is, so it can be piped or redirected.

**Measured** on Cloudflare, 16 December 2026, in the test deployment: `example.com` as text and as a 75 kB picture; `en.wikipedia.org/wiki/RISC-V` from a shell command in the sandbox, 448 lines of Markdown and a 163 kB picture written to a file, read back and looked at; `github.com` (not on the list) and `file:///etc/passwd` refused before any browser time was used; five calls counted as 2 s of browser time. A command with both took 2.5 s. 4 tests of this part with the browser played by the test (hosts, budget, failures).

**Measured again** on Cloudflare, 31 December 2026, in a test deployment, with the session: `example.com` as Markdown (4.2 s of browser time) and as a picture of 75 kB (3.2 s); `en.wikipedia.org/wiki/RISC-V` as Markdown with `"wait": "network"` (4.9 s); `en.wikipedia.org/wiki/wikt:test`, which Wikipedia sends on to `en.wiktionary.org`, refused as text and as a picture (`host_not_allowed`); whole pages of 2,775 pixels (521 kB) and of 4,096 (1,012 kB), while taller ones (8,192 and 16,384 pixels were tried) got no answer; both tools from a shell command in the sandbox.

On 16 December the first version was deployed as `agentexes-sandbox` and the two tools were run there from a shell command. For about half a minute after the deployment a sandbox still answered with the previous code ("there is no tool"): a new version does not reach every Durable Object at once.

### 9.2 Acting in a page

`browser_act` opens a page and carries out up to 20 steps: `fill` (a field, a text area, a select), `click`, `press` (Enter, Tab, Escape), `wait_for` (an element) and `wait`. It returns the text of the page the steps end on, or a picture of it.

**A1. One call, one browser.** A call opens a session, does all its steps and closes the session, within 60 s. Nothing is kept between calls: no open page, no cookies, no login. A session held open between an agent's calls would be billed while the model thinks, and would have to be found and closed when the agent stops; this form has neither problem. Its cost is that an agent that wants to look and then act must give all its steps again in a second call. *Later:* sessions that last, if agents need logins.

**A2. The session is driven directly.** The binding's `launch` gives a WebSocket that speaks the Chrome DevTools Protocol; `browserSession` in `index.js` is a client for it of some sixty lines, so there is no dependency on Puppeteer. The steps are in `act` in `tools.js`: a field is filled by a script in the page that sets the value and sends the `input` and `change` events; a click is a mouse press at the element's centre; after a click or a key the page is given up to 10 s to finish loading. Selectors and values reach the page as JSON, never as code.

**A3. Hosts.** The session is opened with the service's guardrails set to `BROWSER_HOSTS` and Cloudflare's list of common content networks, so the browser itself refuses any other host, for pages and for what pages load. On top of that, a result is withheld if the steps ended on a host off the list.

**A4. Permission.** The tool is `write`: it can submit a form. A guest command needs `"allowWrites": true`.

**A5. Time.** There is no figure from the service for a session, so the time from opening to closing is counted against the browser budget.

**Measured** on Cloudflare, 16 December 2026, in the test deployment: Wikipedia's search box filled and submitted, giving the results page (6.4 s of browser time); a click on an article's "View history" tab, then a picture of the history page, looked at (5.6 s); a missing element reported as the failed step, with the page's text; `github.com` refused; a click on `example.com`'s link, which leads to another host, giving nothing back; from a shell command, refused without `allowWrites` and with it 417 lines written to a file. 3 tests with the session played by the test.

**Verify:** pages built by a script framework (the `fill` step sets the value through the element's own setter for that reason, but only plain forms were tried); a form that logs in.

### 9.3 Search

`web_search` uses Cloudflare's Web Search API (open beta since October 2026): `env.AI.websearch` on the binding `AI`, routed through the AI Gateway named in `SEARCH_GATEWAY` (every account has `default`) to the provider in `SEARCH_PROVIDER`. There is no key to hold. Results are up to 10 titles, addresses and descriptions. Opening a result needs its host in `BROWSER_HOSTS`: searching does not widen what the agent can reach.

It was first built on the Brave Search API and changed the same day: Cloudflare's needs no second account, and its default provider costs a twentieth.

| Provider | Per 1,000 searches |
|---|---|
| `ceramic` (used) | $0.25 |
| `linkup` | $5.00 |
| `exa` | $7.00 |

Searches are paid from the account's AI Gateway credits, which are bought in advance (with a 5 % fee); the balance can go below zero and is then charged to the card. Nothing at Cloudflare is known to cap this, so `Meter` counts searches per calendar month and the tool refuses after `SEARCH_BUDGET` (900, about $0.23 with `ceramic`). `SEARCH_BUDGET = "0"` removes the tool.

The binding needs Wrangler 4.141 or later (4.173.1 is installed).

**Measured** on the deployed Worker, 16 December 2026: the call reaches the service, which answered 402, "Your AI Gateway credit balance is zero"; the tool returned that as its result. 1 test with the service played by the test.

**Verify:** a search that is answered, once credits are loaded; the service's rate limits and error forms, which its documents do not give.

### 9.4 What an agent has, in one table

| Tool | Kind | Needs | Limit |
|---|---|---|---|
| `github_get` | read | a GitHub grant in the request | — |
| `gmail_search`, `gmail_get_message`, `gmail_list_labels` | read | a Google grant, capability `gmail` | — |
| `gmail_send` | write | the same, and `allowWrites` from a guest | — |
| `drive_search`, `drive_get_file` | read | a Google grant, capability `drive` | — |
| `sheets_read` | read | a Google grant, capability `sheets` | — |
| `sheets_append`, `sheets_update` | write | the same, and `allowWrites` from a guest | — |
| `browser_fetch`, `browser_screenshot` | read | `BROWSER_HOSTS` not empty | the hosts; 9 h of browser time a month |
| `browser_act` | write | the same, and `allowWrites` from a guest | the hosts; 20 steps and 60 s a call; the same 9 h |
| `web_search` | read | AI Gateway credits on the account | 900 searches a month; 10 results a search |

Beside the tools, a guest program has the host commands `http` and `pypi` (§5.11, §5.12), `transfer` (§5.7), `store` and `store-put` (§5.14) and `checkpoint` (§5.4), which need no grant.

Not there, by decision of 16 December 2026: watching a page for changes. That needs a schedule, a memory of the last result and someone to tell, which is the work of an actor with a timer on the agentexes platform (RAVM); such an actor would call `browser_fetch` here.

**Measured** on the deployed Worker, 16 December 2026, after the last deployment: a shell command with a pipe and a file; the tool list of a command with a GitHub grant; GitHub's own 401 for a made-up token; `browser_fetch` and `browser_screenshot` (74,812 bytes) from a shell command; `browser_act` refused without `allowWrites` and, with it, Wikipedia's search form filled and submitted (417 lines, 5.3 s for the request); `github.com` refused by the browser; `web_search` (then still on Brave Search) absent without a key; a request without the Worker's token refused; the meter at 5 s of browser time for 3 calls.

**Verify:** what the bill says against the meter after a month; pages that need `"wait": "network"`; a page close to the time limit of 30 s.

**Later:** the remaining AgentEx tools (drafts, replies, labels, attachments, `drive_create`); a GitHub tool that changes data; more providers; tools defined by the caller.

## 8. Next

| Step | Content |
|---|---|
| Move into agentexes | `crates/sandbox-*`, `docs/sandbox/`, dependency `libm` justified in `engineering_setup.md` §4.2, CI checks |
| Fuzzing | The ELF loader, the image decoder, and the interpreter on random programs |
| Faster interpreter | See §6 |
| Larger images | Contract 01, after its step I1 (moving a sandbox to a new image, §5.8): content fetched from R2 on first use, a memory budget, Python; and when work goes to a Container instead |
| New objects | Host commands in the first command of a new Durable Object (§7) |
| Checkpoints | Done: a backup of another base image is restored (§5.8), and a full file system was measured (§7, item 2) |
| RAVM integration | The sandbox as an asynchronous host call with a capability (RAVM M8) |
| Files kept outside the sandbox's 14 MiB | Done: the store (§5.14, contract 03), deployed. Open: a bound for a whole deployment |
| A list of sandboxes | None exists: a sandbox is known by the name its caller used (§5.13) |
| Deployment | The open questions of §7 |
