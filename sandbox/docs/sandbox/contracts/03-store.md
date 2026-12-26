# Contract 03: files kept outside the sandbox (`store`)

Status: written and built on 17 December 2026 (`worker/src/store.js`, `worker/test/store.test.mjs`, `worker/smoke/store.mjs`); steps S0 to S2 are done: it is deployed (version 8777259c) and measured on Cloudflare (§7).

## 1. Purpose

A sandbox holds 14 MiB of its own files, because its file system is in the memory of its object (specification §5.9, §7). An agent that has more than that, or was handed more than that, needs a place for what it is not working on.

The **store** is that place: named objects in the bucket, under the sandbox's name, that stay until they are deleted. A guest program puts files there, lists them, and reads them back, whole or in ranges of bytes.

It gives a sandbox more room to **keep** things, not more room to **work** in. A file still has to fit in the 14 MiB to be opened by a program as a file. What is larger is read through a pipe, a range at a time, and that is bounded too (§5).

It is not a transfer (specification §5.7): a transfer is handed over once, is small, and is deleted by the bucket after 7 days.

## 2. The commands

```
store                           lists: name, bytes, time (ISO 8601), separated by tabs
store get NAME [OFFSET [LENGTH]]  prints the object, or LENGTH bytes of it from OFFSET
store size NAME                 prints its size in bytes
store rm NAME                   deletes it
store-put NAME < file           stores standard input as NAME, replacing what had the name
```

1. `store` **must not** read standard input, so that a loop `while read name; do store get "$name"; done < list` keeps its input. `store-put` reads it and is a separate command for that reason, as `http-body` is.
2. Standard output of `store get` is the bytes, and nothing else. An `OFFSET` at or past the end prints nothing and exits with 0; a `LENGTH` past the end is cut at the end.
3. Exit codes: 0; 1 for what was refused or failed, with the reason on standard error; 2 for a wrong use.
4. Names are those of transfers: 1 to 64 letters, digits, `_`, `.` and `-`, not starting with a dot or a dash. A key **must** be built only by `key` in `store.js`, which checks the sandbox's name and the object's.

## 3. From outside

| Request | Does |
|---|---|
| `PUT /<name>/store?name=NAME` | Stores the body. It is passed on to the bucket as it arrives and does not go through the sandbox's memory, so it may be larger than a transfer; it needs a `Content-Length` (`length_required`, 411) |
| `GET /<name>/store?name=NAME` | Its bytes, passed on as they arrive; `&offset=` and `&length=` for a range |
| `GET /<name>/store` | The objects (`name`, `bytes`, `uploaded`), the bytes used and the bound |
| `DELETE /<name>/store?name=NAME` | Deletes it |

These routes need the Worker's token and do not pass through the sandbox's object: they work while the sandbox runs a command.

## 4. What it is not

1. **Not the sandbox's state.** An object in the store is not in a checkpoint or a backup and is not rewound by a restore. Copying the store into each checkpoint would multiply what the bucket holds.
2. **Deleted with the sandbox** (`DELETE /<name>`, specification §5.13), and by nothing else: the bucket's rule `expire-transfers` covers `transfers/`, and the store is under `store/`.
3. **Not shared.** A guest reaches the store of the sandbox it runs in. A caller with the token reaches any.
4. **No index beside the bucket.** The list is the bucket's own listing of `store/<name>/`; a second record would have to be kept in step with it.

## 5. Limits

The bucket is billed by what it holds and nothing at Cloudflare caps it, so every amount here has a bound.

| Limit | Value | When reached |
|---|---|---|
| What one sandbox keeps in the store | `STORE_MAX_MB`, 1024 MiB by default; 0 turns the store off | `store_full` (507); the command exits with 1. Replacing an object counts the room the old one gives back |
| Objects of one sandbox | 1000 | `too_many_stored` (409) |
| One object put by a guest | 16 MiB | Refused: it is standard input of a host command, and passes through the object's memory |
| One object put from outside | The bound of the sandbox | `store_full` |
| One `store get` of a guest | 8 MiB | Refused, not cut: a larger object is read in ranges |
| What one command of `exec` reads from the store, all its `store get` together | `STORE_READ_MB`, 64 MiB by default | Further `store get` exit with 1 and say so |

1. The bound of a sandbox is checked against the bucket's listing when an object is put. Two puts at the same moment can together pass it by one object; that is accepted.
2. The bound on what a command reads is the bound on what can be **processed** in one command. It exists because what is read passes through the object's memory a range at a time and is then the guest's work, which the instruction limit ends anyway: at the measured cost of reading (§7) a command cannot do much with more.
3. A range read from outside is not bounded: it does not touch a sandbox.

**Open** (S3): a bound for a whole deployment, all sandboxes together. Not built: a deployment's bound is the number of sandboxes times `STORE_MAX_MB`.

## 6. Restarts

`store get`, `store` and `store size` change nothing. `store-put` replaces by name, so a command run again by the Worker after a restart of its object (specification §7) stores the same object again. `store rm` of a name that is gone exits with 1, as `transfer rm` does: a command that was run again says so where the first run did not. None of them needs `allowWrites`: they change only what belongs to the sandbox.

## 7. Measured

On local `workerd`, 17 December 2026, with an object of 20.3 MB (700,000 lines of 29 bytes) put from outside. Reading costs the guest nothing: a range of 4 MiB written to a file is under a million instructions. What costs is what the guest does with the bytes, and a command has 2,000 million instructions:

| What is done with a range of 4 MiB (144,000 lines) | Instructions | So one command manages about |
|---|---|---|
| `store get … > file` | under 1 million | The command's bound |
| `wc -l`, `wc -c` | 141 million | 59 MiB |
| `gzip -1` | 249 million | 32 MiB |
| `sha256sum` | 333 million | 25 MiB |
| Python, summing a column from standard input | 747 million | 11 MiB |
| `grep -c` | 980 million | 8 MiB |
| Python's `csv` on the file | 1,027 million | 8 MiB |
| `cut \| sort \| uniq -c` | 1,571 million | 5 MiB |
| `awk`, summing a column | 1,650 million | 5 MiB |
| Python loading the rows into `sqlite3` | Over the limit | Under 4 MiB |

So the bound of 64 MiB a command (§5) is a little more than the cheapest use can do, and an agent that sums a column gets through about 5 MiB a command: a file of 100 MB is twenty commands, on Cloudflare about half a minute each (specification §5.10). The store keeps large files; it does not make the sandbox a place to analyse them. That stays work for a Container (contract 01, §8).

Ranges written one after another into one pipe are the object again, so no line is cut inside a command (`while …; do store get big.csv $o 8388608; …; done | wc -l` counted 700,000). Between commands the agent cuts at a line itself.

**On Cloudflare**, the same day, on the deployed Worker (version 8777259c): the smoke test passes (6 checks, 35 s), and so do the six others. An object of 100,625,000 bytes (3,500,000 lines), seven times what a sandbox holds, was put from outside in 19 s (the time of the client's line), read back whole in 4.3 s with the same SHA-256, and read in a range from its middle. Times are at the client; a command that reaches the instruction limit takes about 35 s there.

| What a command did with a range of 4 MiB | Instructions | Time |
|---|---|---|
| `store get … > file` | under 1 million | 1.0 s |
| `wc -l` | 141 million | 2.0 s |
| Python, summing a column from standard input | 989 million | 22 s |
| `grep -c` | 1,080 million | 19 s |
| `awk`, summing a column | 1,656 million | 31 s |
| `cut \| sort \| uniq -c` (50 different values) | Over the limit | 35 s, no result |

All 3,500,000 lines of the object were counted in two commands of 48 MiB each (1,694 million instructions and 24 to 28 s a command, 52 s in all). The ninth `store get` of 8 MiB in one command was refused, and a `get` of 12 MB; writing 20 MB of it to a file stopped at 14,766,118 bytes with `write error: No space left on device`. Deleting the sandbox removed the object (0.6 s).

**When the work goes to a Container** (contract 01, §8). From these numbers, for the platform that decides:

| The work | In the sandbox | To a Container when |
|---|---|---|
| A program must open the file whole (sort, join, load into `sqlite3`, a spreadsheet, an archive) | Up to the room left of the 14 MiB (`files` in every answer says how much), and in practice about 4 MiB for `sort` or a load into `sqlite3` | The file is larger than the room left, or than about 4 MiB for those |
| Each line is taken apart (`awk`, Python, `grep`) | About 5 MiB a command and 30 s; more by repeating the command over the next range | More than about 20 MiB: four commands and two minutes, and every boundary between commands is the agent's to get right |
| A spreadsheet (`.xlsx`) | With `xlsx2csv` (specification §5.15) about 150,000 rows of 5 columns a command, then as the lines above; with a Python library 5,000 to 10,000 rows | More than about 150,000 rows; the old `.xls` format or a file with a password; a task that needs the sheet's own row numbers, merged cells or formats; writing an `.xlsx` file of more than about 125,000 rows with `csv2xlsx` (§5.17), or one with charts of more than about 5,000 rows, or changing a sheet of more than about 100,000 rows with `xlsxedit` (§5.18) (specification §5.15, which has the table and what is seen in each case) |
| The bytes are only counted, hashed, compressed or copied | 25 to 48 MiB a command | More than about 100 MiB |
| The file is only kept, or handed on | Any size within `STORE_MAX_MB` | Never: this is what the store is for |

A Container reads the same object with `GET /<name>/store?name=…` and puts its result back with `PUT`, where the agent finds it with `store`.

**Found by this step:** output of a host command that could not be written (a full sandbox, `store get … > file`) was dropped without a word and the command exited with 0; so did `transfer get` and `http`. Since this step such a command exits with 1 and writes `write error: No space left on device` (specification §7).

## 8. Steps

| Step | Content | Done when |
|---|---|---|
| S0 | `worker/src/store.js`, the guest's commands, the routes, deletion with the sandbox | Done: `worker/test/store.test.mjs` passes (6 tests); `worker/smoke/store.mjs` passes on local `workerd` (6 checks) |
| S1 | The cost of reading through a pipe, and the bounds of §5 checked against it | Done: the table of §7 |
| S2 | On Cloudflare | Done on 17 December 2026: the smoke test passes on the deployed Worker; an object of 100 MB was put from outside, read in ranges by commands, and deleted with its sandbox (§7) |
| S3 | A bound for a deployment | Open |
