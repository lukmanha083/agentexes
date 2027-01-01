# agentexes sandbox

A sandbox for the shell commands of an AI agent, small enough to run inside a Cloudflare Durable Object. It is a component of agentexes and lives in this folder of its repository, as a Cargo workspace of its own (`docs/README.md` there maps the components).

There is no guest kernel. Unmodified RISC-V 64 Linux programs run on an interpreter, and the Linux system calls they make are answered by about 2,000 lines of Rust. The whole sandbox is a 240 KiB WebAssembly module.

```
$ sandbox-cli assets/busybox-riscv64 'seq 1 5 | awk "{s += \$1} END {print s}"; uname -sm'
15
Linux riscv64
```

## Status

Works, measured on 16 and 17 December 2026:

| What | Result |
|---|---|
| BusyBox 1.37 (Alpine's static build): shell, pipes, jobs, signals, 300 applets | 22 integration tests pass |
| The Worker's image: BusyBox, bash 5.2, jq 1.8, git 2.49, Python 3.12 (27.0 MiB, read from the bucket) | 6 smoke checks pass on local `workerd` and on Cloudflare, where it is deployed |
| Moving a sandbox, a checkpoint or a backup to a new image by path | 5 tests pass; 8 smoke checks pass on local `workerd` and on Cloudflare (in a test Worker); deployed |
| Transfers: files handed between a sandbox and the outside (a Container) through the bucket | 5 smoke checks pass on local `workerd` and on Cloudflare; the Container side is not built |
| Alpine packages through the dynamic loader: `bash` 5.2, `jq`, GNU `grep`/`sed`/`gawk`, `git` 2.x, Python 3.12 | Run unmodified (tried by hand, not in the test suite) |
| The same command, natively and as WebAssembly | Same output and the same instruction count |
| In a Durable Object (local `workerd` through `wrangler dev`) | Commands run; files survive a restart of the runtime |
| On Cloudflare (Workers Paid), as the Worker `agentexes-sandbox`, deployed with the R2 bucket `agentexes-sandbox-backups` | Commands run; files survived a reset of the Durable Object |
| Tools on GitHub, Gmail, Drive and Sheets, with access tokens the caller supplies | 9 checks pass on Cloudflare against stand-ins for the services; not yet run with a real token |
| A browser: read a page, take a picture, fill forms and click | Pass on Cloudflare against real sites, from a shell command in the sandbox |
| Web search | Reached Cloudflare Web Search from the deployed Worker; never answered, because the account had no AI Gateway credits |
| Checkpoints of the file system: make, restore, delete; backups in R2; automatic ones; reading old files from the sandbox | 13 smoke checks pass on local `workerd` (with a restart, and with the database deleted and restored from the bucket) and on Cloudflare with R2 |
| A newly made sandbox on Cloudflare | Used to lose its first long command to a reset in about 3 of 4 cases; a command now runs without returning to the event loop, and 30 of 30 kept it (specification §7) |
| The guest's command `http`: requests to the hosts a deployment allows | 12 tests pass; 8 smoke checks pass on local `workerd` and on Cloudflare; deployed |
| Python packages installed for a task from PyPI and removed after it (`worker/guest/pyinstall`, with the Worker's lookup `pypi`) | 7 tests pass; 5 smoke checks passed on local `workerd` and on Cloudflare, and 9 pass on local `workerd` since 31 December 2026; before that: on Cloudflare; deployed |
| Files read, written, listed and removed from outside without a command; deleting a sandbox with its checkpoints, backups and transfers | 7 smoke checks pass on local `workerd` and on Cloudflare; deployed |
| The store: files a sandbox keeps in the bucket outside its 14 MiB, read back whole or in ranges | 9 tests pass; 6 smoke checks pass on local `workerd` and on Cloudflare; deployed |
| `xlsx2csv`, a compiled guest program that prints a sheet of an Excel file as CSV | 5 tests pass, a file from LibreOffice among them; 3 smoke checks pass on local `workerd` and on Cloudflare; 100,000 rows in 12 s there |
| `csv2xlsx`, a compiled guest program that writes CSV files as an Excel workbook | 3 tests pass; in the smoke test of `xlsx2csv`, 4 checks on Cloudflare; 100,000 rows in 13 s there |
| `xlsxedit`, a compiled guest program that changes cells of an Excel workbook and keeps its formats, charts and other sheets | 3 tests pass; in the same smoke test, 5 checks on local `workerd` and on Cloudflare; one cell in 100,000 rows in 17 s there |
| `docxedit`, which changes the text of a Word document (replace, set, delete, add a paragraph), and `pptx2txt`, which prints the text of a PowerPoint presentation | 4 tests pass; in the smoke test of `docx2txt`, 5 checks on local `workerd` and on Cloudflare |
| Looks in `csv2xlsx`: styles by range, merged cells, widths, filter buttons; in `xlsxedit`: styles by range on top of a cell's own, merged cells | In their tests; in the smoke test of `xlsx2csv`, 8 checks on local `workerd` and on Cloudflare |
| `xlsxedit --insert-rows` and `--delete-rows`: rows put into a sheet or taken out, with every reference on every sheet rewritten as Excel does it | 3 tests pass (68 in all); 172 changes on six workbooks computed before and after by `xlsxcalc`, six results opened in LibreOffice 26; in the Excel smoke test, 11 checks on local `workerd` and on Cloudflare; four results opened in Excel for the web without a repair: 42 and 30 formulas with the values they had, a conditional format, validation rules, links and a named range that followed the rows, and `#REF!` where rows that formulas named were taken out (20 December 2026) |
| `csv2xlsx --when` and `--chart`: conditional formats (17 conditions, colour scales, bars) and charts of seven kinds (column, bar, line, area, pie, doughnut, scatter) in a new workbook; `xlsxedit --insert-rows` and `--delete-rows` rewrite the ranges of charts and move what lies on the sheet | 3 tests pass (71 in all); in the Excel smoke test, 12 checks on local `workerd` and on Cloudflare; four workbooks opened in LibreOffice 26 and in Excel for the web without a repair, with every condition and every kind of chart shown, also after rows were put in and taken out (20 December 2026) |
| `xlsxedit --when` and `--chart`: conditional formats and charts added to a workbook that exists; chart options `labels`, `colors=`, `line=` and `right=` (lines over columns, a second axis); `--rows … --extend`: ranges that ended at the last row take the new rows in; `--sort` on a sheet a chart shows | 1 more test passes (72 in all); 3,600 changed workbooks gave an error or a file, never a crash; 13 checks of the Excel smoke test on local `workerd` and on Cloudflare; four more workbooks opened in Excel for the web without a repair, among them one LibreOffice wrote, one with a picture after rows were put in, and the charts after rows were taken out above them (20 December 2026) |
| Trend lines in charts (`trend`), icon sets (`--when … icons 3TrafficLights1`), bars of one colour, with ends of one's own and a colour below 0 (`bar 63BE7B,solid,min=0,negative=FF0000`), and `--delete-sheet` of a sheet with charts and pictures of its own | 1 more test passes (73 in all); 3,600 changed workbooks gave an error or a file, never a crash; 14 checks of the Excel smoke test on local `workerd` and on Cloudflare; two more workbooks opened in Excel for the web without a repair; found on the way and corrected: LibreOffice drew a bar below 0 to the wrong side (20 December 2026) |
| Icon sets with steps of one's own, without the values, and the newer sets (`icons '3Stars,at=100:250,numbers'`); trend lines of six kinds with equation and R² (`fit=poly2; equation; r2`); error bars (`errors=10%`); a newer rule goes with all its rows | 73 tests pass; 7,200 changed workbooks gave an error or a file, never a crash; 15 checks of the Excel smoke test on local `workerd` and on Cloudflare; two more workbooks opened in Excel for the web, one of them repaired there at first (an empty list of newer rules was left in the sheet) and without a message after the correction (20 December 2026) |
| What the first review found in the office programs (#227; 50 findings): the XML reader (comments, CDATA, `>` in a quoted value), compressed data cut short, parts with prefixes kept or refused, array formulas, sheets named with an apostrophe or in a range of sheets, tracked ends of paragraphs, text boxes, tables that are refused and not cut | 54 more tests pass (149 in all); 15 and 11 checks of the two smoke tests on local `workerd` and on Cloudflare; nothing was opened in Office |
| What a later review found (31 December 2026): the workbook's own calculation setting is found past the extensions of a view (`xlsxcalc`, `xlsxedit`, which wrote a second `calcPr` there), and one that is made stands among the workbook's own elements, under their prefix; a date set in a cell of a date style stays a number when the styles have a prefix, and is text in a workbook that counts from 1904, where `xlsxedit` wrote the number of the other count; `--chart` and `--add-sheet` write into relationships and content types under the prefix those parts have; `pyinstall --remove` removes nothing under a directory that became a link | 5 more tests pass (154 in all); 15 and 11 checks of the two office smoke tests and 10 of `pyinstall`'s on local `workerd`; not run on Cloudflare, not opened in Excel |
| A workbook of its figures inside every chart of `md2docx` and `md2pptx` (contract 04, step R3), for "Edit Data" in Word and PowerPoint | The report tests read every workbook back with `xlsx2csv` (78 in all); 11 checks of the Word smoke test on local `workerd` and on Cloudflare; **not yet** opened in Word or PowerPoint (`office-check/`, sections 12 and 13) |
| Pictures and charts on slides (`md2pptx`; contract 04, step R7), read by the code `md2docx` uses (`figure.rs`): up to four a slide, beside its text or in its whole room | 1 more test passes (78 in all); 600 changed decks gave an error or a file, never a crash; 11 checks of the Word smoke test on local `workerd` and on Cloudflare; opened in PowerPoint for the web without a repair (20 December 2026) |
| Reports in Word, the rest of the page (`md2docx`; contract 04, steps R5, R6): the look of a table (`{table: style=bands; header; widths=…; align=…; caption=…}`), a list of headings (`[[toc]]`), `--header`, `--footer` with `{page}` and `{pages}`, `--landscape`, `--paper`, `--margins` | 1 more test passes (77 in all); 600 changed reports gave an error or a file, never a crash; 10 checks of the Word smoke test on local `workerd` and on Cloudflare; opened in Word for the web without a repair (20 December 2026) |
| Reports in Word (`md2docx`; contract 04, steps R1, R2, R4): pictures (`![Caption](photo.png)`), charts of the seven kinds from CSV lines in a block, numbered captions | 3 more tests pass (76 in all), among them 300 changed pictures and chart blocks that gave an error or a file, never a crash; 9 checks of the Word smoke test on local `workerd` and on Cloudflare; a report opened in Word for the web without a repair (20 December 2026) |
| `xlsxcalc --as libreoffice`: the results LibreOffice computes, where they are not Excel's (Excel's are the default for every file) | 1 test passes (65 in all): 787 formulas as LibreOffice 26 computed them, 168 of them other than Excel's; in the Excel smoke test on local `workerd` and on Cloudflare |
| `xlsxcalc`, a compiled guest program that computes the formulas of a workbook (119 functions) and leaves without a value what it is not sure to compute as Excel does | 4 tests pass (64 then), 279 formulas as LibreOffice computed them and 79 results as Excel for the web gave them; 10 checks of the Excel smoke test on local `workerd` and on Cloudflare; 60,000 formulas in 1,317 million instructions; 513 formulas computed by Excel beside the program's values: 12 differences found and corrected; the corrected workbook of 554 opened there again: 2 more, corrected |
| Files of every writing program opened in Word, Excel and PowerPoint for the web; tracked paragraphs marked as Word needs them | 1 test more (60 in all); every file opens without repair, and Word's accept and reject agree with `docxedit`'s |
| `xlsxedit --sort` and `--delete-sheet`; `docxedit --accept-all`, `--reject-all` and `--comment-on` | 2 tests pass (59 then); 8 and 9 checks of the two smoke tests on local `workerd` and on Cloudflare |
| `md2pptx`, which writes a PowerPoint presentation from Markdown, and rows and blocks of a Word template written for every item of a list (`docxfill --rows`) | 2 tests pass (57 in all); 7 checks of the Word and PowerPoint smoke test on local `workerd` and on Cloudflare |
| Tracked changes, comments, bold and other type, paragraph styles and table rows in `docxedit`; `md2docx`, which writes a Word document from Markdown; `xlsx2csv --rows` for a sheet in parts; `xlsxedit --rename-sheet` | 4 tests pass (55 in all); in the two smoke tests, 6 and 8 checks on local `workerd` and on Cloudflare |
| `docx2txt` and `docxfill`, compiled guest programs that print the text of a Word document and fill a Word template | 6 tests pass; 4 smoke checks pass on local `workerd` and on Cloudflare; a contract of 150 pages is read in 0.7 s there |
| Tests of the Worker's parts: tools, checkpoints, backups, transfers, the store, `http`, `pypi` (`node --test worker/test/*.test.mjs`) | 62 pass |

Speed of the interpreter on BusyBox workloads, on a Ryzen 7 PRO 5850U:

| Host | Million instructions per second |
|---|---|
| Native | 120 to 160 |
| WebAssembly, Wasmtime 48 | about 95 |
| WebAssembly, local `workerd` (V8) | 57 to 69 |
| WebAssembly, on Cloudflare | about 95 (timed from the client) |

What that means in practice, on Cloudflare: `ls`, `cat`, `grep`, `sed`, a `git commit` take a few milliseconds of computing; Python starts in under a second; a shell loop of 5,000 iterations takes about 1 s. Compilers and large computations belong in a Container.

## Layout

| Path | Content |
|---|---|
| `crates/sandbox-core` | The emulator, the system calls and the file system. `no_std`, no `unsafe`, no I/O |
| `crates/sandbox-cli` | Runs a command from the host's command line; builds images |
| `crates/sandbox-cf` | The sandbox as a WebAssembly module with a plain C interface |
| `worker/` | The Durable Object and Worker that use that module |
| `docs/sandbox/specification.md` | Design, limits, measurements, open questions |
| `docs/sandbox/internals.md` | Map of the code, invariants and recipes, for whoever changes it |
| `docs/sandbox/contracts/` | What planned work must do, fixed before it is built; 01: larger images, the memory budget, when to use a Container |
| `scripts/fetch-packages.sh` | Fetches the Alpine packages of the Worker's image (bash, jq, git), checked against pinned hashes |
| `CLAUDE.md` | The short guide Claude Code loads in this directory |
| `scripts/fetch-busybox.sh` | Fetches the BusyBox binary the tests use (checked against a pinned hash) |

## Commands

| Command | Does |
|---|---|
| `scripts/fetch-busybox.sh`, `scripts/fetch-packages.sh` | Once: fetch `assets/busybox-riscv64` and the packages of the image |
| `cargo fmt --all --check` | Formatting |
| `cargo lint` | Clippy, warnings are errors |
| `cargo test --release` | Unit tests, and the BusyBox suite |
| `cargo wasm-check` | `sandbox-core` and `sandbox-cf` build for `wasm32-unknown-unknown` |
| `cargo run --release -p sandbox-cli -- assets/busybox-riscv64 --stats '<command>'` | Run a shell command; `--stats` prints instructions, speed and peak memory, `--trace` every system call |
| `worker/build.sh`, then `cd worker && wrangler dev --local` | Run the Durable Object locally; `POST /<name>/exec {"cmd": "..."}` |
| `worker/build.sh`, then `cd worker && wrangler deploy` | Deploy it |
| `node --test worker/test/*.test.mjs` | Tests of the tools, checkpoints and backups |
| `node worker/smoke/packages.mjs http://localhost:8799` | Smoke test of bash, jq and git in the image |
| `node worker/smoke/transfer.mjs http://localhost:8799` | Smoke test of transfers |
| `node worker/smoke/files.mjs http://localhost:8799` | Smoke test of the file routes and of deleting a sandbox |
| `node worker/smoke/store.mjs http://localhost:8799` | Smoke test of the store |
| `scripts/build-guest.sh`, then `node worker/smoke/xlsx.mjs http://localhost:8799` and `node worker/smoke/docx.mjs http://localhost:8799` | Builds the guest programs `xlsx2csv`, `csv2xlsx`, `xlsxedit`, `xlsxcalc`, `docx2txt`, `docxfill`, `docxedit`, `pptx2txt`, `md2docx` and `md2pptx` for RISC-V (once: `rustup target add riscv64gc-unknown-linux-musl`), and their smoke tests |
| `worker/smoke/rebase.sh` | Smoke test of moving sandboxes to a new image; starts its own local Worker twice, on port 8798 |
| `node worker/smoke/checkpoint.mjs http://localhost:8799` | Smoke test of checkpoints against a running `wrangler dev`; start that with `--var AUTO_CHECKPOINT_MINUTES:0.00001` to include automatic checkpoints |

Every request to the Worker needs `Authorization: Bearer <token>`. The token is the Worker's secret `SANDBOX_TOKEN` (`wrangler secret put SANDBOX_TOKEN`); for `wrangler dev` it is read from `worker/.dev.vars`, which is not in git. Without a configured token every request is refused.

## What a sandbox can run

A guest program has no sockets: it reaches other systems only through the Worker's command `http`, for the hosts a deployment allows (below), and there is no `pip` or `apk`. What it can run is what the image holds: BusyBox (the shell and about 300 applets), **bash**, **jq**, **git** (local repositories; not `clone`, `fetch` or `push` over a network) and **Python 3.12** with its standard library (`json`, `csv`, `re`, `sqlite3`, `subprocess` and the rest; not `pip`, `ssl`, `asyncio` or packages with compiled parts such as numpy). A package written in Python only (openpyxl, tabulate, dateutil) can be handed in as a transfer and unpacked into `/root/.local/lib/python3.12/site-packages`; it works for small data, slowly: 6 s for a table with tabulate and 23 s for a small spreadsheet with openpyxl on Cloudflare, where `sqlite3` of the standard library groups the same rows in 2 s (specification §5.10; `worker/smoke/pypackage.mjs`). Where PyPI is an allowed host, the guest script `worker/guest/pyinstall`, written into a sandbox for a task, fetches such a package itself (`pyinstall openpyxl`, `pyinstall --compile`) and removes it afterwards (`pyinstall --remove openpyxl`), which gives its room back; pandas and numpy are refused, and at 50 MiB would not fit (specification §5.12; `worker/smoke/pyinstall.mjs`; the Worker's command `pypi` finds the file for it; tried on local `workerd` and on Cloudflare). The image is 27 MiB, more than a Worker may bundle, so a sandbox reads it from the bucket, where `worker/put-image.sh <URL of the Worker>` puts it after `worker/build.sh` (specification §5.9). How the image grows further, and what goes to a Cloudflare Container instead (anything that needs sockets, threads, a compiler or much memory), is planned in `docs/sandbox/contracts/01-images.md`.

The image has an identity. When a changed image is deployed, a sandbox that stored files with the old one is moved to the new one at its next command: its own files, its changes to the image's files and its removals are carried over by path, and everything it did not touch becomes the new image's. The answer of that command says so (`"rebased"`), and the sandbox as it was is kept as a checkpoint. Checkpoints and backups of the old image can still be read and restored. This needs the bucket, which keeps the old images (specification §5.8).

## Handing files to a Container and back

Work the sandbox cannot do goes to a Container, and the two exchange files as *transfers*: named objects in the bucket, by convention gzip tar archives.

| Side | Request |
|---|---|
| In the sandbox | `tar -czf - -C /work project \| transfer put project.tgz`, `transfer get result.tgz \| tar -xzf - -C /work`, `transfer`, `transfer rm NAME` |
| Outside | `GET` and `PUT /<name>/transfer?name=NAME`, `GET /<name>/transfers`, `DELETE /<name>/transfer?name=NAME` |

A transfer holds at most 16 MiB and a sandbox at most 32 of them. They are not part of a checkpoint, and stay until deleted or until the bucket expires them, 7 days after they were written (a lifecycle rule on `transfers/`). Starting the Container and telling it the names is the platform's part and is not built here (specification §5.7; contract 01, §8).

## When the sandbox is restarted under a request

Cloudflare sometimes restarts a sandbox's object in the middle of a request (a deployment does, and so does a command that computes for seconds, waits for something and then stores; specification §7). What was stored is kept. The Worker runs a command again by itself when nothing of it was stored and it was not allowed to change data on other systems; the answer then has `"attempts": 2`. Otherwise the answer is status 503 with `"code": "sandbox_restarted"`: with `"stored": true` the command's changes are in the sandbox and only its output is lost, so do not run it again; with `"stored": false` it may be run again, after a look at what its tools did elsewhere.

A guest program reaches other systems with the command `http` (`http https://api.example.com/items | jq .`, `http post … -j '{…}'`), which the Worker carries out for it: only `https`, only the hosts the deployment lists in `ALLOWED_HOSTS` (none by default), anything but GET only with `"allowWrites": true`, and a key the caller sends with the request for one host, which the guest does not see (specification §5.11; `docs/sandbox/contracts/02-http.md`). Deployed on 17 December 2026 with `pypi.org`, `files.pythonhosted.org` and `httpbin.org` allowed; 8 smoke checks pass on Cloudflare. On Cloudflare a new sandbox's object is restarted once, at its first command that computes for seconds and then makes a request; the sandbox makes that happen before the request is sent and runs the command again, so the command is answered, at twice its time (specification §5.11).

A sandbox holds 14 MiB of its own files (41 MiB with the image; 24 MiB before the image held Python). Past that a program gets an error and the command goes on; every answer of `exec` says how full the sandbox is (`"files": {"used", "limit"}`, in bytes), so a caller can send larger work to a Container before it fails. The limit is what was measured to fit in memory on Cloudflare, where one file of 30 MB ended the sandbox's object. Should an object be ended for memory all the same, the answer is status 507 with `"code": "out_of_memory"`, and nothing of the command is stored.

## Files from outside, and deleting a sandbox

| Request | Does |
|---|---|
| `GET /<name>/file?path=/work/report.csv` | The bytes of a file |
| `PUT /<name>/file?path=/work/in.csv` (`&mode=755`) | Makes or replaces a file with the body, and its missing directories |
| `DELETE /<name>/file?path=/work/old.txt` | Removes a file, a link or an empty directory |
| `GET /<name>/files?path=/work` | What a directory holds |
| `DELETE /<name>` | Deletes the sandbox: files, checkpoints, backups and transfers. It cannot be undone; the name is free again |

No command runs for these: a file is binary-safe and may be up to 16 MiB a request, within the sandbox's 14 MiB. A write is stored and checkpointed like a command's change (specification §5.13; `worker/smoke/files.mjs`; tried on local `workerd` and on Cloudflare).

## Excel files

Python is too slow in the sandbox for a spreadsheet of more than some thousand rows. `xlsx2csv` (in `crates/guest-office`) is a program compiled outside for the sandbox's machine and written into a sandbox as a file of 388 KB: `PUT /<name>/file?path=/usr/local/bin/xlsx2csv&mode=755`, then `xlsx2csv report.xlsx > report.csv` or `xlsx2csv report.xlsx Sales | python3 sum.py` (Python's `csv` module reads it; `awk -F,` parts a quoted field with a comma in it). It writes dates as dates, takes a sheet by name or number, and converts about 150,000 rows of 5 columns in one command (100,000 in 12 s on Cloudflare); the CSV is then data for Python's `csv` and `sqlite3`. The other way, `csv2xlsx --header report.xlsx --sheet Summary summary.csv --sheet Rows rows.csv` writes CSV files as the sheets of a workbook: numbers, dates and booleans as such, the first row bold, and with `--formulas` a field `=D2*E2` as a formula; about 125,000 rows of 5 columns in one command; and it gives cells looks: `--style 'A1:E1=bold,fill=DDEBF7,border' --style 'C=format=#,##0.00' --merge A1:E1 --width A=30 --filter` (specification §5.17). And `xlsxedit in.xlsx out.xlsx C2=1300 --column F notes.txt --rows more.csv --add-sheet Rates rates.csv` changes a workbook that exists and keeps the rest of it, formats and charts included; formulas are computed when the file is next opened, not in the sandbox (specification §5.18). `docs/sandbox/office-tools.md` is a guide for the agent: the commands, and the tasks it must hand to a Container. Past that the work belongs in a Container: a larger sheet, an `.xls` file or one with a password, a task that needs the sheet's row numbers (empty rows are left out) or formats, pivot tables and charts of other kinds than the seven `csv2xlsx` and `xlsxedit` write, columns put into or taken out of a workbook that exists, and rows put in, taken out or sorted where `xlsxedit` refuses (a sheet with a table or a pivot table; a sort of a sheet with formulas) (specification §5.15, with what the platform sees in each case).

## Word documents

Two more guest programs, written into a sandbox like `xlsx2csv` (`/usr/local/bin/docx2txt` and `docxfill`, 0.4 MB each), do the office work a legal task has. `docx2txt contract.docx` prints the text, one paragraph a line: headings as `#`, clauses with the numbers Word shows (`7.2`, `(a)`), tables as `| cell | cell |`, footnotes, and tracked changes read as accepted or, with `--changes`, shown as `{+inserted+}` and `[-deleted-]`; `grep` then finds a clause and `diff` compares two versions. `docxfill template.docx out.docx client='Acme Ltd'` fills the placeholders `{{client}}` of a firm's template and leaves everything else of the file as it is; a placeholder Word stored in pieces is found, and one without a value is an error. `docxedit in.docx out.docx --replace 'thirty (30) days' 'forty-five (45) days' --delete 57 --insert-after 41 'A new clause.'` changes the text of a document that is no template: a text that must stand there exactly once, or paragraphs by the numbers of `docxedit --list`; the clauses renumber themselves (specification §5.19). `pptx2txt --notes deck.pptx` prints the text of a PowerPoint presentation, slide by slide (§5.20). With `--track --author 'J. Smith'` the same changes are tracked changes the reader accepts or rejects in Word; `--comment 41 'text'` puts a comment on a paragraph; `--bold 'words'`, `--italic`, `--underline`, `--highlight` change type; `--style 12 'Heading 2'` gives a paragraph a style; `--add-row 30 'A|B'` and `--delete-row 28` change a table. `md2docx --number-headings --page-numbers draft.md out.docx` writes a new document from Markdown (§5.21). `docxedit --accept-all` and `--reject-all` accept or reject every tracked change, and `md2pptx deck.md out.pptx` writes a plain presentation from Markdown (§5.22). A Container is needed for `.doc` and PDF files, for accepting or rejecting single tracked changes, for a document with a look of its own without a template, for changing a presentation or writing one in a given design, and for PDF output.

## The store

A sandbox's 14 MiB cannot grow, so what an agent is not working on it keeps in the store: objects in the bucket under the sandbox's name, until they are deleted.

| Side | Request |
|---|---|
| A guest program | `store-put NAME < file`, `store get NAME [OFFSET [LENGTH]]`, `store`, `store size NAME`, `store rm NAME` |
| Outside | `PUT` and `GET /<name>/store?name=NAME` (`&offset=`, `&length=`), `GET /<name>/store`, `DELETE /<name>/store?name=NAME` |

It is room to keep things, not to work in: a sandbox keeps 1024 MiB there (`STORE_MAX_MB`), one command reads at most 64 MiB of it (`STORE_READ_MB`), and what a command can do with what it reads is less: `awk` gets through about 5 MiB in a command. An object put from outside may be larger than a sandbox and is read in ranges through a pipe. The store is not in checkpoints and is deleted with its sandbox. On Cloudflare an object of 100 MB was put from outside and its 3.5 million lines counted by two commands in 52 s; taking lines apart with `awk` manages about 5 MiB and 30 s a command, so a file of more than about 20 MiB to parse is work for a Container (specification §5.14; contract 03, §7).

## Checkpoints

A sandbox's file system can be kept as a checkpoint and put back later, for example before an agent tries something it may want to undo.

| Request | Does |
|---|---|
| `POST /<name>/checkpoint` `{"name": "before the upgrade"}` | Makes a checkpoint and answers with its `id`, `name`, time, size in inodes and bytes, and the identifier of its `backup` |
| `GET /<name>/checkpoints` | The checkpoints, oldest first |
| `POST /<name>/restore` `{"id": 1}` | Puts that checkpoint's file system back; the checkpoint is kept |
| `DELETE /<name>/checkpoint?id=1` | Deletes a checkpoint, and its backup |
| `GET /<name>/backups` | The backups in object storage under this name |
| `POST /<name>/restore` `{"backup": "<identifier>", "from": "<name>"}` | Puts a backup's file system back: this sandbox's, or with `from` another's |
| `POST /<name>/exec` `{"cmd": "...", "checkpoint": 1}` | Runs a command on the checkpoint's file system; nothing it changes is kept |

```
$ curl -X POST localhost:8799/demo/exec       -H "Authorization: Bearer $TOKEN" --json '{"cmd":"echo v1 > /work/app.txt"}'
$ curl -X POST localhost:8799/demo/checkpoint -H "Authorization: Bearer $TOKEN" --json '{"name":"v1"}'
{"ok":true,"checkpoint":{"id":1,"name":"v1","created":1797413875041,"inodes":2,"bytes":86,"auto":false,"backup":"bd94b0b3-422a-4bb9-bd2c-e4d2ec73eaee"}}
$ curl -X POST localhost:8799/demo/exec       -H "Authorization: Bearer $TOKEN" --json '{"cmd":"rm /work/app.txt"}'
$ curl -X POST localhost:8799/demo/restore    -H "Authorization: Bearer $TOKEN" --json '{"id":1}'
$ curl -X POST localhost:8799/demo/exec       -H "Authorization: Bearer $TOKEN" --json '{"cmd":"cat /work/app.txt"}'
```

The last command prints `v1`. A checkpoint holds only what differs from the base image, so it is as large as what the sandbox has written. It holds files only: no process runs between two commands, and what a command did on another system (a message sent, a form submitted) is not undone by restoring. A sandbox keeps at most 16 checkpoints made by callers.

**Backups.** A checkpoint lives in the sandbox's own database and would be lost with it. With the R2 bucket `BACKUPS` (`worker/wrangler.toml`; make it once with `wrangler r2 bucket create agentexes-sandbox-backups`), each checkpoint a caller makes is also stored there, checked by SHA-256 when read back. A sandbox that lost its database gets its files back with `GET /<name>/backups` and a restore; another sandbox can restore the same backup with `"from"`, which makes a copy of a sandbox. Without the bucket checkpoints still work, and `backup` is `null`.

**Automatic checkpoints.** Before a command, the sandbox makes a checkpoint itself if files have changed since the last checkpoint and the last automatic one is `AUTO_CHECKPOINT_MINUTES` (10) old; the command's answer names it in `autoCheckpoint`. The newest `AUTO_CHECKPOINT_KEEP` (4) are kept. They have no backup.

**Reading old files.** In the sandbox, the command `checkpoint` lists the checkpoints, and `checkpoint ls ID [PATH]` and `checkpoint cat ID PATH...` read from one without restoring it:

```
checkpoint cat 1 /work/app.txt | diff - /work/app.txt     # what changed since
checkpoint cat 1 /work/app.txt > /work/app.txt            # take one file back
```

The rules are in the specification, §5.1 to §5.5.

## Tools on other systems

An agent in the sandbox can call functions on GitHub and Google: `github_get`, `gmail_search`, `gmail_get_message`, `gmail_list_labels`, `gmail_send`, `drive_search`, `drive_get_file`, `sheets_read`, `sheets_append`, `sheets_update`.

The sandbox does not obtain access itself. The platform that owns it (agentexes) holds the OAuth 2.0 grants and sends, with a request, the access tokens that request may use:

```json
{"cmd": "tool github_get '{\"path\":\"/user\"}' | jq .login",
 "grants": {"github": {"token": "<access token>"},
            "google": {"token": "<access token>", "capabilities": ["gmail"]}}}
```

| Request | Does |
|---|---|
| `POST /<name>/exec` with `"grants"` | Runs a command that may use the tools, through the guest command `tool` |
| `POST /<name>/call` `{"tool": "...", "args": {...}, "grants": {...}}` | Calls one tool directly |
| `GET /<name>/tools` | Every tool with the JSON Schema of its arguments and the scopes its token needs |
| `GET /<name>/calls` | Which tools were called, by whom, with what outcome |

In the sandbox, `tool` lists the tools the command was granted and `tool NAME '{json}'` calls one. A command may call tools that change data (`gmail_send`, `sheets_append`, `sheets_update`) only if its request says `"allowWrites": true`.

### A browser

Two more tools need no grant, because the browser is a service of the deployment itself (Cloudflare Browser Run, the binding `BROWSER`):

| Tool | Does |
|---|---|
| `browser_fetch` `{"url": "...", "wait": "load"}` | Opens the page in a real browser, runs its scripts, returns what it shows as Markdown |
| `browser_screenshot` `{"url": "...", "full_page": false, "width": 1280, "height": 800}` | Returns a PNG of the page |

| `browser_act` `{"url": "...", "steps": [...], "output": "text"}` | Opens the page and acts in it: `fill` a field, `click`, `press` Enter, Tab or Escape, `wait_for` an element, `wait`. Returns the text of the page the steps end on, or a PNG |
| `web_search` `{"q": "...", "count": 5}` | Searches the web (Cloudflare Web Search); returns titles, addresses and descriptions |

```
tool browser_act '{"url":"https://en.wikipedia.org/wiki/Main_Page","steps":[
  {"action":"fill","selector":"input[name=search]","value":"RISC-V"},
  {"action":"press","key":"Enter"}]}'
```

`browser_act` can submit forms, so a command needs `"allowWrites": true` to use it. Each call starts from `url` in a fresh browser and closes it at the end: nothing, a login included, is kept between calls. `web_search` uses Cloudflare's Web Search API through the binding `AI`, for `SEARCH_BUDGET` searches a month; it is paid from the account's AI Gateway credits, which must be loaded first (dashboard, AI Gateway).

In the sandbox: `tool browser_fetch '{"url":"https://example.com/"}' | grep ...` prints the page's text, and `tool browser_screenshot '{...}' > page.png` writes the picture to a file. Through `POST /<name>/call` the picture arrives as `png_base64`.

The browser opens only the hosts in `BROWSER_HOSTS` (`worker/wrangler.toml`), and only until the month's browser time reaches `BROWSER_BUDGET_HOURS`; `GET /<name>/browser` shows both and the time used. Cloudflare bills this service by browser time, 10 hours a month being included in Workers Paid, and its spending limits do not cover it: the budget in the Worker is the only cap.

A token lives for the one request: the Worker adds it to the tool's request to the provider's own host, and neither stores it nor shows it to the guest. A token the provider rejects comes back as the provider's answer with status 401; renewing it is the platform's work. The design is in the specification, §9. `node --test worker/test/*.test.mjs` runs the tests of this part.

The tests run in release mode because the interpreter is some ten times slower without optimisation.

To run the command-line tool as WebAssembly: `cargo build --release --target wasm32-wasip1 -p sandbox-cli`, then `wasmtime --dir=. target/wasm32-wasip1/release/sandbox-cli.wasm assets/busybox-riscv64 --stats '<command>'`.

To try other Alpine packages, unpack their `.apk` files (they are tar archives) into a directory and add `--overlay <dir>`.

## Licence

AGPL-3.0-only, as the repository (`../LICENSE`). BusyBox, which the tests and the default image use as a guest program, is GPL-2.0: it is fetched, not stored here, and it is not linked into the sandbox.
