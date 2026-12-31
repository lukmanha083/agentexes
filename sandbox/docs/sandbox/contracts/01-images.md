# Contract 01 — Images

**Status:** Draft; the four open decisions were decided on 16 December 2026 (O1 to O4 below); steps I0 and I1 of §6 are built and tried on Cloudflare; the rest is for review
**Refines:** `specification.md` §3.5, §4, §5, §5.1 to §5.8, §8 ("Larger images")
**Depends on:** nothing; it is the first contract

A sandbox has no sockets, so a guest program cannot install anything: what an agent is to use must be in the image the sandbox starts from. Since 16 December 2026 that image holds BusyBox, bash, jq, git and a Python cut down to its standard library, in 27.0 MiB, read from the bucket whole (specification §5.9), which leaves a sandbox 14 MiB for its own files, 10 MiB fewer than before. This contract fixes how the image can grow to hold Python and more without the three limits that stop it today, and where the sandbox ends and a Container begins.

It does not define the Container, the platform's choice between the two at run time, or new system calls.

---

## 1. The limits

**Measured** on 16 December 2026 unless marked.

| # | Limit | Value | Today's image (8.1 MiB) | An image with Python and git (46 MiB) |
|---|---|---|---|---|
| L1 | Worker bundle, compressed | 10 MiB on Workers Paid (**Verify** the figure for the account) | 4.6 MiB of 10 | Does not fit |
| L2 | File content of a sandbox (`fsBytes`) | 32 MiB, the image counted in (40 MiB until 16 December 2026, which was more than fits: L3) | 24 MiB left for the agent | Nothing left |
| L3 | Memory of the isolate | 128 MB for everything | One file of 30 MB ended the object; 27 MB and a full sandbox of 32 MB worked (specification §7, item 2). See the budget in §4 | Does not fit |
| L4 | Stored rows and checkpoints name inodes of one image | Until step I1: a sandbox refused commands on another image. Since: it is moved by path (§5; specification §5.8) | Solved (step I1) | The same |

L1 to L3 are about size. L4 is about change: without it solved, each new image costs every sandbox its files. So L4 comes first (§6, step I1).

## 2. What an image is

An image is a **manifest** and **content**.

- The **manifest** lists every inode of the image: its number, kind, mode, owner, times, and for a directory its entries, for a link its target, for a file its length and where its content is. It is what `Fs::snapshot` writes today, with a file's bytes replaced by a reference.
- **Content** is the bytes of the files. A file's content is either *resident*, carried in the manifest as today, or *remote*, in a pack.
- A **pack** is one object in the bucket holding the content of several files end to end. A remote file's reference is `(pack, offset, length, sha256)`.

Rules:

1. The **identity** of an image is the SHA-256 of its manifest. Because the manifest holds the SHA-256 of every remote file, the identity covers all content.
2. The manifest of the image a deployment starts new sandboxes from **must** be bundled with the Worker. A sandbox must be able to start, list a directory and `stat` any file with no request to the bucket.
3. Resident content **must** include everything a command needs when no pack can be reached: BusyBox, the dynamic loader and the C library, and bash. Other content **may** be remote.
4. Packs are stored at `images/<identity>/pack-<n>` and never change. The manifest is also stored, at `images/<identity>/manifest`, so that a deployment with a newer image can read an older one (§5).
5. A pack **must not** be larger than 4 MiB. Files are placed in packs in the order of their paths, so that the files of one directory, which are read together, arrive together. A file larger than 4 MiB has a pack of its own and **must not** be larger than 16 MiB.
6. Image inode numbers are below 2^32; a sandbox numbers its own inodes from 2^32. (**Verify** that nothing today depends on a sandbox's numbers following the image's directly.)

**Decided O1** (16 December 2026): content shared between two images is not stored once. Packs stay under their image's identity, until a second image exists and the storage is worth the complication.

## 3. Reading remote content

`sandbox-core` does no I/O (decision S3), so it cannot fetch. It asks.

1. When a system call needs the bytes of a remote file that are not in memory, the process is left blocked on that system call, exactly as on an empty pipe, and `Sandbox::step` returns a new value, `Step::NeedContent { pack }`, once per pack that is wanted.
2. The host fetches the pack, checks each file's SHA-256 against the manifest, and gives it to the sandbox (`Sandbox::provide_content`). A pack that cannot be fetched or does not match is given as a failure, and the blocked system call returns `EIO`.
3. The system call is then run again from its start. This is the rule that already holds for every blocking system call (internals §7); the calls that can now block are `read`, `pread64`, `readv`, `sendfile`, `mmap` of a file, and `execve`.
4. The same command must give the same output and the same instruction count whether its content was in memory or was fetched (decision S4): a blocked process runs no instructions, and time does not advance while content is awaited.
5. Loaded remote content is a cache. It **must not** count against the quota of file content (L2), which from then on bounds only what the sandbox itself has written. It **must** be bounded by the budget of §4, and the least recently used packs are dropped first.
6. A pack **must not** be dropped while one of its files is open, or mapped by a process without having been copied. (**Verify** whether `mmap` copies a file into the guest's pages when it is mapped; if it does, mapping needs no rule.)
7. Writing to a remote file makes it the sandbox's own: its content is loaded, becomes resident in the sandbox, counts against the quota, and is stored as a row like any changed inode.

**The risk in this section.** On Cloudflare, a newly made Durable Object that returned to the event loop during a command was reset before it stored the command's changes (specification §7). Fetching a pack in the middle of a command is such a return. Therefore:

8. Before a command starts, the host **must** load the packs the sandbox used in its previous command (a list kept in `sandbox_state`), and those a request names in `"preload"` (paths or programs). A command that needs nothing else never waits.
9. M2 of §7 was **measured** on 16 December 2026, twice. A wait for the bucket in the middle of a command is not lost by itself: 20 of 20 new sandboxes kept a short first command that fetched a transfer and then wrote. But a command that had computed for some seconds *before* the wait was reset at its next storage write in up to 11 of 40 runs (specification §7). The Worker runs such a command again, so it is not lost, but it costs its time twice. Fetching content in the middle of a command is therefore allowed and is to be made rare: rule 8 is the usual way content arrives, and a pack that is still missing is asked for as early in the command as it is known (at `execve`, before the program computes).

## 4. The memory budget

One isolate holds one sandbox and has 128 MB (L3). The budget, which the implementation **must** enforce by its limits and not by hope:

| Part | Today | With this contract |
|---|---|---|
| The Worker's own code, the WebAssembly module, JavaScript objects | about 10 MiB (**Verify**) | 10 MiB |
| The bundled image, as the Worker holds it | 8.1 MiB | Manifest and resident content: at most 6 MiB |
| The file system in the module: image content | 8.1 MiB | Resident: at most 5 MiB. Remote, loaded: at most 24 MiB |
| The file system in the module: the sandbox's own files | at most 32 MiB | at most 24 MiB (L2 becomes 24 MiB, all of it the agent's) |
| Guest memory | at most 48 MiB | at most 40 MiB |
| Storing a command's changes, a checkpoint's parts, a second file system for reading a checkpoint | not bounded (**Verify**) | at most 16 MiB at a time: changes are stored inode by inode, a view shares the image's content with the sandbox |
| Total | | 125 MiB |

Rules:

1. Each limit is a constant in one place (`LIMITS` in `worker/src/index.js`), and the sum **must** be asserted there.
2. Reaching a limit **must** end in the error the specification §4 names for it (`ENOSPC`, an out-of-memory kill, a refused view), never in the isolate's own failure.
3. **Verify** before I4 what the isolate does at its limit (specification §7, item 2). If it kills the object without an error the Worker can catch, every limit above is lowered until a test that fills all of them at once passes on Cloudflare.

**Decided O2** (16 December 2026): 40 MiB of guest memory. Python used 10 MiB for `python3 -c pass` (**Measured**). A program that needs more belongs in a Container (§8).

## 5. Moving a sandbox to a new image

Today a sandbox whose stored rows were made with another image refuses commands (`image_changed`). This section replaces that refusal with a move, called a **rebase**, because the rows cannot be reused: they name inodes by number, and numbers belong to one image.

1. A sandbox records the identity of the image its rows were made with (`sandbox_state.image`, since 16 December 2026).
2. When the Worker's image differs, the sandbox is rebased before its next command, in one transaction, or not at all. It needs the old image, which it reads from the bucket (`images/<old identity>.img` while an image is one file; its manifest at `images/<old identity>/manifest` from I2); without it the sandbox refuses as today. A sandbox **must** therefore put its image in the bucket once it has stored rows.
3. The rebase first describes the sandbox as **changes by path** against the old image: paths added, paths removed, paths whose content or metadata changed. Then it applies them to the new image:

| The sandbox had | The new image has at that path | Result |
|---|---|---|
| Added a file, directory or link | Nothing | Added |
| Added a file or link | Something | The sandbox's wins; the image's is hidden |
| Added a directory | A directory | One directory: the image's entries stay, the sandbox's are added and win by name |
| Changed a file of the old image | The same file, changed or not | The sandbox's content |
| Changed a file of the old image | Nothing (the image dropped it) | Kept, as the sandbox's own file |
| Removed a path of the old image | Something | Stays removed |
| Not touched | Anything | The new image's |
| A directory the sandbox added files to | No such directory | The directory is made, holding the sandbox's files |

4. Hard links among the sandbox's own files are kept. A hard link to a file of the image becomes a copy.
5. Checkpoints are not rebased when the sandbox is. A checkpoint keeps the identity of its image; restoring one made with another image rebases a copy of its rows as they become the sandbox's, by the same table, and leaves the checkpoint as it was made. (As first written, the copy was to be a new checkpoint; it is not, so that a restore does not use up one of the 16.) A backup is treated the same way: its image is in the bucket. Reading a checkpoint builds it on its own image.
8. Before a sandbox is rebased by itself, what it was **must** be kept as an automatic checkpoint, so that the move can be looked at and undone by hand.
6. What a rebase did **must** be reported in the answer of the command that caused it (`"rebased": {"from": "...", "to": "...", "paths": n}`), because programs the agent relied on may have changed version.
7. A sandbox whose rows were stored before the image was recorded has no old identity. It **must** keep refusing, as today.

**Decided O3** (16 December 2026): a rebase happens by itself, before the next command, and is reported by rule 6.

## 6. Steps

Each step is a change that can be merged and deployed alone. No step may start before the ones above it are done.

| Step | Content | Done when |
|---|---|---|
| I0 | The curated image: BusyBox, bash, jq, git, bundled; sandboxes of another image refuse | Done on 16 December 2026: `worker/smoke/packages.mjs` passes; the bundle is 4.6 MiB compressed |
| I1 | The image in the bucket; rebase of a sandbox, of a checkpoint and of a backup (§5) | Done on 16 December 2026 on local `workerd` (specification §5.8): the tests of `Fs::rebase` build two images that differ in each way of the table of §5 and get each result; `worker/smoke/rebase.sh` changes the image under a sandbox with files, a checkpoint and a backup, and reads all three back; nothing is refused that has a recorded image and whose image is in the bucket. Done on Cloudflare the same day, in a Worker made for the test, with a sandbox of 15 MB among them |
| I2a | The simple form of I2, built first: the whole image is one object in the bucket, read before the first command; the Worker bundles its identity and size; Python in the image; a sandbox's own files are 14 MiB | Done on 16 December 2026, locally and on Cloudflare in a Worker made for the test (specification §5.9): the three smoke tests pass, sandboxes of the earlier image move, and a full sandbox survives a checkpoint, a restore and Python holding 31 MiB. Deployed to the live Worker the same day |
| I2 | Manifest with references; resident and remote content; packs written by `sandbox-cli --image` (§2). All content still loaded before the first command | The same request gives the same output and instruction count with every file resident and with every possible file remote; the bundle of a Python image is under L1; `cargo wasm-check` passes |
| I3 | Content fetched when first used, and the cache with its bound (§3) | M2 is measured first. A command that reads a file of a pack that is not loaded gets it; the instruction count is that of I2; a test drops packs under a small bound while files are open and mapped and reads them back; a pack with a wrong digest gives `EIO` |
| I4 | The budget (§4): the limits, the assertion, storing changes inode by inode, a view that shares the image's content | M3 is measured first. A test on Cloudflare fills every part of the budget at once and gets the named errors, not a lost object |
| I5 | An image with Python 3.12 as the deployment's image | `python3 -c 'print(1)'`, a script that reads and writes JSON and a script that walks a directory run on Cloudflare in a new sandbox; the smoke tests pass; the measurements M1 are taken again and written into the specification |

## 7. Measurements this contract needs

| # | Measure | Needed before | How |
|---|---|---|---|
| M1 | Which files Python opens to start, to `import json`, and for a script an agent would write; their total size | I2 (to order the packs), I5 | **Measured** on 16 December 2026, counted from `sys.modules` since `--trace` prints no paths: a script with json, csv, re, collections, statistics and datetime loads 53 module files of 1.3 MiB together, and `libpython3.12.so` of 6.2 MiB; that is 7.5 MiB of the 18 MiB of Python in the image. Start alone is 54 million instructions and 8 MiB of memory |
| M2 | Whether a new Durable Object that waits for the bucket in the middle of a command loses the command, and how often | I3 | **Measured** on 16 December 2026: not by the wait alone; sometimes when seconds of computation came before it (§3, rule 9; specification §7) |
| M3 | What the isolate does at 128 MB, and how much the Worker itself uses | I4 | **Measured** on 16 December 2026 (specification §7, item 2): the object is ended with an error the Worker sees (`out_of_memory`, status 507) and nothing is stored; the limit is met by one file of 27 to 30 MB as it is stored, not by a total of 32 MB. Still to measure: a guest that holds its whole memory while the sandbox is full, and what part is the Worker's own |
| M4 | The time of a pack fetch from a Durable Object, cold and warm | I3 | 20 fetches of a 4 MiB object, timed at the client |
| M5 | The bundle limit of the account | I2 | No longer needed for I2a: the bundle is 121 KiB compressed without the image |

## 8. When work belongs in a Container

The sandbox is for short, I/O-shaped commands (specification §1). It will not become a full Linux, and this contract does not try. Work goes to a Cloudflare Container, which the platform starts (RAVM specification §12.3), when any of these holds:

| Sign | Why the sandbox cannot do it |
|---|---|
| The program needs a socket: a package installer, a server, a database client, `git clone` | Decision S8: no sockets |
| The program needs threads: Node.js, a JVM, most compilers' drivers, a browser | Decision S8: no threads |
| The work is a build or a test suite of a real project | A compiler runs for billions of instructions; the interpreter does about 80 million a second |
| It needs more than 40 MiB of memory or more than 14 MiB of files (24 MiB once the budget of §4 is built, step I4) | §4. The 14 MiB are in force since 16 December 2026 (step I2a) |
| It takes apart a file of more than about 20 MiB, sorts or loads one of more than about 4 MiB, or reads through more than about 100 MiB | Measured on Cloudflare, 17 December 2026 (contract 03, §7): a command parses about 5 MiB in its instructions. The file is in the store, where both sides reach it |
| It reads a sheet of an Excel file of more than about 150,000 rows, an `.xls` file or one with a password, needs the sheet's row numbers or formats, writes an `.xlsx` file of more than about 125,000 rows, or one with charts of more than about 5,000, changes a sheet of more than about 100,000 rows, inserts, deletes or sorts rows in a workbook that exists, or needs the value of a formula that `xlsxcalc` does not compute (a function it lacks, an array formula; specification §5.23) | Measured, 17 December 2026 (specification §5.15 to §5.18; `docs/sandbox/office-tools.md` lists for the agent what is not possible): the compiled `xlsx2csv` converts about 750,000 cells a command and has no option for a range of rows; it reads only `.xlsx` and leaves out rows the file leaves out; `csv2xlsx` writes values, dates and formulas at about 650,000 cells a command (§5.17); anything else in a file is Python's, at some 30,000 instructions a cell |
| It reads a Word file that is not `.docx` (`.doc`, `.rtf`, a PDF, one with a password), needs a document's page layout, accepts some tracked changes and rejects others, writes a document with a look of its own without a template, changes a presentation or writes one with a design, or gives a PDF | 17 December 2026 (specification §5.16, §5.19 to §5.22): the compiled `docx2txt` reads the text of a `.docx` file, `docxfill` fills the placeholders of a template, `docxedit` changes text, paragraphs, rows and type, also as tracked changes, and comments, `md2docx` writes a document from Markdown, `pptx2txt` reads the text of a presentation, `md2pptx` writes a plain one from Markdown; laying out pages needs LibreOffice |
| It needs a package that is not in the image and is asked for by few agents | An image is one for all sandboxes of a deployment. A Python package without compiled parts is the exception: it can be handed in as a transfer (specification §5.10), slowly |
| It must keep a process alive between two commands | Decision S5 |

Rules for the boundary:

1. The sandbox **must** make these cases recognisable, so that the platform can send the work elsewhere instead of the agent guessing: every answer of `exec` carries `"files": {"used", "limit"}` in bytes, so the platform can move work to a Container before the sandbox is full (built on 16 December 2026); an object ended for want of memory is answered with status 507 and `out_of_memory` (built the same day); a command that ended because a program asked for a system call the sandbox does not have reports the numbers (`unknownSyscalls`, which the command-line tool already prints); a command stopped at its instruction limit has status `timeout`; a full file system gives `ENOSPC`.
2. The sandbox **must not** start a Container itself. It has no binding for one, and the choice costs money by the second.
3. Files are the hand-over, as **transfers** (**decided O4** and built on 16 December 2026; specification §5.7). A transfer is a named object in the bucket under the sandbox's name, by convention a gzip tar archive. Not a backup: a backup is rows against one image, which only a sandbox can read, while any program can read an archive.

   | Step | Who | How |
   |---|---|---|
   | Pack the files the work needs | The agent, in the sandbox | `tar -czf - -C /work project \| transfer put project.tgz` |
   | Start a Container for the work, telling it the sandbox's name and the two transfer names | The platform | Its own business (RAVM specification §12.3) |
   | Fetch the files | The Container | `GET /<name>/transfer?name=project.tgz` with the Worker's token, or the bucket itself (in RAVM: `GET http://sandbox.files/transfer/project.tgz`) |
   | Hand the result back | The Container | `PUT /<name>/transfer?name=result.tgz` (in RAVM: `PUT http://sandbox.files/transfer/result.tgz`) |
   | Take the result in | The agent, in the sandbox | `transfer get result.tgz \| tar -xzf - -C /work` |

   A transfer holds at most 16 MiB, a sandbox at most 32 of them. The two routes do not pass through the sandbox's Durable Object, so a Container can fetch and hand back while the sandbox runs a command. The platform's part is built in RAVM (its contract 09 §4.6, `docs/ravm/platform.md` §33): a Container of the sandbox's name is given the bucket, through the Worker that started it, under these bounds. Transfers that were never taken in are deleted by the bucket 7 days after they were written (the lifecycle rule `expire-transfers`, specification §5.7).
4. Durable state stays in the sandbox. A Container's disk is lost when it stops (RAVM specification, "never the home of durable state").

## 9. What this contract does not solve

- A file system larger than 24 MiB of the agent's own files. That needs file content that is not held in memory, which is a different change (specification §5, "load file content from SQLite on first use") and can follow I4 by the same mechanism as §3.
- Packages chosen per sandbox or per request. One image serves a deployment; §8 sends the rest to a Container.
- Speed. A faster interpreter is a separate line of work (specification §6).
