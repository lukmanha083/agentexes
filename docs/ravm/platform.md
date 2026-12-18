# RAVM on Cloudflare: what was measured (M6a)

**Status:** Begun with M6a. The frame is in place and one experiment has run; the twelve facts of specification §18 are open (§5).

The design of RAVM rests on facts about Cloudflare that were not confirmed when it was written. Specification §18 lists them, and until each is tested the design uses the conservative assumption (decision D15). This document says how they are tested and what was found. A result that changes a limit or a rule is written into the specification and the contracts too (issue #111).

## 1. The experiments Worker

`cloudflare/experiments/` holds a Worker with one Durable Object class over SQLite, `Lab`. A request names an experiment; the Worker makes a new object for it, the object runs the experiment and its storage is deleted afterwards, so no run finds what another left.

| Part | File |
|---|---|
| The entry: who may ask, which experiment, the answer | `src/index.ts` |
| What an experiment is, and the form of a result | `src/experiment.ts` |
| The experiments, one file each, and their list | `src/experiments/` |
| Asks the deployed Worker for one run | `scripts/run.mjs` |
| Results that are kept | `results/` |

It is outside the Cargo workspace and outside CI. No check of a pull request deploys it or needs a Cloudflare account, and it is deployed by hand (§3). This is not the Preview path of `../engineering_setup.md` §7, which is built in M6.

A new experiment is a file in `src/experiments/` that exports an `Experiment`, and a line in `src/experiments/index.ts`.

### 1.1 What was decided

| Question | Decision |
|---|---|
| The language of the Worker | TypeScript. Most facts are about the platform, not about the runtime, and are shortest to ask there |
| The Rust side | Not `ravm-cf`. The facts that need the runtime in Wasm (2 and 9) load a module built for `wasm32-unknown-unknown` by a throw-away crate of the experiment that needs it (issue #109). `ravm-cf` stays empty until M6 |
| `ravm-cf` and `ravm-host` | `ravm-cf` no longer depends on `ravm-host`, which has been native only since it holds `rusqlite`. What the two share is decided with the results (issue #111) |
| Who may run an experiment | Only a request with the deployment's token. The address of a Worker is public, and an experiment costs what it writes |

## 2. The form of a result

A run answers with one JSON document:

| Field | Content |
|---|---|
| `experiment`, `fact`, `about` | What was run, and the fact of specification §18 it tests (`null` when it tests the frame) |
| `ran_at` | When, in UTC |
| `compatibility_date` | The compatibility date the Worker was deployed with (`wrangler.jsonc`) |
| `version` | The version of the Worker that Cloudflare ran |
| `params` | What the request asked for besides the defaults: how many rows, of what size, how often |
| `measured` | What was found: numbers, texts and truth values, each under a name that says what it is |

A result that this document relies on is kept as `cloudflare/experiments/results/NAME.json` (`npm run experiment -- NAME --save`), so that a later run, after the platform or the compatibility date has changed, can be held against it. Where a result depends on the plan of the account or on where the object ran, the section of that result says so. No address, account or token is part of a result.

## 3. How to run it

Needed: Node.js 22.19 or later, and a Cloudflare account that `wrangler` is logged in to (`npx wrangler login`), with Workers and Durable Objects over SQLite. With several accounts, `CLOUDFLARE_ACCOUNT_ID` chooses one. Nothing of the account is in the repository.

```
cd cloudflare/experiments
npm ci
npm run check                                   # types
npm run deploy                                  # prints the address
openssl rand -hex 32 | tee /dev/stderr | npx wrangler secret put LAB_TOKEN
```

The last line makes the token, shows it once and stores it with the Worker. Keep the address and the token in `cloudflare/experiments/.lab.env`, which git ignores:

```
LAB_URL=https://…
LAB_TOKEN=…
```

Then:

```
set -a; . ./.lab.env; set +a
npm run experiment                              # lists the experiments
npm run experiment -- row                       # runs one
npm run experiment -- row rows=1000 bytes=1024  # with parameters
npm run experiment -- row --save                # and keeps the result
```

A Worker without the secret answers nobody. `npx wrangler dev` runs it on the local machine, with `LAB_TOKEN=…` in `.dev.vars`; what is measured there says nothing about Cloudflare. `npx wrangler delete` removes the deployment and its objects.

## 4. What the frame showed

The first experiment, `row`, is the proof that the frame works: an object writes rows of random bytes to a table of its database, reads each again and compares. It tests none of the twelve facts.

Kept results (`results/`), 18 December 2026, compatibility date 2026-12-01, `wrangler` 4.176.0. In each, every row was read back the same, and the database counted as many rows written and as many read as there were rows:

| Result | Rows | Bytes each | Database | Clock over the writes | Clock over `sync()` |
|---|---|---|---|---|---|
| `row.json` | 100 | 100 | 24,576 bytes | 0 ms | 39 ms |
| `row-990.json` | 1,000 | 990 | 1,048,576 bytes | 0 ms | 16 ms |
| `row-1024.json` | 1,000 | 1,024 | 4,698,112 bytes | 0 ms | 128 ms |
| `row-large.json` | 10,000 | 65,536 | 662,032,384 bytes | 0 ms | 17,958 ms |

The time over `sync()` varied between runs of the same size: 83, 85 and 128 ms were seen for 1,000 rows of 1,024 bytes.

What follows for the experiments to come:

- **The clock of an object stands still while it computes.** `Date.now()` did not move over 655 MB of writes: it moves only when the object waits for something outside. An experiment cannot time its own writes from inside; it can time what it waits for (here `sync()`, which returns when the writes are durable), count what the database reports, or be timed by the one who asked. Issue #106 needs one of these for what a commit costs.
- **Rows are counted by the database.** Each statement reports the rows it wrote and read, which is what fact 11 asks for.
- **A row a little over 1,000 bytes takes a page more.** In a table `WITHOUT ROWID`, 1,000 rows of 990 bytes made a database of 1,048,576 bytes (as did 900 bytes, in a run that was not kept), and 1,000 rows of 1,024 bytes one of 4,698,112: about 4.7 KB a row. This agrees with SQLite's rule for such tables, which keeps at most about a quarter of a 4,096-byte page of a row in place and puts the rest on pages of its own. It matters for the tables of contract 06 §5 and for the chunk of a continuation, and is measured with facts 1 and 11 (issue #106).
- **A new version is not everywhere at once.** For some seconds after the secret was set, a request was still answered by the version without it and refused. That is a first sight of fact 10 (issue #110), not a measurement of it; a run is asked for only when the deployment has settled.

## 5. The facts

The numbers are those of specification §18.

| Fact | | Issue | Result |
|---|---|---|---|
| 1 | Row and blob size limit of SQLite in a Durable Object | #106 | Open |
| 2 | Bundle size limit, and the compressed size of the runtime | #109 | Open |
| 3 | The cheapest yield inside an event, and how CPU limits count across it | #107 | Open |
| 4 | Alarms: resolution, smallest delay, armed for "now" repeatedly | #107 | Open |
| 5 | Whether output gates hold a call between objects until writes are durable | #108 | Open |
| 6 | Order of concurrent calls between two objects | #108 | Open |
| 7 | Largest payload of a call | #108 | Open |
| 8 | Whether an object can restart its own isolate, and the cost | #110 | Open |
| 9 | Wasm memory near 128 MB | #109 | Open |
| 10 | How a deploy rolls over live objects; two versions at once | #110 | Open |
| 11 | What is billed for a commit | #106 | Open |
| 12 | Whether several shards share one isolate and its memory | #109 | Open |
