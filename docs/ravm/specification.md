# RAVM — Rust Actor Virtual Machine

## Detailed Specification and Implementation Plan

**Document version:** 0.3
**Date:** 14 December 2026
**Status:** Design baseline, recommendations accepted on 14 December 2026. The contracts (M0) are merged, the bytecode toolchain (M1) is released as `ravm-v0.1.0`, the sequential VM (M2) as `ravm-v0.2.0`, actors and the scheduler (M3) as `ravm-v0.3.0`, the standard library (M4) as `ravm-v0.4.0`, persistence (M5) as `ravm-v0.5.0`, Wasm and the Durable Object (M6) as `ravm-v0.6.0`, distribution (M7) as `ravm-v0.7.0`, and code loading and host calls (M8) as `ravm-v0.8.0`. M6a, platform validation, came before M6: the twelve facts of §18 are measured and written back here. M9 is next (§15).
**Companion:** `../engineering_setup.md` (tooling, dependencies, CI/CD).
**Supersedes:** the VM-related sections (4–8, 11.4, 17) of `rustactor_detailed_project_specification_v0.1.md`. The Cloudflare responsibility split (Workers / DO / D1 / R2) from v0.1 still stands.

---

## 0. How to read this document

- Sections 1–3 fix the decisions and the constraints.
- Section 4 is the BEAM research: every notable BEAM feature, with a verdict for RAVM.
- Sections 5–14 are the specification.
- Sections 15–18 are the plan, the risks, the open decisions and the facts still to verify.

Three labels are used throughout:

| Label | Meaning |
|---|---|
| **Decided** | Agreed in discussion, treated as fixed |
| **Proposed** | A starting value or mechanism, to be confirmed by measurement in the milestone named |
| **Verify** | A platform fact that was not confirmed when this was written. All twelve were tested on Cloudflare in step M6a and the label is no longer used: §18 has what was found |

---

## 1. Decisions carried in

| # | Decision | Status |
|---|---|---|
| D1 | RAVM (a bytecode interpreter) is built first, before native Rust actors | Decided |
| D2 | Values are immutable. There are no heap-mutation instructions | Decided |
| D3 | Scheduling is reduction-counted, BEAM-style, with preemption at any instruction | Decided |
| D4 | The runtime core has no Cloudflare dependency; it runs natively, under Wasmtime and in a Durable Object | Decided |
| D5 | One runtime per shard (one Durable Object), many logical actors inside it | Decided |
| D6 | No Erlang syntax, no OTP compatibility, no BEAM bytecode compatibility | Decided |
| D7 | Atomic turns: effects are buffered and committed together at the end of a turn | Decided |
| D8 | Two durability tiers only: volatile and durable | Decided |
| D9 | Receive is FIFO plus receive-by-reference; no general selective receive | Decided |
| D10 | A send to a full mailbox fails the sender's turn | Decided |
| D11 | One tenant per shard namespace | Decided |
| D12 | Integers are checked `i64`; no bignums | Decided |
| D13 | The module format is a stack machine | Decided |
| D14 | Per-actor arena with a copying collector | Decided |
| D15 | The unconfirmed platform facts (§18) are tested on Cloudflare at M6a, not earlier | Decided |
| D16 | A source language is built: statically typed in the manner of Rust, with its own compiler in Rust that behaves as Rust's does, within what RAVM is (§5.8). Its design is in two steps: the conventions of the standard library with a sketch of their types at the start of M4 ([`library-conventions.md`](library-conventions.md)), the full design after M4 | Decided |
| D17 | The standard library is bytecode: RASM at first, the source language once it exists. What is in Rust stays what contract 04 §6 allows, instructions and host calls, written by hand; a Rust macro generates only the glue of host calls (§14) | Decided |

## 2. What changes from v0.1

| Topic | v0.1 | v0.2 | Why |
|---|---|---|---|
| Actor state | "Actor-owned mutable state" | Immutable terms only; state changes by rebinding | D2 |
| Unit of durability | Checkpoint at safe points, with a freeze | **Turn**: everything between two blocking receives commits atomically | Immutability makes this nearly free (§8) |
| Memory | Mark-and-sweep per actor | **Per-actor bump arena with copying collection** | Same model as BEAM; rollback and actor death become O(1) (§7) |
| Receive | FIFO only | FIFO plus **receive-by-reference** | Without it, call/reply cannot be written (§6.3) |
| Tail calls | Not mentioned | Mandatory | An immutable actor loop is a tail call |
| Pattern matching | Not mentioned | First-class instructions | It is how immutable data is consumed |
| Idle actors | Always in memory | **Passivation**: idle durable actors leave memory | 128 MB ceiling (§8.5) |
| Scheduler budget | "Near the CPU limit" | Counted only; the clock cannot be read | Workers freeze the clock during execution (§3) |
| Containers | Absent | The equivalent of ports and dirty schedulers | §12 |

One correction to my earlier advice: I suggested reference counting as the collector. After working through rollback, actor death and persistence, a per-actor arena is the better fit, and §7 explains why. Reference counting stays only for large off-heap binaries.

---

## 3. Platform constraints (dated 14 December 2026; what was measured, 18 and 19 December 2026)

These shape the design. Limits change; re-check before each milestone that depends on them. A value that says *measured* is from step M6a (§18; `platform.md` has the experiments and their results); the others are what Cloudflare documents.

| Constraint | Value | Consequence for RAVM |
|---|---|---|
| Isolate memory | 128 MB, covering JS heap and Wasm memory together. Measured: nothing is refused at the limit, the isolate is reset with everything in it (near 192 MiB when it was measured, which is not promised). Durable Objects of one class mostly have an isolate each and sometimes share one; it cannot be chosen | Hard per-shard memory budget within 128 MB, which the shard guards itself by what it holds (§7.6); passivation is required, not optional |
| Wasm linear memory | Grows, never shrinks. Measured: it is given back when the object that holds the instance is built anew | A spike is permanent until the shard restarts its object (§7.6) |
| Threads | None in Workers Wasm | One scheduler per shard; parallelism only across shards |
| Clock | `Date.now()` advances only after I/O, not during synchronous execution | The scheduler cannot measure time; budgets are counted in reductions |
| CPU per DO invocation | 30 s default, up to 5 min on the paid plan; I/O wait excluded. Measured: the limit counts what one event computes, and a yield inside the event does not begin a new count | Generous, but a running slice blocks all incoming events |
| Runtime code generation | Not available for arbitrary bytes | No JIT. Hot code loading must go through the interpreter |
| DO alarms | One per object; `setAlarm` replaces the previous one. Measured: a resolution of milliseconds, about 10 ms at the least; an alarm outlives the object's memory | Timer table in SQLite, alarm armed to the earliest entry (§9.6) |
| DO lifetime | Evicted when idle or on deploy; memory is lost. Measured: dropped within 150 s without an event; moved once to another isolate after about 1.4 s of computing; reset when its isolate is over its memory | All recoverable state lives in SQLite; a shard recovers often (§8.4) |
| DO SQLite size | 10 GB per object (paid) | Shard capacity ceiling; writes fail with `SQLITE_FULL` |
| SQLite row/blob size | 8 MiB for a whole row: measured, and documented so | Chunks of at most 1 MiB stay: a row costs the same whatever it holds (§8.3) |
| DO storage transactions | Measured: none stays open while other events are admitted; what an event wrote is committed as soon as it waits for anything | The open transaction of a shard is kept in memory until its commit (§8.3) |
| DO storage billing | Rows written and rows read, and bytes stored by the month; a delete is a row written. Measured: a durable turn writes four rows, whatever the actor holds, and two when the open transaction is kept in memory | The cost of a turn is its rows, not its bytes (§8.3) |
| Calls between DOs | Measured: held by the output gate until earlier writes are durable; in the order of sending through one stub; 32 MiB serialized at most for a call and for its answer | Messages leave after the commit without waiting for it (§8.3); one stub for each peer shard (§10.2) |
| Deploys | Measured: the Worker is new within seconds; a DO that is busy keeps the old version for about five minutes and is then replaced whole; two versions run meanwhile, or for as long as two are given a share | Two releases of the runtime must read each other (§11) |
| Worker bundle size | 64 MiB uncompressed on every plan, the compressed size not counted: measured, and documented so now (the 3 MB and 10 MB compressed of earlier documents are gone) | No constraint: the runtime is 549 KiB, 188 KiB with gzip |
| Worker startup | 1 s | Module loading and recovery must be lazy, not done at startup |
| Subrequests | 10,000 per invocation by default on paid | Bounds cross-shard fan-out per event |
| Containers | lite (1/16 vCPU, 256 MiB) to standard-4 (4 vCPU, 12 GiB); ephemeral disk; started from a DO | Heavy work only; never the home of durable state |
| Dynamic Workers | Open beta; loads JS, Python and Wasm at runtime | A possible later path for native-speed tenant code; not used in v0.x |

---

## 4. BEAM feature research and verdicts

Verdicts: **Adopt** (same semantics), **Adapt** (same purpose, different mechanism), **Defer** (later version), **Reject**.

### 4.1 Execution engine

| BEAM feature | How BEAM does it | Verdict | RAVM |
|---|---|---|---|
| Register machine | X registers for arguments, Y slots on the stack | Adapt | Stack machine in the module format; simpler to validate. A register form may be used internally after loading |
| Loader rewriting | Generic instructions become specific, specialised ones at load time | Adopt | Loader pre-decodes to a fixed-width internal form; superinstructions later |
| Threaded dispatch | Computed goto | Adapt | A `match` loop (compiles to a Wasm branch table). Wasm tail-call dispatch is a later optimisation |
| JIT (BeamAsm) | Native code generation | Reject | Impossible on Workers |
| Tail calls | `call_only`, `call_last` | Adopt | `TAIL_CALL`; mandatory, verified by the validator |
| Pattern matching | `select_val`, `test_arity`, `is_tuple` and friends | Adopt | Test-and-branch instructions and jump tables (§5.5) |
| Closures (funs) | Function reference plus captured environment | Adopt | `MAKE_CLOSURE`, `CALL_CLOSURE` |
| Exceptions | Classes `error`, `exit`, `throw`; `try/catch`; stack traces | Adopt | Per-function handler tables; three classes kept |
| BIFs and trapping | Long built-ins yield and resume | Adopt | Every built-in that is O(n) must be resumable (§9.4) |
| NIFs | Native code inside the VM | Reject | Unsafe by design; replaced by host calls and Containers |
| Ports | External OS processes | Adapt | Capability-checked host calls; Containers for heavy work |

### 4.2 Data model

| BEAM feature | How BEAM does it | Verdict | RAVM |
|---|---|---|---|
| Immutable terms | All data | Adopt | D2 |
| Tagged words | Immediates and boxed pointers | Adopt | 64-bit tagged words (§5.2) |
| Bignums | Arbitrary precision | Reject for v0.x | Checked `i64`; overflow is an actor error |
| Floats | NaN and infinity raise `badarith` | Adopt | Also removes Wasm's only source of float non-determinism (NaN bit patterns) |
| Atoms | Global table, never collected, about one million limit | Adapt | Shard-level table backed by SQLite; atoms cross shards as strings; no atom creation from untrusted data |
| Tuples, cons lists | Boxed | Adopt | |
| Maps | Flat sorted array up to 32 keys, hash trie above | Adopt in stages | Flat sorted maps first, hash trie later |
| Binaries | Under 64 bytes on the heap; larger ones reference-counted off-heap; sub-binaries | Adopt in stages | Heap binaries first; shared off-heap binaries later; very large payloads as R2 references |
| Bit syntax | Bit-level matching | Defer | Byte-level binary matching first |
| Term ordering | A total order across all types | Adopt | Required for canonical map encoding and deterministic comparison |
| References | `make_ref`, unique per node | Adopt | Needed for call/reply and monitors |
| External term format | Versioned serialisation | Adapt | RTF, a canonical encoding (§5.4) |
| Process dictionary | Mutable per-process key/value store | Reject | Violates D2 |
| ETS | Shared mutable tables in memory. A table belongs to a process and is deleted when its owner exits, unless an heir was named or the table was given away; all tables are lost with the node | Adapt | Tables of programs (§8.7): ordered, without an owner, written with the turn. A memory table is kept in the shard's memory, outside the actors', and is lost with it, as ETS is with the node; a stored table is the same in the shard's store. Not before M8 |
| DETS | Tables in a file, at most 2 GB. A file that was not closed properly is repaired when it is next opened, by reading all of it | Reject | The tables above are stored already. After a failure the store holds whole transactions only (contract 06 §2.2), so the shard has no repair of its own to do |
| Mnesia | Transactions over ETS and DETS tables. A change to a table on disc goes to a log, which is written into the table files at intervals and read again at start | Reject | A turn is the transaction. A database is a program on the tables above, not a part of the VM |
| `persistent_term` | Global read-mostly constants | Defer | Module constant pool covers the main use |

### 4.3 Processes and signals

| BEAM feature | Verdict | RAVM |
|---|---|---|
| Lightweight processes (about 2.6 KB each) | Adopt | Target at most 2 KB for an idle in-memory actor — to be measured |
| Per-process heap, copy on send | Adopt | §7 |
| Asynchronous signals, ordered per sender–receiver pair | Adopt | Same guarantee within a shard and across shards (§10) |
| Selective receive | Adapt | Only receive-by-reference in v0.x (§6.3) |
| `receive ... after` | Adopt | Timeout on every receive form |
| Links, `trap_exit`, exit signals | Adopt | |
| Monitors and `DOWN` messages | Adopt | Cross-shard form in §10.4 |
| `spawn_link`, `spawn_monitor` (atomic) | Adopt | Separate spawn-then-link has a race; the atomic forms are instructions |
| Local registered names | Adopt | Per-shard registry |
| Global registry (`global`, `pg`) | Adapt | A name hashes to a slot and a slot belongs to a shard, so the name is the route; no registry service on the message path (§10.3) |
| `hibernate` | Adapt | Becomes passivation to SQLite (§8.5) |
| Priorities (max, high, normal, low) | Adopt in stages | `normal` and `high` for user actors; `max` for system actors |
| `process_info`, tracing | Adopt in stages | Introspection host API; trace hooks behind a flag (`contracts/10-hardening.md` §4, §5) |
| Unforgeable identity | BEAM has none (`list_to_pid`) | PIDs and capabilities cannot be constructed from data (§13) |

### 4.4 Scheduler

| BEAM feature | Verdict | RAVM |
|---|---|---|
| Reductions, about 4,000 per slice | Adopt | §9 |
| One scheduler per core, work stealing | Adapt | One scheduler per shard; balancing is where new actors are placed, deferred (§10.6) |
| Dirty schedulers | Adapt | Asynchronous host calls; Containers |
| Garbage collection charged in reductions | Adopt | |
| Timer wheel | Adapt | In-memory wheel, SQLite table, single DO alarm |
| Scheduler sleep | Adapt | The DO goes idle and may be evicted |

### 4.5 Distribution and code

| BEAM feature | Verdict | RAVM |
|---|---|---|
| Transparent remote send | Adopt | Same `SEND` instruction; routing by PID |
| Full mesh, heartbeats, `nodedown` | Reject | A shard is never "down", only asleep. Heartbeats would keep every DO awake and billed |
| Atom cache per connection | Defer | Strings first |
| Two code versions, purge kills old processes | Adapt | Content-addressed immutable modules; upgrade at turn boundaries (§11) |
| OTP behaviours (`gen_server`, `supervisor`) | Adapt | A small standard library written in RAVM bytecode, not built into the VM |

---

## 5. Bytecode and data model

### 5.1 Machine model

- Stack machine. Terms are dynamically typed; the validator checks structure and stack height, and each instruction checks the types of its operands when it runs.
- Each function declares parameter count, local count and maximum operand depth.
- Locals are frame slots. Re-assigning a slot is allowed; it does not mutate any heap object.
- Call frames live in a per-actor frame stack that the VM owns. Nothing about an actor is ever on the native or Wasm stack between instructions. This is what makes preemption, persistence and migration possible.

### 5.2 Terms

A term is one 64-bit word.

The twelve term types, equality, the total order, the limits and the memory layout are fixed in `contracts/01-terms.md`. In summary:

| Kind | Representation |
|---|---|
| Small integer | Immediate (61 bits); integers outside that range are boxed as full `i64`, invisibly to bytecode |
| Atom (including `true` and `false`), Nil (the empty list) | Immediate |
| Local Pid | Immediate where it fits, boxed otherwise |
| Float | Boxed `f64`; never NaN, infinite or −0.0 |
| Tuple, list cell, map, binary, closure | Boxed, in the actor's arena |
| Reference, remote Pid, capability | Boxed, opaque |

There is no boolean, null or string type: booleans are atoms, and text is a binary. Lists are always proper.

The tag layout was provisional until the M2 benchmarks and was kept (`calibration.md` §6). Bytecode never sees a raw address: boxed terms are offsets into the owning actor's arena.

### 5.3 Rules that immutability imposes

1. No instruction writes into an existing heap object.
2. A new object can only refer to objects that already exist. Therefore the heap has **no cycles**, and **old objects never point to newer ones**.
3. "Updating" a tuple or map allocates a new one. The built-in may reuse the old storage only when the VM can prove nothing else refers to it (a later optimisation, invisible to programs).

Rule 2 is the property that §7 and §8 depend on.

### 5.4 RTF — canonical term format

One versioned encoding used for cross-shard messages, persisted state, external requests and module constants. The bytes, the decoder rules and the size limits are fixed in `contracts/02-rtf.md`. In summary:

- Canonical: one term has exactly one encoding (map keys in term order, shortest integer form). This allows content hashing and deterministic tests.
- Atoms are encoded as strings. PIDs are encoded in full (§10.1).
- Closures are encoded as module hash, function index and captured terms. The module is resolved when the closure is called, not when it is decoded.
- Each input has a context (storage, shard channel, external, module constant) that fixes which term types it may contain. Nothing from outside the cluster can contain a PID, reference, capability or closure. Capabilities do not cross shards in v1 (`contracts/09-host-calls.md` §2.5).
- Decoding is a security boundary: size limits and an explicit work stack instead of native recursion. There is no separate nesting-depth limit.
- There are two decoders. The toolchain decoder in `ravm-format` runs in one call and produces an owned term. The arena decoder in `ravm-core` is the one actors use, and is built with the first thing that needs it, messages (M3; it was not part of M2): it is resumable, so that a large decode is charged in reductions. Both must accept and reject exactly the same inputs.
- Shared subterms are not preserved: the encoding is a tree, so a term can be far larger encoded than in memory. A term whose encoding would exceed the applicable size limit is not encodable; the send raises `system_limit`, or the durable actor's turn is aborted and it exits (`contracts/01-terms.md` §5).

### 5.5 Instruction groups

Every instruction's opcode, operands, stack effect, errors and cost class are fixed in `contracts/04-instructions.md`. In summary, format version 1 has 98 instructions:

| Group | Instructions |
|---|---|
| Stack and locals | `NIL`, `INT`, `ATOM`, `CONST`, `DUP`, `POP`, `SWAP`, `LOAD_LOCAL`, `STORE_LOCAL` |
| Arithmetic | `ADD`, `SUB`, `MUL`, `DIV`, `REM`, `NEG`, conversions, bitwise; checked, with no implicit Integer/Float conversion |
| Comparison | `EQ`, `NE`, `LT`, `LE`, `GT`, `GE` under the term equality and order; `NOT` |
| Construction | `MAKE_TUPLE`, `CONS`, `MAKE_MAP`, `MAP_FROM_LIST`, `MAP_PUT`, `MAP_REMOVE`, `SET_ELEMENT`, `BINARY_CONCAT`, `BINARY_FROM_LIST`, `MAKE_CLOSURE`, `ATOM_TO_BINARY` |
| Access | `SIZE`, `LENGTH`, `GET_ELEMENT`, `ELEMENT`, `HEAD`, `TAIL`, `MAP_GET`, `MAP_TO_LIST`, `BINARY_SLICE`, `BINARY_AT` |
| Type tests | `IS_INT`, `IS_FLOAT`, `IS_ATOM`, `IS_NIL`, `IS_LIST`, `IS_TUPLE`, `TEST_ARITY`, `IS_MAP`, `IS_BINARY`, `IS_PID`, `IS_REF`, `IS_CLOSURE`, `IS_CAP`; each pops its operand and branches on failure. `SWITCH_ATOM` and `SWITCH_INT` jump tables |
| Control | `JUMP`, `JUMP_IF_TRUE`, `JUMP_IF_FALSE`, `CALL`, `TAIL_CALL`, `CALL_EXT`, `TAIL_CALL_EXT`, `CALL_CLOSURE`, `TAIL_CALL_CLOSURE`, `RETURN` |
| Errors | `RAISE class`, `RERAISE`, and handler tables per function |
| Actors | `SELF`, `MAKE_REF`, `SPAWN`, `SPAWN_LINK`, `SPAWN_MONITOR`, `SEND`, `EXIT_SIGNAL` |
| Receive | `RECEIVE`, `RECEIVE_REF`, each with a timeout branch |
| Supervision | `LINK`, `UNLINK`, `MONITOR`, `DEMONITOR`, `SET_TRAP_EXIT` |
| Names | `REGISTER`, `UNREGISTER`, `WHEREIS` |
| Scheduling | `YIELD` |
| Host | `HOST_CALL` |
| Releases | `REBIND` |

`CALL` targets a function in the same module. `CALL_EXT` targets an import, resolved through the release the actor is bound to (§11).

Booleans are atoms, so there are no `TRUE` or `FALSE` instructions. An actor ends itself with `RAISE` of class `exit`; there is no separate exit instruction. There is no `CHECK_BUDGET`; the interpreter counts on its own. There is no `SLEEP`; it is `RECEIVE_REF` on a fresh reference with a timeout.

Local slots that are not parameters start as Nil, so the validator tracks only the operand-stack height (§5.7).

### 5.6 Module format

The byte layout, limits and structural validation are fixed in `contracts/03-module-format.md`. In summary, a module is a magic number, a format version and eight sections in fixed order:

- An **atom table** local to the module, mapped to shard atoms at load.
- **Meta**: module name and host ABI version.
- A **constant pool** of RTF terms.
- An **import table** (functions of other modules it calls). Exports are a flag on each function.
- A **host call table**: the host functions the module may call.
- A **function table** and a **code** section with one body and one **handler table** per function.
- An optional opaque **debug** section.
- Module identity is the SHA-256 hash of the whole file.

### 5.7 Validation

Everything in v0.1 §5.8, plus:

- Stack height is checked across all control-flow joins; unreachable code and falling off the end of a function are rejected.
- A tail call must leave nothing else on the stack and must not lie inside a handler's range.
- Handler table ranges are well-formed and nested.
- Every `HOST_CALL` id is covered by a declared capability.
- No instruction sequence can produce a PID, reference or capability from an integer or binary.

A module that passes validation cannot corrupt the runtime or read another actor's data. That claim is tested by fuzzing from M1 onwards: the decoders, the validator and the assembler are fuzzed every night (`../engineering_setup.md` §6.2), and since M2 so is the interpreter: every function of every accepted module is run, and must not make the runtime fault, exceed its memory limit, or end differently when its run is cut and collected (within the bounds given in `../engineering_setup.md` §6.2). Exact equality of results under every cut is what the semantic suite checks.

### 5.8 Authoring before a language exists

v0.x has no source language. Two tools make the VM usable and testable:

1. **RASM**, a text assembly in which atoms, functions, imports and host calls are written by name and code offsets as labels, compiled to the module format. Needed for tests regardless. Implemented in M1 with a disassembler (`ravm_format::rasm`); its syntax is in [`rasm.md`](rasm.md). Local slots are numbers, not names.
2. A **Rust builder API** that emits modules programmatically. In M1 this is `ModuleParts`, a plain description of a module's tables, which `Module::from_parts` encodes and validates.

A source language that compiles to RAVM is a separate project (D16). It is typed in the manner of Rust: structs and enums, generics and traits, pattern matching, `Result` and `Option` in place of exceptions and null, with types that are checked and then erased when a module is compiled. Its compiler is written in Rust for RAVM, emits modules through the builder above, and behaves as Rust's does: strict, and with errors that say what is wrong and where. It is not Rust: terms are immutable and collected, so it has no ownership, borrowing or lifetimes and no mutation. And it is not a front end for an existing language, because what makes RAVM different has to be part of the language, not added to one that does not know it:

- **Turns.** A send or a spawn happens when the turn commits, and a turn that fails leaves nothing (§6.4).
- **Integers** are checked `i64` (D12), not of any size as on BEAM.
- **Time and randomness** are host calls that need a capability (§9.7, §12), so a function that uses them shows it.
- **Messages are typed**, over the two receive forms of §6.3: the oldest message, and the reply that carries a given reference. There is no receive by pattern (D9), and the language offers none.
- **Durability** is an option of a spawn that the types know.

The design is written in two steps, both before any compiler code. First, at the start of M4, the conventions the standard library is built on, with a sketch of the types the language will give them ([`library-conventions.md`](library-conventions.md)): the library is written in RASM before the language exists (D17), and what it fixes there the language has to be able to type. Then, after M4, the design itself as a document of its own, informed by what writing the library was like; when it is implemented is set then. What is built on the library (durable workflows, event streaming) is written in the language, not in RASM. The immutable data model was chosen so that such a compiler is simple.

---

## 6. Actor model

### 6.1 What an actor is

| Part | Content |
|---|---|
| Identity | PID |
| Code binding | Module hash and current function |
| Frame stack | Call frames with locals and operand values |
| Arena | Its private heap (§7) |
| Mailbox | Ordered queue of received messages |
| Flags | Priority, `trap_exit`, durability tier |
| Relations | Links, monitors (both directions), registered name |
| Accounting | Reductions left in this slice, heap bytes, mailbox bytes |

### 6.2 Lifecycle

```
            spawn
              │
              ▼
          RUNNABLE ◄──────── message / timeout / host result
              │                        ▲
        scheduled                      │
              ▼                        │
          RUNNING ── receive, empty ──► WAITING ── idle long enough ──► PASSIVE
              │                                                            │
              ├── budget spent ──► RUNNABLE                    message ────┘
              │                                             (reload, then RUNNABLE)
              └── return / exit / uncaught error ──► EXITED (reason)
```

`PASSIVE` exists only for durable actors: state in SQLite, nothing in memory.

### 6.3 Receive

- `RECEIVE timeout` takes the oldest message. If the mailbox is empty the actor waits.
- `RECEIVE_REF timeout` takes a reference from the stack and takes the oldest message that is a tuple containing that reference in a fixed position; other messages stay queued in order.

Why the second form is required: a synchronous call is "send a request tagged with a fresh reference, then wait for the reply carrying that reference". With FIFO-only receive, any unrelated message arriving in between breaks the caller. BEAM optimises exactly this case; RAVM supports only this case. General selective receive (arbitrary patterns over the mailbox) stays out: it makes mailbox cost unbounded.

`RECEIVE_REF` takes the oldest matching message in the whole mailbox. No message that was in a mailbox before this shard issued a reference can contain that reference, whichever actor it was issued to. So the VM knows for every message whether it arrived before a given reference of this shard was issued, and scans only from the first that did not (`contracts/05-execution.md`, C16); this is BEAM's receive-marker optimisation, extended to references received from other actors of the shard. For a reference this shard did not issue there is no such position, and the whole mailbox is scanned. The shortcut must never change which message is taken.

### 6.4 Turns

**A turn is the execution of one actor from one of three starts — its first scheduling after it was spawned, a receive taking a message, or a receive timing out — until it next reaches a receive instruction (or exits).** Every receive ends the turn, even when a message is already waiting, so a turn consumes at most one message. A turn may span several scheduler slices. The exact rules, and the outcome of every turn, are fixed in `contracts/05-execution.md`.

During a turn, effects are **buffered, not performed**:

- Messages sent.
- Actors spawned.
- Links, monitors and name registrations changed.
- Asynchronous host calls requested.

At the end of the turn, the shard commits in one step: the actor's new continuation, the consumed message's removal, and all buffered effects. If the turn fails (uncaught error or throw, limit exceeded, kill, or a check made at commit such as a full mailbox), the buffer is discarded and the actor's exit is the only effect. An actor that ends by returning or by an uncaught `exit` commits its last turn.

Consequences:

- An actor is never observed half-way through handling a message.
- Sends inside a turn become visible together, at commit. (BEAM delivers immediately. This is a deliberate difference.)
- An asynchronous host call does not end the turn: it returns a reference at once, the request is committed as an effect with the rest of the turn, and the result arrives later as the message `{host_reply, Ref, Result}`. So external side effects are requested exactly once per committed turn and executed at least once; each carries an idempotency key derived from actor, turn number and call index.
- A turn that never blocks (an infinite loop) never commits. A per-turn reduction ceiling turns that into a crash.

**Proposed** escape hatch: `YIELD` does not end a turn. A later `COMMIT` instruction could, for long computations that want intermediate durability. Not in v0.x.

### 6.5 Exit, links and monitors

Semantics follow BEAM:

- An actor exits with a reason term. `normal` is not an error.
- An abnormal exit propagates along links and kills linked actors unless they trap exits, in which case they receive an `EXIT` message.
- A monitor delivers one `DOWN` message with the reason, and is one-directional.
- `kill` cannot be trapped.
- An actor's exit always notifies its links and monitors, whether its final turn committed or aborted: the exit is the one thing an aborted turn leaves behind. Signals sent with `EXIT_SIGNAL` are effects of the sending turn and are emitted at its commit.
- A change to `trap_exit` takes effect at commit; signals are handled with the committed value.

### 6.6 Supervision

Supervisors are ordinary actors from the standard library (§14), built on `SPAWN_LINK`, `trap_exit` and monitors. The VM contains no supervisor logic. Strategies (one-for-one, one-for-all, rest-for-one), restart types and restart intensity are library code.

The VM guarantees the one thing a library cannot: when a shard is reloaded, every durable actor and its relations come back, and every volatile actor that was lost produces the exit signals and `DOWN` messages its watchers are owed (§8.4).

---

## 7. Memory

### 7.1 Model

Every actor has a private **arena**: a chain of fixed-size chunks from a shard-wide chunk pool, filled by bump allocation. This is BEAM's per-process heap.

In M2 an arena is one growable array of words with a size limit, which is all a single actor needs. The chunk pool belongs to the shard and arrives with it in M3; the arena's interface does not show which of the two is underneath.

| Property | Result |
|---|---|
| Allocation | Increment a pointer |
| Actor exit | Return its chunks to the pool: O(chunks), no traversal |
| Accounting | Exact per actor, enforced on every chunk request |
| Isolation | A boxed term is an offset into its own arena; it cannot name another actor's memory |

### 7.2 Why not reference counting

| Concern | Reference counting | Arena |
|---|---|---|
| Freeing a large structure | Cascade of frees; needs an incremental free queue | Chunks returned in one step |
| Turn rollback | Must undo counts | Reset the bump pointer |
| Count updates | On every copy of a pointer, in the hot loop | None |
| Compaction | None; fragmentation in a memory that cannot shrink | Copying collection compacts |
| Cross-actor sharing | Easy, but breaks accounting | Not needed (copy on send) |

**Why not ownership.** Memory that is freed where its owner ends, as in Rust, is something a compiler proves about a source program before it runs. RAVM runs modules it does not trust, whose terms are typed only when an instruction looks at them (§5), so the proof would have to be made by the validator over linear types in the module format: a much larger format and validator, for what the arena already gives. An actor owns its whole arena and nothing else can refer into it; it is returned in one step when the actor exits; what a failed turn allocated is given up by moving one pointer (§7.4: the frames and the effect buffer are restored beside it); and because terms are immutable a collection needs no write barrier (§7.3). Ownership does its work one level down: the runtime itself is Rust without `unsafe`.

### 7.3 Collection

A copying collector per actor: copy what is reachable from the roots (frame stack, mailbox) into fresh chunks, release the old chunks.

Rule 2 of §5.3 gives two free optimisations:

- **Generational without a write barrier.** Old objects cannot point to young ones, so a minor collection only needs to scan roots and the young region.
- **Turn-end collection.** At the end of a turn the live data is usually just the state term. Copying it out and dropping the rest is cheap.

Collection happens only between instructions, is charged in reductions, and is resumable for large heaps (it must not blow the shard slice).

As implemented in M2 (`ravm-core`, module `gc`): a collection copies the live terms of the current turn (everything above the turn's mark; the whole arena when no turn has been marked) and puts them back in place, packed. The mailbox is not a root: messages wait outside the arena as RTF documents and are decoded into it when they are taken (§7.5).

- **When.** A collection begins between instructions when the turn's terms have grown to twice what the last collection left (at least 4,096 words), when an instruction finds no room, or when the embedder asks. None begins while an exception is looking for its handler; it waits until the handler is found or the frames are gone.
- **No room.** An instruction that finds no room has changed nothing, and runs again from its beginning after a collection. The actor ends with `heap_limit` when an instruction finds no room and a collection has finished with no instruction completed and no exception unwound since: then nothing more can be freed.
- **Copy reserve.** While it runs a collection needs memory outside the arena: at most the size of the region it collects, plus one word of marks for every 64 words. This is the copy reserve of §7.6. It is taken when the collection begins. If it cannot be had, a collection that began because the terms had grown is put off until an instruction finds no room, and one that began because an instruction found no room ends the actor with `heap_limit`.
- **Turns.** A turn's mark (§7.4) is not set while a collection is unfinished, nor while an instruction that was cut has an object half built: an object lies in one region.

### 7.4 Turn rollback

At the start of a turn the VM records the arena's bump position and a copy of the frame stack (at a blocking receive this is small). Everything allocated in the turn lies above the mark, and nothing below the mark can refer to it. Aborting a turn is: reset the bump pointer, restore the frames, discard the effect buffer.

A minor collection during a turn must keep the pre-turn region intact. That constraint is part of the collector's specification.

As implemented in M3 (`ravm-core`, module `shard`): nothing is reset when a turn aborts, because an aborted turn is always the actor's last (contract 05 §2.6): the effect buffer is dropped and the actor is gone with its whole arena and all its frames, which undoes more than a reset would. The term that says why it exited was built in the aborted turn, and it is copied out to whoever is told before the arena is given back. So no copy of the frame stack is kept in memory. What an actor was at its last commit matters again after an eviction, and there it is read from storage (§8), not from a copy.

The mark is therefore only what makes a collection during a turn cheap: the region below it is not scanned, and not collected either. An actor's first turn has no mark, so that what it was given at its spawn can be collected once it is dropped. A later turn's mark is set where the turn before it ended, after the collection at the end of that turn (§7.3). As implemented in M3, a turn that ends at a receive sets no mark either: a mark without a collection at the end of the turn would keep everything the earlier turns left, live or not, for the actor's whole life. Every collection is therefore of the whole arena. Marks and the turn-end collection arrive together with persistence (M5), where the same pass writes the continuation (§8.2).

### 7.5 Messages and large binaries

- Sending encodes the term as an RTF document into the effect buffer, charged to the sender in reductions. At commit the document is put in the receiver's mailbox, and it is decoded into the receiver's arena when the receiver takes it, charged to the receiver (contract 05 §3.3). **Later:** a direct heap-to-heap copy for local targets.
- **Later:** binaries above a threshold live off-heap in a shard-level store with reference counts, and are shared rather than copied. BEAM's known problem with this (a long-lived actor holding a small slice of a huge binary) is avoided by copying small slices.
- Payloads above a configured size do not travel in messages; they go to R2 and the message carries a reference.

### 7.6 Shard memory budget

A shard has one budget, `shard_bytes` (contract 07 §3.2): what its actors may hold together. As implemented in M6 (`ravm-core`, module `shard`) the shard counts, for each actor in memory, the words of its terms and of their marks, of its frames as they are reserved and of the room a collection in progress took, at eight bytes each; the bytes of the messages in its mailbox and of those its turn has sent, as they encode; the actors its turn has spawned, until the turn's commit has made them, by their words at eight bytes and the bytes of their stored state, and one that a `SPAWN` that was cut short is still making, by its words; and, without a store, the bytes of its continuation. The count is kept as the actors change, and is the same on every platform, since it counts what is in use and not what the allocator gave. It is not the size of the Wasm memory: it leaves out the shard's own tables, the atoms, the code and what the allocator keeps over.

**Admission** holds against the budget the part of that count that does not depend on what the shard keeps in memory: every actor but a durable one that is as its continuation has it (contract 06 §8). The count also holds the records of the channels to other shards, by the bytes of their terms (contract 08 §8), and admission those of them that have no row. What the channels hold does not count when the shard decides to drop actors that wait from memory: dropping one gives none of it back. So a refusal is the same in a run that drops actors from memory early, late or never, and with a store or without one (P11):

- A spawn from outside is refused with `system_limit` (contract 07 §3.7: −5) when the new actor would take the count past the budget; `SPAWN` raises `system_limit` (contract 05 §5.2).
- A message from outside is refused in the same way, and `SEND` and `EXIT_SIGNAL` raise `system_limit` for a message that would (contract 05 §3.5), held against the room there is when the message is encoded whole: one whose encoding was cut short may find more or less than when it began.
- An actor is never refused when it is loaded, nor a notice of an exit, nor a message when its turn commits: what it is for was accepted before. And an actor's own heap grows within `actor_words` whatever the budget: the budget is passed by what runs, and comes back when it ends or waits.

A full shard refuses a request, which is a spawn, and a message, so it gets room back when its actors end, or when durable ones wait. After activation, `ravm_load` adds a module to the release of the running shard (contract 07 §3.1). The addition is only an addition: a module whose name the release already has is refused with `bad_module`, and a refused module leaves the shard unchanged, its atoms included.

**When it nears the budget**, past seven eighths of it by the whole count, the shard drops from memory the durable actors that have waited longest (§8.5, contract 06 §8).

The count is of what an actor holds, not of what the runtime keeps for it: an actor that holds nothing is counted at 88 bytes and takes 1.46 KB of Wasm memory (`platform.md` §22). So the budget does not bound actors that hold little; `max_actors` does (16,384, which are 24 MiB of memory when they hold nothing).

The default is 48 MiB. Measured in a Durable Object (`platform.md` §15): a shard full of actors that each held a list of some 80,000 words refused its 79th at 48.4 MiB counted, when its Wasm memory was 81.3 MiB, some 1.7 times as much, most of it the room an arena's vector of words keeps when it grows. So the budget is some 60 % of what the Wasm memory may be, and 48 MiB keeps that near 80 MiB, within the 128 MB that are documented, with the rest for the Worker, the code and the atoms.

What M6a found of this budget (§18, facts 9 and 12): the platform refuses nothing at the limit and gives no error that can be caught, it resets the isolate; the reset came near 192 MiB, above the 128 MB that are documented and are what the budget counts on; and a shard has an isolate to itself as a rule but not always, which it cannot choose or see. So the budget stays an amount for one shard within 128 MB, and the shard's own count of what it holds is the only guard: the size of its Wasm memory can be read at any time, what the isolate holds in all cannot.

Because Wasm memory never shrinks, the host holds the size of the memory against what the shard counts (`held` of `ravm_status`, contract 07 §3.5), and when the gap is large, the shard is committed and the object restarts. M6a confirmed the means (§18, fact 8): `ctx.abort()` ends the object and the next event builds it again, about 14 ms later than an event takes, in the isolate it was in. The Wasm memory is given back if the object holds the instance, and not if the code of the Worker holds it outside any object: the adapter keeps the instance in the object. Other events of the object that are under way fail at that moment, so the shard restarts when it is settled and has let out what it held. As implemented (`cloudflare/runtime/src/shard.ts`; the mark is of M9, issue #281, `platform.md` §41): when nothing is runnable, the memory is more than 32 MiB and more than two and a half times what it was when the shard was opened and what the shard counts now, no volatile actor is alive, which would end with the memory (§8.4), and no channel holds a record, the alarm is armed for now; so it is, whatever is alive and once in ten minutes at the most, when the memory is more than 120 MiB, a little under what the platform documents for an isolate, which resets one that is over its limit with the events under way in it; the alarm ends the object if nothing waits for it, and arms itself again first, so that the next life activates the shard from its store at once. In a Durable Object a memory of 66.5 MiB was given back so, and the next life was 1.2 MiB (`platform.md` §15). A shard says how many of its actors are volatile for this (`volatile` of `ravm_status`, contract 07 §3.5). The mark before M9 did not ask, and ended the volatile actors that waited in a shard whose memory had grown.

---

## 8. Persistence

The exact rules are in `contracts/06-persistence.md`: the store, the bytes of a continuation, the tables, what a commit writes, recovery and passivation. This section says what persistence is for and how it is shaped.

### 8.1 Tiers

| Tier | What is stored | Lost on eviction | Cost |
|---|---|---|---|
| **Volatile** | Only its links and monitors with durable actors and with other shards | State, mailbox | No write per turn |
| **Durable** | Continuation, mailbox, relations, timers, pending effects | Nothing committed | The writes of every turn, in a transaction that several turns may share (§8.3) |

v0.1 had a third "checkpointed" tier. With turn commits it adds complexity without a clear use, so it is dropped (D8).

### 8.2 What a continuation is

For a waiting actor: module hash, frame stack, and every term reachable from the frames, encoded in RTF. Because the heap is acyclic and immutable, this is a plain tree walk — the same walk the collector does. For a durable actor, **turn-end persistence is also the turn-end collection**: the memory the actor goes on with is built from what was written, so nothing unreachable is left in it.

For the common case — a standard-library server loop waiting in its receive — the continuation is one frame and one state term.

After the commit the actor's memory is what decoding those bytes gives, so that an actor loaded from the store cannot be told from one that never left memory (contract 06 §4.4). A term the continuation reaches twice is written twice.

### 8.3 Commit protocol

One transaction of the store per event batch (in SQLite, one SQL transaction). It may hold the writes of several turns, one turn after another in the order in which they committed; it ends only where the shard is settled, so an exit and all that follows from it are in one transaction (contract 06 §6). For each turn:

1. Delete consumed mailbox rows.
2. Write the new continuation of the actor.
3. Insert local deliveries into receivers' mailbox rows (durable receivers).
4. Insert cross-shard messages into the outbox.
5. Insert or delete timers; insert pending host-call requests.
6. Apply spawns, exits, link, monitor and name changes.

An operation of the store that fails stops the shard: it runs no actor and takes no input, its memory is dropped with the open transaction, and the host activates it again from the store (contract 06 §9.1). An actor under which the store fails, where it reserved serials, runs no further: no handler of its sees the failure.

The shard ends the transaction when a shard slice leaves it settled, and when the host asks after an input it took between two slices. What the shard records of its run (actors that began and ended, slices) is a trace of its memory and is there at once, as is the trace a host turns on (`contracts/10-hardening.md` §5), which says what did not commit too and is for an operator alone: the records of the open transaction are not durable, and a host lets nothing that follows from them out before the transaction has ended. Of a shard that has stopped, only the records of committed transactions are left.

Only after the transaction is durable are outbox messages transmitted and host calls started. Durable Objects hold outgoing network messages until pending writes are confirmed (output gates), which supports this ordering. M6a found that the gate holds a call to another Durable Object as it holds a response (§18, fact 5): the adapter lets messages out after the commit without waiting for it to be durable, and an object that is lost before then takes them with it.

In a Durable Object the open transaction is kept in memory, and its writes are given to the database at the commit, in one event that does not wait between them (contract 06 §2.4). The platform has no transaction that stays open while other events are admitted: whatever an event wrote is committed as soon as it waits (§18, fact 11). The loss of the object's memory then loses exactly the open transaction. Of a row that is written and deleted within one transaction, as a message that arrives and is taken, only the delete reaches the database: the put is not written, and the delete is kept because the row may have been there before.

Rows are what a write is billed by, not bytes: a durable turn is four rows written as M5 writes them, whatever the actor holds, and two with the transaction kept in memory: the message is not put, and its delete finds no row and is not billed (`platform.md` §5.2). A commit that is waited for takes 2 to 3 ms, far more than a turn; many turns in one transaction (contract 06 §6.1) is what makes a shard fast, and cheap.

A continuation larger than the row limit is split into chunks of at most 1 MB. A continuation over `max_state_bytes` is refused: the turn is aborted and the actor exits with `system_limit` (contract 06 §4.5). **Later:** very large state goes to R2 under a content-hash key, written before the transaction that refers to it; and write only the changed subtrees, which immutability makes possible through content addressing.

### 8.4 Recovery

For one shard this is written (what concerns other shards, the outbox and host calls, is M7 and M8). **A recovery loads no actor that it does not need**, and reads nothing of one that has nothing to do: what an activation and a recovery read does not grow with the actors that wait. M6a showed why that is needed: a shard in a Durable Object recovers often (it is moved once after about 1.4 s of computing, dropped within 150 s without an event, replaced at every deploy) and is reset, not refused, when it holds too much (§18, facts 3, 4, 9 and 10), so a shard that had to hold all its durable actors at once while it recovered would never get past a recovery once they did not fit. Until M6 a recovery did load every stored actor (issue #121).

On activation the shard does the minimum, lazily (startup has a 1 s limit):

1. Read shard metadata and bump the shard **incarnation** number. A store whose format version the build does not read, that is another shard's, or whose rows of the shard itself are missing or cannot be read, is refused: no shard is activated and nothing is written (contract 06 §7.1, §9.2). The atom table is built from the stored atoms, and the shard goes on at the stored time.
2. Arm the alarm for the earliest timer.
3. For every volatile actor recorded as having links or monitors with other shards, put `DOWN` / exit with reason `shard_restart` into the outbox.
4. Re-send the outbox, with what step 3 added behind what was there (contract 08 §7.4); re-issue pending host calls (same idempotency keys).
5. Load actors on demand: when a message arrives or a timer fires.

The actors that have something to do when the shard is activated, a message that was stored or a time that has come, are found from the tables `mailbox` and `due` and join their run queues; each is loaded when its slice comes (contract 06 §7.3). An actor whose rows cannot be read exits when it is loaded, with `state_corrupt`, `undef` or `system_limit`, and not before: its `actor` row is set aside and the others are affected only as by any exit (contract 06 §9.3). A recovery does not look through the store for such rows, or for rows that disagree with each other. Until the recovery is finished no actor runs and no timeout fires, and an input is only stored (contract 06 §7.3).

Local volatile actors linked to durable ones: their links and monitors with durable actors are stored, and after activation, before any actor runs, each lost volatile actor is ended with `shard_restart` and the durable actors are told, in pieces like any exit (contract 06 §7.2). The order in which actors stood in their run queues is not stored: after a recovery those with something to do join in a fixed order (contract 06 §7.3).

### 8.5 Passivation

A durable actor that has waited longer than a threshold with nothing in its mailbox that it takes is dropped from memory; its rows are already current, but for what it has spent while waiting, which is written then. It is loaded again when it is needed: at the latest when a message arrives that its receive takes, or its timeout comes; a message it does not take can be stored without loading it (contract 06 §8.3). This is the virtual-actor pattern, and it is what lets a shard own far more actors than fit in 128 MB.

Volatile actors cannot be passivated. They are the right tier for short-lived workers, not for millions of idle entities.

When an actor is dropped and loaded is the host's policy; it cannot be observed (contract 06 §8).

As implemented in M5 (`ravm-core`, module `shard`): the policy is two numbers of the shard's configuration. An actor that has waited `passivate_after` milliseconds is dropped; and while more than `max_loaded` actors are in memory, the durable ones that have waited longest are, at most 64 in one call. Since M6 they are also while what the actors in memory hold is past seven eighths of the shard's budget (§7.6). Anything that is for an actor that is not in memory loads it first, the whole of it: a message, whether its receive takes it or not, a signal, a link or a monitor, its timeout. Of an actor that is not in memory the shard keeps nothing: that there is one, its timeout and its name are read from its rows when they are asked for (contract 06 §8.3), which is what lets a recovery leave it alone. Two limits follow, which a later change can lift without changing what an actor sees:

- `max_loaded` is what the shard drops actors down to, not a bound on what is in memory. Every actor in memory counts towards it, and only a durable one that waits can be dropped: when a great many are woken at one moment, by one time told to the shard, all of them are in memory until they have run. (Those that a recovery finds with something to do are not: each is loaded for its slice.) An actor is dropped while the shard is not settled too, so those that one exit tells need not be in memory together: one that was told and still waits is dropped before the next is loaded (contract 06 §8.1). One that takes the notice does not wait any more, and is in memory until its turn has committed; a turn is run and then written in two places in its run queue, so all that one exit wakes are in the middle of their turns at once. While a recovery is under way none waits and none is woken, and what is dropped then are the actors it loaded to tell them of a lost actor: their notices are in their mailbox rows (contract 06 §7.2, §7.3). And more may be in memory for a while than it says: one call drops 64 at most, and what loads an actor does so at once, before the next call drops another.
- A message that the receive does not take loads the actor all the same, where the contract would let it be stored without.

### 8.6 The tables

The store is an ordered key-value store with named tables: a key and a value are byte strings, and in SQLite each table is `(k BLOB PRIMARY KEY, v BLOB NOT NULL)`. The layouts are defined once, in the core, so that the same bytes are stored natively, under Wasmtime and in a Durable Object, and an adapter is a few operations. Keys and values, byte for byte, are in contract 06 §5.

| Table | Key | Content |
|---|---|---|
| `meta` | Name | Format version, shard index, incarnation, bounds of the serials, the shard's time, its count of stored messages and the number of its durable actors |
| `atom` | Text | The atoms the shard knows. Atoms are stored by text everywhere; their numbers are not kept |
| `actor` | Local id | Priority, `trap_exit`, until when it waits, and what an actor dropped from memory had spent while it waited |
| `state` | Actor, index | The continuation, in chunks of 1 MiB: turn number, the receive it stands in front of, module hashes, frames |
| `mailbox` | Actor, arrival | RTF message |
| `relation` | Actor, kind, peer | Links, monitors and the name of a durable actor |
| `volatile` | Actor, kind, peer | The links and monitors of a volatile actor with durable ones |
| `name` | Name | Actor |
| `due` | Time, actor | Nothing: the actor has something to do then |
| `quarantine` | Local id | An actor whose stored state could not be read |
| `outbox`, `inbox` | Peer, position; peer | Channels to other shards (M7): the records a shard holds for another, and the position up to which it applied another's (contract 08 §7) |
| `host_call`, `module` | — | Host calls and cached modules (M8). `host_call`, and a table `capability`, are `contracts/09-host-calls.md` §7 |
| `db_…` | — | The tables of programs (§8.7) |

### 8.7 The tables of programs, and storage engines

**Proposed.** The exact rules are in contract 06 §2.5 and §2.6. Nothing of this is built in M5; M5 only keeps it possible.

- **Tables of programs**, in two tiers like the actors' (§8.1). A **memory table** is kept in the shard's memory, outside every actor's memory: it is the shard's in-memory database, and it is empty after the shard's memory was lost, which on Cloudflare is after every eviction of an idle object. A **stored table** is a table of the store whose name begins with `db_`. Either is ordered by its keys and belongs to the shard: no actor's exit deletes it. A write is an effect of a turn and is applied with the turn's commit; a read sees what is committed and the turn's own writes. This is RAVM's form of ETS (§4.2), and because a table can be stored and is written with a turn there is no counterpart of DETS or Mnesia. A table is not kept in an actor's memory: terms are immutable (D2), a collection would walk all of it, and a durable actor's memory is written whole at every turn (§8.2).
- **Storage engines are programs.** A log-structured merge tree is written in RAVM on these tables: its memtable is a memory table, its log, its segments and its manifest are rows of stored tables, and making a flush or a compaction live is one turn, so it is atomic. A wide-column database, a queue or a stream is built on that engine, or directly on the tables. None of it is part of the VM.
- **Another engine under the store.** Separately, the core's own use of the store is kept to what any ordered engine gives cheaply, so that a native host can put something other than SQLite under it. On Cloudflare the engine stays the Durable Object's SQLite.

Stored actor state is not such a table, and is not what a supervisor's restart brings back: an actor's stored state ends with the actor, as a process's heap does on BEAM (contract 06 §3.1). It is for the loss of the shard's memory.

---

## 9. Scheduler

### 9.1 Three levels

| Level | Unit | Budget | On exhaustion |
|---|---|---|---|
| Actor slice | One actor | 2,000 reductions (31 to 65 µs in Wasm as measured in M2) | Actor back to its run queue |
| Shard slice | One pass of the scheduler | 150,000 reductions to start with: 2.3 to 4.9 ms of CPU in Wasm as measured in M2 (`calibration.md` §5), to be measured again in a Durable Object (M6) | Commit, yield to the event loop |
| Turn ceiling | One turn of one actor | `max_turn_reductions`, configurable, default 20,000,000 (contract 05 §2.7) | Actor crashes with `turn_limit` |

All three are counts. The reduction-to-CPU ratio was measured natively and in Wasm in M2 (`calibration.md`): about 9 to 16 ns per reduction natively and 16 to 33 ns in Wasm.

### 9.2 Run queues

- `max` — system actors only; always first.
- `high`, `normal` — user actors. `high` is preferred, with a fixed interleave so `normal` is never starved (BEAM's rule).
- `low` — **Defer.**

Round-robin within a queue.

The work an exit leads to (telling links and monitors, handling the signals) is the shard's and goes before all queues: no actor runs until it is done (`contracts/05-execution.md` §4.10).

### 9.3 Reduction costs

Measured in M2 (`calibration.md`): with these charges a reduction cost between 16 and 33 ns in Wasm on each of the eight workloads measured, a factor of about two. Work that no workload covers is listed in `calibration.md` §3.

| Operation | Cost in reductions |
|---|---|
| Any instruction | 1, plus what follows for its kind |
| Call | + words of the callee's frame ÷ 16 |
| Tail call, return | Nothing more |
| Removing a frame while an exception looks for its handler | 1 |
| Allocation by an instruction of class A | + words ÷ 16 |
| Comparison (`EQ` … `GE`, map keys) | 1 for each pair of terms compared; binaries 1 per 16 words |
| Copy of a constant (`CONST`) | 1 for each term, and 1 per 16 words of a large object |
| Walking a list (`LENGTH`, the first pass of `BINARY_FROM_LIST`, each of the two passes of `MAP_FROM_LIST`) | 1 per 16 cells |
| Writing a new map or binary (`MAP_PUT`, `MAP_REMOVE`, `MAKE_MAP`, `MAP_FROM_LIST`, `BINARY_CONCAT`, `BINARY_SLICE`, `BINARY_FROM_LIST`) | 1 per 4 words |
| `MAKE_MAP` and `MAP_FROM_LIST`, besides | 1 per 256 pairs to number them, then a merge sort: its comparisons, and 1 per 16 pairs moved when one run of a merge is used up |
| `MAP_TO_LIST` | 1 per 3 entries |
| `SWITCH_ATOM`, `SWITCH_INT` | + log₂(entries) ÷ 4 |
| Collection | 1 per 16 roots or words scanned, per 64 words of one object copied, per 256 words put back |
| `SPAWN` | 1 per 16 cells of the argument list walked to count it (at most 255; charged also when the walk ends in `badarg`), + the copy of each argument as for a constant, + words of the child's first frame ÷ 16, + 64 for the actor itself: its memory and its place in the shard, and taking them away when it ends, which is charged to nobody |
| RTF, encoding a term | 2 for each term (a term with sub-terms pays 1 when it is met and 1 after its last sub-term), + 1 per 32 bytes of an atom's name or a binary; a list besides 1 and 1 per 16 cells, to count it first |
| RTF, decoding a term | 2 for each term, + 1 per 32 bytes of an atom's name or a binary; 1 for each block of up to 64 words moved into a tuple, map, closure or binary, and for a tuple, map or closure 1 per 16 words besides; 1 for each list element; the comparisons of a map's keys; for an atom the table does not hold 24 when it is first read and 24 when it is added, and 1 per 16 places where such an atom stands in the term; when the table looks full for a new atom, 1 for each name others have added to the table since the decoder last looked, each name at most once, and the atom is then read again for another 2. In both directions each step that moves a block (the bytes of a binary, the count of a list, the places of new atoms) costs 1 besides, and a step is at most what is left of the slice, so the total grows a little with the number of cuts |
| `SEND` | The encoding of the message as RTF (above), + 10 for keeping it until the turn commits and placing it in a mailbox |
| `EXIT_SIGNAL` | The encoding of the reason as RTF (above), + 10 as for `SEND` |
| `SPAWN_LINK`, `SPAWN_MONITOR` | As `SPAWN`. The link or the monitor is made with the child at commit and is not charged apart. `SPAWN_MONITOR` makes sure of the room for its result once its operands are checked and before it copies anything, so that the copies are not paid for twice for lack of that room |
| `REBIND` | 1. The row of a durable actor that it writes at the commit is not charged apart |
| `REGISTER`, `UNREGISTER`, `WHEREIS` | 1: each is a few lookups in ordered maps at the instruction. `REGISTER` and `UNREGISTER` do the same again at commit, which is not charged apart; `WHEREIS` does nothing there |
| `LINK`, `UNLINK`, `MONITOR`, `DEMONITOR`, `SET_TRAP_EXIT` | 1. What they do at commit is not charged apart: each is a few steps in ordered sets of the two actors |
| An exit | Not charged to any actor: the one that exited is gone. If a link or a monitor is told, the reason is encoded once as RTF, at most `max_message_bytes`, and is in memory once, shared by the messages of all the actors that get it as a message. Each of them is given its own copy when it takes the message, in its own slice, and pays to decode it. Telling is the shard's work and is counted against the **shard slice**: **4** for each link or monitor of the exited actor that is dealt with (those it held as well as those held on it), and **12** for each signal handled, whether it becomes a message or ends an actor. An actor is linked once with each other actor, so its links are at most `max_actors` − 1; the monitors held on it are bounded only by those of the whole shard, since `max_monitors` limits what one actor holds, not what is held on one (`contracts/05-execution.md` §4.5). So the work is cut where a shard slice is spent and taken up in the next, and no actor runs until it is done (`contracts/05-execution.md` §4.10; `calibration.md` §8.4) |
| A record of another shard (contract 08 §6.2) | Not charged to any actor: it is the shard's work, counted against the **shard slice**. **12** for a record that is applied, + 1 per 32 bytes of the record, which stands for the decoding of its term: the document is decoded in one step, at most `max_message_bytes` of it, and what the decoder itself would count is not known to the shard. **1** for a record that is passed over because it was applied before. An exit that is told to an actor of another shard is the piece of an exit (4), + 1 per 32 bytes of the reason, which each record carries. The values are those of a signal handled (`calibration.md` §8.4) and are not measured yet: that comes with the simulation of several shards |
| `RECEIVE`, `RECEIVE_REF` | Setting, cancelling and firing a timeout are not charged apart. 1 when the instruction is reached, which ends the turn, and 1 when it goes on. In between, charged to the turn that begins: 1 per 16 messages of the mailbox looked at, and 1 for each step of the search; 10 for the message taken, and 1 per 16 messages moved when it is taken from the middle (those on the shorter side of it); the decoding of the message taken as RTF (above). A message that arrives while the actor waits and is not the one it waits for is looked at once, 1 per 16 of them charged when the actor next runs |
| The end of a durable actor's turn, and `SPAWN` of a durable child | The continuation is written and the actor's memory is built again from it (contract 06 §4.4), both charged to the actor, for a child to its spawner: 1 for each frame's module looked at and 1 for each module hash, written and again read; 2 for the head and 2 for each frame, written and again read; every slot and stack term encoded as RTF and decoded as RTF (above); and **96** for the continuation written: the rows the shard writes of the actor and removes, and the memory it builds anew. It is part of the turn and counts for its ceiling. The memory built is all live, so the actor's next collection begins when it has grown to twice that (and at least 4,096 words), as after a collection. Measured in M5 (`calibration.md` §11): with the 96 a reduction of a durable turn costs between 19 and 27 ns in Wasm. Loading an actor, dropping it from memory and recovery are charged to nobody (contract 06 §8.3), and the time the store takes is not in a reduction |
| `HOST_CALL` of an asynchronous function (contract 09 §4.2 to §4.6) | 4 for the call, as below; + 1 per 64 bytes that are held against a scope or looked at as a header (a URL or the path of a request to a Container, a key, the name of a sandbox or of a Container and the path of a file, the names and values of headers: at most 8,192, 1,024, 64 and 1,024 bytes, and 16 KiB), also when the call then raises; + the encoding of each argument after the capability as RTF (above), which can be cut short and taken up again; + 16 for the request: keeping it until its reply, its row if its actor is durable, and the reply placed in a mailbox, which is charged to nobody |
| `HOST_CALL` of an immediate function (contract 09 §4.1) | 4 for the call, charged before any check and so also when the call raises. `random.bytes`: + 1 per 64 bytes asked for, once the count is known to be one the function gives. `log.write`: + 1 per 64 bytes of the text, once it is known to be no longer than the function takes, before it is looked at as UTF-8. Both also when the call is then `denied`. The result is built in the actor's memory and not charged apart. `inspect.actor` and `inspect.shard` (contract 10 §4) are charged the 4 and no more: the shard answers them, and reading an actor from the store for one is charged to nobody (contract 06 §8.3) |

The charges are constants of the implementation, not of the module format: a module does not depend on them. Changing one changes where an actor's slices end, and so the order in which actors run, and it can move a turn that was close to `max_turn_reductions` across that limit (contract 05). A shard therefore keeps one set of charges for as long as its recorded history has to replay identically.

### 9.4 Resumable built-ins

Any built-in whose cost depends on input size (binary concat, map operations on large maps, term comparison of deep terms, RTF, collection) must be able to stop when the budget runs out and continue in the next slice. The built-in stores its progress in the actor's frame. This is BEAM's trapping, and it is a rule from the first built-in written: retrofitting it is expensive.

### 9.5 The pump

A Durable Object runs only when an event arrives. The shard needs something to keep it running while actors are runnable:

- **Within an event:** after a shard slice, commit if the shard is settled (contract 06 §6.1), then yield to the JS event loop and continue. Incoming events are admitted during the yield. The yield is `scheduler.wait(0)`: about 16 µs, and ten times that after a write, which is committed there (§18, fact 3). Awaiting a promise, the storage or `sync()` admits nothing. The CPU limit counts what one event computes, and a yield does not begin a new count: an event that has run for long ends, and the alarm goes on. How long is counted in slices: the clock of an event hardly moves while it computes (`platform.md` §13.2).
- **Across events and evictions:** if runnable durable work remains after a commit, or when an event ends, an alarm is armed for "now", before anybody is told of the commit: an object can end right after an answer leaves it. Alarms are retried by the platform, and an alarm that finds the shard out of memory activates it, so durable work cannot be stranded (`platform.md` §14).
- **Idle:** no runnable actors — the alarm is armed for the earliest timer, or cleared. The DO can then be evicted, and billing stops.

### 9.6 Timers

Receive timeouts (the only timers in v1; there is no separate timer effect) are entries in memory, kept in the order in which they expire, and mirrored in the `due` table for durable actors (contract 06 §5.7). As implemented in M3 they are an ordered set of (time, actor): setting and cancelling one is logarithmic in their number, and the earliest is read directly, which is what the alarm needs. A timer wheel makes setting and cancelling constant and finding the earliest harder; whether it is worth that is decided by the measurements of M3 and M6.

The shard has no clock. Its time is the time it was last told, in milliseconds, by an input event (§9.7); that time never goes back. A timeout is set when an actor that found nothing to take begins to wait, for the time at which the commit before was complete plus its length, and is removed when a message the actor takes arrives or the actor exits. When the shard is told a time, the timeouts up to that time fire, in the order of their times and, for one time, of their actors' PIDs; each actor becomes runnable at the target of its receive. A timeout that has expired while its actor still searched its mailbox fires when the search ends with nothing. The host tells the shard the time before it gives it other events or lets it run, since a timeout is measured from the time the shard knows. The shard reports the earliest time, which the host turns into an alarm (M6). The single alarm always points at the earliest durable entry. Timer resolution is what alarms deliver: milliseconds, and about 10 ms at the least (§18, fact 4). A shorter timeout of a shard that is in memory is met by the shard's own run, not by an alarm. An alarm outlives the object's memory: it is what brings back a shard that has timers and nothing else to do. Volatile timers die with the shard. In a Durable Object a timeout of up to 15 ms is waited for by the pump, and one of a shard that is in memory fired within 2 ms of its time in the runs that measured it, which is a measurement and not a bound; one that brings a shard back from out of memory waits for its next life, which began some 0.3 s after the last ended where that was measured, and is on time from 0.5 s (`platform.md` §14).

### 9.7 Determinism

Within one shard, execution is a function of: the stored state, the ordered sequence of incoming events, and the results of host calls. There is no clock, no thread interleaving and no float non-determinism. Therefore:

- The same event log produces the same commits natively and in Wasm. This is the main test oracle (§15, M3).
- The shard's configuration is part of what the log is replayed against. Other slices give another schedule, as valid as the first: where an actor's slice ends decides which actor runs next, and where a turn is cut changes a little what it is charged (§9.3). What does not depend on the slices is the result of a program that depends neither on the order in which its actors run nor on where the events from outside fall in its execution, as long as it stays inside its limits under both configurations: a turn close to its ceiling can be over it with one cut and under it with another, and a message that comes after a time has passed finds an actor waiting with one cut and not yet at its receive with another.
- A production incident can be reproduced by replaying a recorded event log locally.

Time and randomness are host calls whose results are part of that input. The time by which timeouts expire (§9.6) is an incoming event like a message: the shard is told it, in order with the other events.

---

## 10. Distribution

### 10.1 PIDs

A PID holds a shard index and a serial number taken from a per-shard counter that never repeats, including across restarts (`contracts/01-terms.md` §1.3). Serials are issued only below a bound that a committed transaction of the store holds, a block of 4,096 at a time, and an activation goes on from the stored bound (contract 06 §6.3). The next block is reserved ahead when fewer than half are left; when none is left, the shard ends a transaction where the serial is needed and the actor goes on with the same result. A spawn from outside that needs a Pid when none is reserved and the shard is not settled is refused with `system_limit`. A PID is therefore never reused: after a restart, the PID of a lost volatile actor names nothing, a message to it is dropped, and a monitor on it answers `noproc`. Durable PIDs keep naming the same actor.

### 10.2 Shard channels

Between each ordered pair of shards there is a logical channel with a sequence number.

| Step | Sender shard | Receiver shard |
|---|---|---|
| 1 | Commit turn, including outbox rows | |
| 2 | Send batch over DO RPC | |
| 3 | | Apply each message above the stored mark and advance the mark to it, in one transaction with what the message does |
| 4 | | Acknowledge |
| 5 | Delete acknowledged outbox rows | |

Result: at-least-once transmission, exactly-once application, and per-pair ordering — the same guarantee BEAM gives between two processes. No dedup table that grows; one number per peer shard.

Volatile senders use the same channel but their outbox rows live only in memory.

The exact rules are `contracts/08-shard-channels.md`: the records and the batch, byte for byte, what each end stores, and what a host carries. What it decided beyond this section: the sequence number is a position, the incarnation of the sender and a number, so nothing is reserved for it; a batch always begins with the oldest record its sender holds, so the receiver looks for no gap; one batch of a channel is under way at a time, and it is applied record by record, so it need not be one transaction; of a volatile sender only its messages and exit signals are in memory only, and they are always the end of their channel, so what is lost with a shard's memory is a tail; and an unlink between two shards is answered, so that a link is never held by one side only.

As implemented in M7 (`ravm-core`, modules `channel` and `shard`): messages, and links, monitors, exit signals and exits (§10.4). A shard holds the records for another shard and gives them as a batch, stores those of durable actors in `outbox`, drops what the other has answered for, and applies a batch record by record under the mark of its sender in `inbox`, no message twice and all in the order they were sent, also when a batch is lost, comes twice or late and when either shard is lost at any write. What has a row in `outbox` arrives whatever is lost: what a durable actor sent, and what a volatile actor sent before it to the same shard. What a volatile actor sent and has no row is lost with the memory of its shard, if it had not arrived. A link, a monitor or an exit signal with an actor of another shard is a record when the turn commits, an exit is told to actors of other shards in the pieces it is told in to those of its own, and a shard that lost its volatile actors tells the actors of other shards that were linked with them or monitored them, from the rows it keeps of those relations, once, wherever it is lost meanwhile. The library's supervisor may have a child in another shard: it learns that such a child has ended from a monitor, one way there and back later than of a child of its own shard (`library-conventions.md` §5.3). A channel has its limits (§10.5): a turn whose messages or exit signals would take one past them is aborted with `outbox_full`, and what a channel holds is counted with the memory of its shard. The calls of the boundary that carry a batch are there (contract 08 §10; `ravm-cf`), and the module in Wasmtime runs several shards with them as the runtime does without Wasm (§12.4). A Durable Object carries its channels (`cloudflare/runtime/`, `platform.md` §23): after a commit it gives each channel's batch to the object of its shard through one stub, the answer comes back as the result of the call, and the alarm brings back an object that ended with records to send. A recovery reads all the rows of `outbox` at its end, not those of a channel when a batch of it is asked for (contract 08 §7.4): so a shard holds in memory what its channels hold, at most 8 MiB for each shard it sends to and what links, monitors and exits add.

A shard keeps one stub for each shard it sends to and sends every batch of that channel through it, for as long as the stub holds; a stub that broke is replaced by one new stub. In the experiments of M6a, calls through one stub arrived in the order they were made, and calls through several stubs of one object in any order (`platform.md` §7.2; this is fact 6 of §18, which is written back with the other facts). The order of a channel does not rest on this: the sequence numbers give it, whatever arrives when. The one stub keeps batches from arriving out of order, which would cost a batch that is sent again, and it spares the first call through a new stub, which is slow. A stub is held in memory only and nothing is billed for it: it does not keep the shard it leads to in memory, and still leads to it after that shard was dropped and built again (measured, `platform.md` §7.2). A shard may drop the stub of a channel that has nothing to send.

### 10.3 Routing

- Shard id is derived from the PID, and the DO is addressed by name. No directory lookup on the message path.
- Inside a namespace every registration of a name belongs to one shard: an actor registers and finds names in its own shard's registry only, and an Atom never addresses an actor in another shard (`contracts/05-execution.md` §3.6, §6). The same name can therefore be registered in two shards, by two actors that do not see each other; nothing makes a name unique in a namespace. What follows is for a name that arrives **from outside**, in a request to the gateway, which has to choose the shard whose registry it asks.
- **Decided (M7, issue #151): a shard has its own names, and a name from outside is asked of one shard.** A name is not unique in a namespace and no shard looks a name up in another: that would put a lookup, and a question of who holds a name while two shards disagree, on the path of every registration. What is unique is the shard that is asked for a name from outside, which the next points give. So a name is found from outside exactly when the actor registered it in the shard of the name's slot, which an actor started under that name through the gateway does (§10.7).
- That shard comes from the name in two steps. The name hashes to one of a fixed number of **slots** (4,096), the same for the whole life of a namespace; a **slot table** of the namespace says which shard holds each slot. The hash is never taken modulo the number of shards: that would send nearly every name to another shard when the number changes (§10.6).
- The slot table is small, has a version, and is cached by the gateway. It is read for names only. A PID never needs it, so the first rule stands. A shard holds no table: it is never asked which shard a name belongs to, only whether it has the name. The table is in the registry (below) and is given to a namespace when it is deployed; a later table gives slots to another shard without a deploy of the code, and is safe only for slots whose names no actor holds, since the actors of a slot do not move with it (§10.6).
- A request from outside is sent to the shard that holds the slot of its name, and to no other. So an actor is found from outside under a name only if it is registered in that shard; a registration of the same name in another shard is not found. Nothing checks it: an actor may register any name in its own shard, and one that registers a name whose slot is on another shard is not found from outside under it (`platform.md` §25). A named root actor is in the right shard when it is started through the gateway under that name. An instruction that registers or finds a name across shards does not exist, and none is planned: an actor reaches an actor of another shard by a Pid it was sent.
- D1 holds only administrative data: namespaces, shard counts, slot tables, module registry, deployments.

As built (`cloudflare/runtime/migrations/`, `src/registry.ts`; `platform.md` §24): a database of the Worker, bound by its name, holds the namespace, its shards (the number, the name of the object and the parameters, which a shard keeps for its life), the slot table as ranges of slots under a version, the module files that were kept and where they are in R2, the releases as lists of modules, and each time a deployment was written. The bootstrap of a release writes it from `deployment.json` and opens the shards from what the registry then has; beside it a shard writes what it says of its fill, a row of its own, which the gateway places by (§10.6). The gateway reads the slot table from a copy in the memory of its isolate, which it holds against the version in D1 when the copy is older than 30 seconds: so a new table is used everywhere within that time while the database answers, and is not told to anyone; an isolate the database does not answer goes on with the table it has. A shard reads no slot table, and is told by the bootstrap which object is which shard (contract 08 §11.1). Nothing between two actors reads D1.

### 10.4 Remote links and monitors

A remote monitor writes a row in the target shard's store (a durable fact, even for a volatile target: in `relation` for a durable target and in `volatile` for a volatile one, contract 08 §7.3). When the target exits, or is lost in a shard restart, `DOWN` travels over the shard channel. There is no `nodedown` and no heartbeat. A watcher that needs a deadline uses a receive timeout.

This is stronger than BEAM in one respect: a `DOWN` is never lost to a network partition, only delayed.

What a link and a monitor with an actor of another shard do at each end, record by record, is `contracts/08-shard-channels.md` §4.

**A shard that is not reached** (decided with M7, issue #169; `contracts/05-execution.md` §4.11). All of the above holds while the other shard comes back, however late.

- *A shard never concludes that another is gone*, and no time does. While a shard is not reached, the records for it stay where they are and are sent again, for as long as it takes; an actor that waits for an actor there waits, and one that needs a deadline has a receive timeout.
- *A monitor or a link that has not arrived when its target ends is answered `noproc`.* It is a record in the outbox, and the target's shard does not know of it: when it arrives it finds no actor, and is answered as one on an actor that never was (contract 08 §4.2), whether the target ended by itself or was lost with its shard's memory. The watcher is told once, and later than it would be in one shard; one that has removed its monitor or its link meanwhile is told nothing, as in one shard.
- *A channel that fills ends those that send into it.* At `max_outbox_messages` or `max_outbox_bytes` a turn that sends a message or an exit signal into the channel is aborted, and its actor exits with `outbox_full` (§10.5): after a long disruption every actor that kept sending to the shard has ended, and its supervisor decides what then. That is what is wanted: the other choices are to hold what is sent without bound, or to drop it silently, and either hides the disruption from the actor that could act on it. The records of links and monitors, and what an exit tells, are never refused, so no signal is lost to a full channel. The limits are confirmed (contract 08 §8).
- *A request from outside has the deadline its function has.* A request actor that asks an actor of a shard that is not reached waits as any actor does. A function that has a receive timeout ends with what it then says (`timeout`, by the convention of the library), and the gateway answers with that; one that has none waits for as long as the other shard is not reached, and its client with it. The gateway has no deadline of its own beside it, so a function that is asked from outside is written with a timeout. A request to a shard whose own object does not answer is `500`, or `503` for one that is not open (§10.7).
- *A disruption is seen from outside.* The host of a shard says for each other shard that its last call did not reach since when that is, as far as its memory goes back, and how many calls failed (`watch` of the object, `platform.md` §23), and logs a call that failed. How many records a shard holds for another is not said yet (issue #203). The shard says which shards it holds records for (`ravm_channels`, contract 07 §3.8) and how many messages it dropped.
- *A shard that never comes back is declared gone by an operator, and by nobody else.* Decided, not built (issue #203). Until an operator has said so in the registry, such a shard is one that is not reached. From then on, in every other shard: a link with one of its actors gives the exit signal `shard_gone` and a monitor on one `'DOWN'` with that reason, once; the records held for it are dropped; a message to it is dropped silently, as one to an actor that does not exist; and a `LINK` or a `MONITOR` on one of its actors is answered with `shard_gone`. It is for good: its number is given to no other shard, and what it sends after is refused. Why an operator: only somebody outside the shards can know that an object was deleted or that its store cannot be read (contract 06 §9.1), and a shard that guessed it of another that then came back would have told its actors something that is not true, which nothing could take back.

### 10.5 Backpressure

- Mailboxes have a byte and count limit. A send to a full local mailbox fails the sender's turn at commit: the turn is aborted and the sender exits with `mailbox_full` (D10). Suspending the sender, as BEAM does for busy ports, may be added later.
- Outbox depth per peer shard is limited, in records and in bytes (`max_outbox_messages`, `max_outbox_bytes`; contract 08 §8); a turn whose sends would exceed it is aborted in the same way, with `outbox_full`. A link, a monitor and what an exit tells are never refused, as an exit signal is not by a mailbox. The records a channel holds in memory only count for the shard's budget (§7.6).
- A message from another shard that arrives at a full mailbox is dropped and counted; its sender's turn committed earlier and cannot be failed. Exit signals, monitor messages and host replies are never refused.
- A shard whose budget is full refuses spawns, messages and requests from outside with `system_limit`, and a `SEND` or a `SPAWN` that would pass it raises `system_limit` (§7.6).
- The gateway Worker refuses external requests when the shard reports overload. What a shard says of its load, when it is overloaded and what is then refused and what never is, is fixed in `contracts/10-hardening.md` §3. As implemented in M9 (`ravm-core`: `Shard::busy`; `ravm_busy` of the boundary; `cloudflare/runtime`: `#strained` of `shard.ts`, `overloaded` of `gateway.ts`): a shard says how many of its actors are runnable and since when the one that waited longest has had no slice; its host takes it as overloaded when that is more than two seconds, or when sixteen or more have been runnable for half a second, and then refuses a start, a send and a request of the gateway with `503` `overloaded` before anything is given to the shard. It says so with every answer, and the gateway goes by that for a second without asking. A placement goes to another shard. What other shards send, the results of host calls, timeouts, the door of the operator and `{upgrade, Release}` are taken as ever. No state of it is stored. What was measured is `platform.md` §38.

### 10.6 Growing a namespace

A shard is one thread and one SQLite database, with at most the memory of one isolate, 128 MB, which it may have to share with other Durable Objects of its class (§3). M6a found that objects of one class mostly have an isolate each, that some share one, and that it cannot be chosen (§18, fact 12). So a namespace grows by having more shards, and by where new actors are started among them. This was decided with distribution (M7, issue #189); what was built of it is `platform.md` §26, and what was left is issue #201.

- **Shards can be added.** A new shard is a new index and a new Durable Object name. A PID or a Reference holds the index of the shard that made it (`contracts/01-terms.md` §1.3), so every existing one still names what it named, and is routed as before.
- **A running actor is not moved.** A PID names one shard for the actor's whole life. BEAM does not move a process between nodes either: a cluster grows by starting processes elsewhere and by finding them through names.
- **Growth is by placement.** A namespace grows by where new actors are started, never by moving the ones that run; the rule is the next points. A slot (§10.3) may be given to another shard, so that the names in it are served there, but the actors that hold those names stay where they are (below).
- **Decided: a full shard overflows at placement, not at spawn.** Placement is for a **root actor**, the first actor of a group such as a session, a room or a job of the namespace's one tenant (D11), which is started from outside through the gateway. A root actor without a name is started on a shard that has room (`POST /gateway/start`, §10.7). A root actor that is to be found under a name goes to the shard that holds the slot of that name (§10.3), whatever room that shard has. When no shard has room the start is refused (`503` `no_room`): a shard is added by the deployment, not by the gateway (below).
- **Decided: the fill of a shard is the greatest of three shares**, in thousandths: its actors of `max_actors`, what spawning is held against of `shard_bytes` (§7.6), and what its object stores of the 10 GB an object may store. It rests on what M6 measured (`platform.md` §22): the count of the actors, the budget and the bytes stored are what a shard runs out of. 500,001 waiting actors that hold nothing were 46.6 MiB, 98 bytes each, so for such actors storage is far off; but an actor may store up to `max_state_bytes`, and 16,384 actors of 600 KB each are the 10 GB, and a store that is full stops the shard (contract 06 §9.1), so the third share is counted. The shard gives the first two and their caps with `ravm_status` (contract 07 §3.5), and the object reads the size of its database. What a shard does, the reductions it uses of its slices and what waits in its mailboxes, is not in the fill: a report is seconds old and load changes faster, and nothing was measured that says from which load a shard should take no new group (issue #201).
- **Decided: a shard takes no new root actor without a name from three quarters on** (a fill of 750). The quarter above is for the groups the shard has, which spawn where they are and cannot go elsewhere. Nothing measured gives the number: it is a first mark, as the mark of §7.6 is, and a parameter of the host and not of a shard. The shard holds a placement against it itself, so the mark is kept whatever the gateway knew.
- **Decided: shards are filled before they are added.** This follows what BEAM does among the schedulers of one node, as far as it carries over. BEAM gives every scheduler its own run queue, starts a process in the queue of its parent, and by default compacts the load: it keeps as few schedulers as it can fully at work and wakes another only when those cannot keep up. At intervals it looks at all run queues and sets limits and paths for moving processes, which hold until the next time; a scheduler without work takes some from another. Moving costs BEAM almost nothing, since all schedulers share one memory. A shard shares nothing, and an actor is not moved (above), so only the part that decides where work begins carries over:
  - *Fill before adding.* A new root actor without a name goes to the fullest shard that still has room, not to the emptiest. A shard with nothing to do goes idle and may be evicted, and is not billed for running while it sleeps (§4.4), so few full shards are better than many that are half full.
  - *The fill is a report, not a question.* A shard says its fill to the registry (§10.3) when it has changed by a twentieth since it last said it, and at once when it reaches the mark; it says nothing at intervals, so a shard that sleeps is not woken to say what has not changed. The gateway places from a copy of what the shards said, which it reads again after 10 seconds, and asks no shard at the time of a placement. A report is therefore old: the shard that is asked refuses when it is at its mark by then, and the gateway asks the next. Only when no shard has room by what was said are those that said they are full asked themselves, the least full first: a shard whose volatile actors were lost with its memory has not said so yet.
  - *No stealing, and no moving as a matter of course.* A shard that stays overloaded is relieved by the groups that are started elsewhere from then on, and by its own groups ending. Moving a whole group is a separate operation with a price of its own (below), not a way to balance.
- **What M6a found of a shard's room** (§18, facts 1, 9 and 12) changed neither decision. The part of the cap that is memory is what the shard itself holds against the budget of §7.6: what its isolate holds in all cannot be read, and the shard can neither count on an isolate of its own nor ask for one. The part that is storage is far off: 10 GB for an object, in rows of up to 8 MiB. M6 measured what a shard holds (`platform.md` §22): the count of its actors, the budget and the bytes it stores are its room.
- **Decided: a root actor without a name is reached by its address.** A request from outside is routed by a name and its slot, and a name is an atom the shard knows (`contracts/02-rtf.md` §5), so a group that is one of many has no name to be found by. The gateway answers a placement with the **address** of the actor, the number of its shard and the serial of its Pid, `SHARD.SERIAL`, and takes it where it takes a name (§10.7): a message goes to that actor, and a request actor is about it, with its Pid as the first argument (`ravm_spawn`, contract 07 §3.4). No term from outside holds a Pid still (`contracts/02-rtf.md` §5): the Pid is made by the shard, of an actor it has. A serial never repeats (`contracts/01-terms.md` §1.3), so an address names one actor for good, and one whose actor has ended is answered `no_actor`. An address is not a secret beyond the gateway's own: who may ask the gateway may ask any actor of the namespace, as with a name. A shard that was added holds no slot and needs none for this.
- **Decided: a shard is added by the deployment.** A new shard is a line of `deployment.json` and a bootstrap, which writes it to the registry, gives it its modules, opens it and tells every shard which object is which (§10.7); the gateway sees it within 10 seconds, with the fill of a shard that said nothing, which is none. A namespace has at most 1,024 shards, the bound the registry is written with. The gateway adds none by itself: opening a shard is what the gateway does not do (§10.7), and to do it once for a namespace while requests go on is a design of its own (issue #201).
- **Decided in outline, not built: an actor started on another shard from inside a group.** It is not `SPAWN`, which gives its Pid at once. It is a request of its own that names no shard: the host of the asker's shard places it by the rule above, it is carried as a record of the channel (contract 08) with its arguments under the rules for leaving a shard (`contracts/02-rtf.md` §5.1), and it is answered by a message with the Pid, or with why not. Until it is built (issue #201) a group that needs more than a shard is started as several root actors, which are sent each other's Pids.
- **Decided: a slot that is given to another shard leaves its actors behind.** The slot table may change without a deploy of the code (§10.3), and the names of a moved slot are asked of the new shard from then on; the actors that held them stay in the old shard with their Pids, their state and their mailboxes, alive and not found from outside. So the name is asked of one shard, and a table is changed only for slots whose names nobody holds; while a new table spreads to the gateway's copies, 30 seconds at most (§10.3), a name of a moved slot may still be started in either shard (the bootstrap refuses one that moves a slot unless it is asked to, `platform.md` §25). Moving the actors of a slot is moving a group, which v0.x does not do (issue #168).
- **A spawn stays where it is.** `SPAWN` creates the child in the spawner's shard and raises `system_limit` when that shard is at its cap (`contracts/05-execution.md`, C8 and §5.2). So a spawn still gives its PID at once, its arguments stay inside the shard and may hold capabilities, and the actors of one group share a shard and send to each other at the cost of a local message. The price is that one group cannot grow beyond the cap of one shard, and that the groups of a shard share its one registry of names (§10.3): a name a group registers must be one that no other group of the namespace uses, for example by holding the group's identity.

**Left for later (issue #201):** an actor started on another shard from inside a group, shards added without a deploy, what a shard does in its fill, and a shard that lost its volatile actors and has not said so. Where a shard is, and moving a group of actors, is issue #168.


### 10.7 The way in from outside (the gateway)

The gateway is the Worker in front of the shards (`cloudflare/runtime/src/gateway.ts`): what a request from outside reaches, and nothing else reaches a shard. It is one namespace, whose shards send to each other (§10.2).

**Routing.** A request names an actor by its registered name, and the name chooses the shard: the first twelve bits of the SHA-256 of the name pick one of 4,096 slots (§10.3), and a slot table of the namespace says which shard holds each. The table is in the registry, written from `cloudflare/runtime/deployment.json` by the bootstrap; there it gives the first half of the slots to the first shard and the second half to the second. An answer says which object was asked (`Ravm-Shard`).

**Opening.** The gateway opens no shard. A deployment gives its shards their modules and opens them once, before it takes requests: `cloudflare/runtime/deployment.json` names the shards, their parameters (contract 07 §3.2) and the modules, and `npm run bootstrap` does it, as a step of every release (`engineering_setup.md` §7). A request to a shard that was not opened is `503` `not_open`. A shard keeps the number and the parameters of its first opening, and the modules it was given: a bootstrap after that adds the modules it does not have, and changes nothing else.

**The requests.** Each is `POST /gateway/NAME/ACTION` with a JSON object as its body (contract 02 §10 for the terms in it). A body is at most 1 MiB.

| Action | Body | What the shard does | Answer |
|---|---|---|---|
| `start` | `{"entry", "args"?: [terms]}`, or `{"module", "function", "args"?: [terms], "durable"?: true\|false}` | spawns the function from outside, at normal priority: that of the entry, with a map of the capabilities the entry grants as its first argument and as a durable actor if the entry says so (`contracts/09-host-calls.md` §2.6), or the one that is named, with nothing granted, as a durable actor if `durable` is true (contract 07 §3.3). The actor registers the name itself | `200` `{"pid": "serial"}`, and through an entry `"left_out": n`, how many of its resources were not granted |
| `send` | `{"message": term}` | finds the actor that holds the name, and sends it the message (contract 07 §3.3). The answer comes when the turn that holds the message is committed | `200` `{"sent": true}`, or `404` `no_actor` when no actor holds the name |
| `request` | `{"entry", "args"?: [terms]}`, or `{"module", "function", "args"?: [terms]}` | spawns a request actor of the function on the shard of the name, and waits until it has ended; through an entry the map of its capabilities comes before `args`, and the actor is never durable. The function finds the actor it asks, by name, in the same shard | `200` `{"how": n, "reason": term or null}`: how the actor ended (contract 07 §3.6), and its reason |
| `start` without a name, `POST /gateway/start` | as `start` | spawns the function on the fullest shard that has room (§10.6). The actor registers no name | `200` `{"pid": "serial", "shard": number, "address": "SHARD.SERIAL"}`, or `503` `no_room` when none of the shards that were asked, eight at most, has room. A request that is sent again after a failure may start a second actor: a placement has nothing that says it is the same as one before |
| `send` and `request` to an address, `POST /gateway/SHARD.SERIAL/ACTION` | as `send` and `request` | the same for the actor of that address (§10.6), with no name looked up. The function of a `request` is given the Pid of that actor as its first argument, before the map of an entry and `args` | as `send` and `request`, or `404` `no_actor` when that actor has ended or never was, `404` `no_shard` when the namespace has no such shard |
| `inspect`, of a name or an address, and `POST /gateway/inspect` | nothing, and for a shard `{"shard": number}` | says what the actor, or the shard, is (contract 10 §4.5): counts, sizes and states, and nothing an actor holds. Nothing is spawned, and an actor that is in the store only is read for it | `200` and a JSON object with the keys of contract 10 §4.2 or §4.3; `404` `no_actor`, `404` `no_shard`; `403` for a key without the right `inspect`; `503` `recovering` |

A message, or the arguments of a request or a start, that holds a Pid, a reference, a capability or a closure is refused, as is a request with a field it does not have: `400` `bad_term`. A float and a map are terms of a request (contract 02 §10): a map's pairs in any order, which the gateway puts in the order of terms. A term of more than 1 MiB is `413`. An answer is given in the JSON form whatever it holds (contract 02 §10).

**Quotas.** A request that is over a quota of its key or of the namespace is refused before a shard is asked, with `429` and the body `{"error": "quota", "quota": NAME, "of": "key" or "namespace"}`, and `Retry-After` when waiting helps; when the counter of the quotas is not reached, with `503`, `no_quota` and `Retry-After: 1` (`contracts/10-hardening.md` §2.4). This is apart from `overloaded` below, which is a shard's.

**Refusals.** The shard's answer of a refusal (contract 07 §3.7) is given as:

| Refusal | Status | Body |
|---|---|---|
| `system_limit`: the shard is at its budget (§7.6), or the overload of §10.5 | `503`, with `Retry-After: 1` | `overloaded` |
| `mailbox_full` | `503`, with `Retry-After: 1` | `mailbox_full` |
| `stopped`, `bad_state`: the shard is not open | `503` | `stopped` or `not_open` |
| `undef`: no such module or function | `404` | `undef` |
| `noproc`, or no actor holds the name | `404` | `noproc` or `no_actor` |
| `bad_input`, `bad_term` | `400` | `bad_input` or `bad_term` |

**Order.** Requests in a row, each awaited before the next, are answered in their order: each one is committed before its answer leaves (§8.3). Requests that are sent at once are delivered in the order the shard takes them, and that order is not promised beyond it.

**Who may call.** Whoever has a key of the deployment, whose secret is the bearer token of the request (`Authorization: Bearer`). A key has the entries it may start through, the prefixes of the names it may reach with the entries it may ask them through, and the entries it may ask an address through (`contracts/09-host-calls.md` §8): a request without a key is `401`, and one beyond its key `403`, before a shard is asked. A body that names a module and a function, and not an entry, is for the key that may do everything, which is the token of the deployment: the door, the registry and the modules are that key's alone. The keys are written by it (`POST /keys`, with the SHA-256 of a secret and never the secret), and the entries and the resources they grant are in `cloudflare/runtime/deployment.json`, which the bootstrap writes to the registry.

Nothing of a request or an answer is in the repository: the token and the secrets of the keys are the deployment's, and the registry has their digests.

---

## 11. Code loading

- A module is immutable and identified by the SHA-256 hash of its bytes (`contracts/03-module-format.md` §3). Stored in R2, cached in the shard's SQLite and memory.
- A **release** maps module names to hashes. Releases are registered in D1.
- An actor is bound to one release. `CALL_EXT` resolves names through that release.
- **Upgrade** happens only at a turn boundary: the actor's binding is switched and, if its server has a `code_change` function, it is run on the state term as the first thing in the new release. A `code_change` that fails before its turn is committed leaves the actor on the old release.
- An actor waiting deep inside nested calls (not in a standard server loop) stays on its old release until it returns to a boundary. Old modules are kept while any actor refers to them.

This gives BEAM's hot code loading without its hardest edge: there is never a forced kill of processes running old code.

As implemented in M8 (issue #214), before upgrades: a shard holds modules by their identities, so two of one name at once, and a release is declared to it as a number from 1 and the identities of its modules (contract 07 §3.1); the modules of the standard library are of every release. The release 0 is the **base release**: the modules a shard was loaded with by name, as since M6. An actor is bound to a release when it is made, a child to that of its spawner and a root actor to the release of the greatest number its shard was declared, and stays on it: its `CALL_EXT` and its spawns find a name there and nowhere else. The binding of a durable actor is in its row (contract 06 §5.3), so every life has each actor on its own; the releases are not stored in the shard, and its host declares them again at every activation, as it loads the modules. What is unloaded, and a shard that follows a release by itself, came with issue #216, below. In the registry a release is a number of the namespace and the identities of its modules (the tables of M7, `release_modules`); `POST /releases` registers the modules a caller names, each kept in R2 before, as the next release if the runtime takes them as one, and `POST /shard/NAME/release` gives a shard a release of the registry: its Durable Object reads the modules from R2, holds them, declares the release, and keeps both with what the shard is activated with (`platform.md` §34). The release of the deployment was given to the shards by name then, as the base release of each of them (until issue #216, below).

As implemented in M8 (issue #215), the upgrade: an actor goes to another release by an instruction of its own, `REBIND` (contract 05 §10.1), so at a place its program chose, and it is asked to by a message, `{upgrade, Release}`, which its host or any actor sends it. The message is in its mailbox like any other: what came before it is handled in the release the actor was of and what came after it in the one it went to, each once, and a shard that is lost in the turn of the upgrade finds the message again and the actor where it was. So the turn boundary of an upgrade is a receive that takes the oldest message: an actor that waits for a reply deep in nested calls takes it by its reference, leaves the upgrade in its mailbox, and goes there when it is back in its loop. The loop of a `server` does it (`docs/ravm/library-conventions.md` §5.5): it goes to the release and calls the `code_change` of its record, if it has one, with the release it came from and the state, as the first thing the actor does in the new release, and what that gives is the server from then on; if `code_change` fails, the actor is of the release it was of, with the state and the record it had (one that took a message before it failed has committed the release: the server keeps its state and its record, in the new release). No actor is ended for running old code: its frames and its closures name their modules by identity (contract 02 §5.2) and run on, and what changes with the release is what a name means to `CALL_EXT` and to a spawn. An actor goes to a release its shard was declared and to none below the one it last committed, so nothing a stray message says takes it back; a supervisor that went to a release starts its children there. Asking every actor of a shard, and knowing when none is left in a release, is issue #216.

As implemented in M8 (issue #216), a namespace that follows a release: the modules of a deployment are its release, which the registry has under a number (`namespaces.release`), and the bootstrap gives every shard that release in place of modules by name; modules other than those before are the next release. A shard that is open comes to the release of the deployment by itself: the gateway says the number with every request, read with the slot table, and a shard says its own with every batch it sends another, and a shard that is of a lesser one reads the modules of the release from the registry and those it does not hold from R2, holds them and declares it, before it does what was asked (`platform.md` §35). It keeps both as before, so its next life has them, and one that is ended in the middle comes to the release with the next request. A shard that cannot come to it goes on with the release it has. Its new root actors are of the release; the actors it has stay on theirs until they are asked to go, which the deployment does: `{upgrade, Release}` is a message of its own to the actors it names, by the key that may do everything (contract 09 §8), and no shard sends it by itself, since what a program must do at that boundary is the program's.

**What is taken away, and what is waited for.** A shard takes away the releases that none of its actors is bound to, but the one its new root actors are of, and forgets the modules that no release names then and no actor stands in (`Shard::retire`; `ravm_retire`, contract 07 §3.10). It reads a row or two of every durable actor for it, and takes nothing away when there are more than its host allows (10,000 in the Durable Object, `RETIRE_ROWS`), while a commit is under way, or, in the Durable Object, while a release is being given. It does it when its host asks: the Durable Object asks when the shard comes to a release, and drops the releases that were taken away from what it activates the shard with; the modules it keeps there until a later deploy, since a release of the runtime before this one, which a rollback brings back, does not fetch a module it is not given (`platform.md` §35.4). The bucket keeps every module. A closure is the one term that names code, by the identity of its module, and it may outlive the release it was made in or arrive from a shard of a release this one has not come to: an actor that calls a closure of a module its shard does not hold **waits for the module in its turn** (contract 05 §10), when its host said that it gives modules (`Shard::fetching`; without it the call is `undef`, as before): the shard tells its host the identity, and the host holds the module or says that there is none, which is `undef`. A shard remembers 1,024 identities its host has no module of, and with one more forgets them all and asks again. A turn that has spent all it may waits for nothing and ends with `turn_limit`, and a shard that is lost while a durable actor waits runs the turn again from the actor's last commit, and asks again. The Durable Object fetches it from R2 and keeps it with what it activates the shard with from then on.

As implemented in M6, and still so for the base release: a module is added to a running shard only, never replaced; one whose name is taken is refused (`bad_module`), and its atoms are written with the next commit. A module is kept in R2 under the hexadecimal digits of its identity, once the runtime has taken it, through a door of the Worker (`platform.md` §16). A host gives a shard a module by its identity: the adapter reads it from R2, checks that the SHA-256 of the bytes is the identity (contract 03 §3), and loads it, before the opening or into the shard that runs (contract 07 §3.1). The object keeps the module with what the shard is activated with, so every later life loads it before its opening, and R2 is read once for each module a shard has. Nothing in the shard waits for R2: the host asks for a module before it gives what needs it, and a spawn or a `CALL_EXT` of a module that is not there is `undef`. An identity that R2 has nothing under, and bytes that are not the module of their identity (`hash_mismatch`), are refused to the host, and the shard is as it was.

Runtime upgrades (a new RAVM build) are different: continuations must be readable by the new runtime. The continuation format is versioned, and each runtime release states which versions it reads.

M6a found how a deploy reaches the shards (§18, fact 10). The Worker is new within seconds. A Durable Object that is busy stays the old version for about five minutes and is then replaced whole, in another isolate; one that was idle, or that ends itself, has the new version at once. Its event that is running fails at its next write, and what was committed is kept; an event that does not write may go on beside the new object for a while, and cannot write. A deploy can also give two versions each a share, and each object then has one of them for as long as the shares stand. So:

- **Two releases of the runtime run at the same time after every deploy**: a gateway of either with a shard of either, and shards of both that send to each other. A release reads what the release before it stores, and what it sends through a shard channel (§10.2); and it sends nothing the release before it cannot read until no shard of that release is left. How a release is told that is fixed in contract 10 §6 (M9): the deployment has a level, raised when no shard runs a build that cannot read it; the version in a channel's messages is part of M7 (contract 08 §9).
- **A rollback is a deploy too.** A release that stores what the one before it cannot read cannot be rolled back once a shard has committed with it; so a release stores nothing new until it is kept, and a new stored form is turned on later. Contract 10 §6 (M9) says how, and it is by a level of the deployment that is raised, not by a deploy: a build reads every form up to its newest and writes those of the level its deployment is at, and no build is deployed that cannot run at that level.
- **A shard is not upgraded in the middle of anything.** The store has one version of the runtime at a time, and the new one begins as any shard does after a loss of memory, with a recovery (§8.4).
- **A deploy costs every shard its memory**, and its volatile actors with it. A shard need not wait five minutes for its new version: it gets it when it ends itself (§7.6).

---

## 12. Host interface

### 12.1 Two kinds of host call

| Kind | Examples | Behaviour |
|---|---|---|
| **Immediate** | Read time, random bytes, log, introspection | Returns in the same turn. The result is not part of the committed state; a deterministic test host records it as input for replay |
| **Asynchronous** | HTTP fetch, R2 get/put, D1 query, Container request, AI model call | Returns a reference; does not end the turn. Request committed as an effect. Result arrives as a message tagged with that reference |

No host call blocks the scheduler.

The host ABI of M8 (`contracts/09-host-calls.md` §4) has of these: time, random bytes and the log; fetch, R2, D1, a sandbox and a Container. Introspection came with M9 (`contracts/10-hardening.md` §4: `inspect.actor` and `inspect.shard`, of a resource of the kind `inspect`), and a model is reached through fetch until it needs a kind of its own.

### 12.2 Capabilities

A module declares the host calls it uses. An actor additionally needs a capability term for each resource (a specific bucket, a specific URL prefix, a specific Container class). Capabilities are granted at spawn by the spawner, or by the deployment for root actors.

Decided for M8 in `contracts/09-host-calls.md`, which is the host ABI: every host function takes a capability, the clock and the log too; a capability names a resource the deployment declares, is the same term in every life of its shard, and is revoked when the deployment takes the resource away; whoever holds the term may use it, so a spawner grants by the arguments of the spawn; and a request that cannot be made twice is marked as begun before it is made, so that after a loss in the middle it is answered `interrupted` and not made again.

### 12.3 Containers

A Container is addressed through a capability and used through asynchronous host calls. The shard starts the Container on demand through its DO, forwards the request, and delivers the reply as a message. Typical uses: CPU-heavy work, native libraries, tools for AI agents. Container disk is ephemeral; nothing durable lives there.

A second later use: running a whole shard's runtime natively in a Container when it outgrows the isolate. The host abstraction (D4) is what makes that possible. Not in v0.x.

### 12.4 Host adapters

| Host | Purpose |
|---|---|
| Native (in-memory and SQLite file) | Development, tests, benchmarks, deterministic simulation |
| Wasmtime | Confirms the Wasm build behaves identically |
| Durable Object | Production |

All three run the same conformance suite. The second and the third reach the runtime as one Wasm module: what it exports and imports, and what a host owes it, is `contracts/07-host-boundary.md`. The Wasmtime host is the crate `ravm-wasmtime` (M6): it backs the imports with the stores of the native host, and holds every run through the module against the same runtime built without Wasm, over the same imports (`docs/engineering_setup.md` §6.3). As run in M6: the semantic suite and the suite of the standard library, each case an actor that a host of the boundary spawns in a shard of its own, give every call the same bytes on the three, and so do the examples of durable actors and logs of the simulation (`platform.md` §19).

### 12.5 What the Durable Object adapter does

Rules that M6a's results set for the adapter of M6 (`platform.md` has the measurements under the sections named).

| Rule | From |
|---|---|
| It shares with the native host what is in `ravm-core`, and nothing else: the trait of the store, its conformance checks, and the store that keeps the open transaction in memory (`ravm_core::pending`). `ravm-cf` does not depend on `ravm-host`. The names of the tables and their one layout are fixed by contract 06 §2.4 and written in each adapter; the loop that runs the shard is each host's own | `platform.md` §11 |
| The open transaction is in memory; a commit gives it to the database in one `transactionSync` | §5.3 |
| It lets out what the shard held to leave after the commit, and does not await `sync()` first: the output gate holds it | §7.1 |
| It yields between shard slices with `scheduler.wait(0)` | §6.1 |
| It arms the one alarm for the earliest row of `due` in the event of the commit, and again at every activation. Whether the output gate holds an alarm was not measured, and nothing rests on it: an alarm only wakes the shard, which reads its time from the clock and its timers from `due` (contract 06 §2.3) | §6.3 |
| A write that the database refuses means the object is no longer the shard's: it was moved, replaced or reset. The adapter stops there and lets nothing more out (contract 06 §9.1) | §6.4, §9.2 |
| A shard is ready to lose its memory about 1.4 s of computing after its object is first made, when the object is moved to another isolate. Whether the adapter computes for that long before it takes work, to have the move behind it, is decided in M6 with what it costs | §6.4 |
| The Wasm instance is held by the object, not by the code of the Worker, so that an object that ends gives its memory back | §9.1 |
| The shard guards its memory budget by the size of its own Wasm memory; no error of the platform comes before the reset | §8.2 |
| One stub for each shard it sends to, kept for as long as it holds | §7.2 |
| What it puts into one call to another shard stays under 32 MiB serialized (M7): a batch is at most 4 MiB (contract 08 §5.3) | §7.3 |

---

## 13. Security

| Threat | Defence |
|---|---|
| Malformed or hostile module | Validation (§5.7); runtime checks stay on; fuzzing |
| Reading another actor's memory | Arena offsets; no cross-arena terms |
| Forging identity | PIDs, references and capabilities are not constructible from data |
| Resource exhaustion | Reductions, turn ceiling, arena limit, mailbox limit, spawn limit, per-tenant quotas (of a namespace and of a key, held outside the shards: `contracts/10-hardening.md` §2, M9) |
| Hostile message | RTF decode limits; decode is charged |
| Escaping to the platform | Host calls only, each capability-checked |
| Cross-tenant access | One tenant per shard namespace; tenants never share a shard (D11) |
| Atom table exhaustion | Bytecode cannot create atoms from data; external input may only use atoms the shard already knows; the table has a fixed capacity (`contracts/02-rtf.md` §5, §6) |

Running mutually untrusted tenants in one isolate is not a v0.x goal. Wasm and the validator protect the host; they are one layer, and a multi-tenant product needs the namespace separation as well.

---

## 14. Standard library

Written in RAVM bytecode, shipped as modules: in RASM at first, and in the source language once it exists (D16).

| Module | BEAM counterpart | Milestone |
|---|---|---|
| `server` | `gen_server`: a state loop over one message type, started with a link and, if wanted, under a name (`library-conventions.md` §4–5); `code_change` with releases in M8 | M4 |
| `call` | `gen_server:call` and `reply`: a request with a typed reply to any actor, with a monitor and a timeout (`library-conventions.md` §4.2) | M4 |
| `supervisor` | `supervisor`: three strategies, three restart types, restart intensity over a period, ordered start and shutdown; a `server` that traps exits (`library-conventions.md` §5.3) | M4 |
| `lists`, `maps`, `binary` | Basic collection functions, listed with their types at the head of each source in `crates/ravm-std/rasm/` | M4 |
| `timer` | Send-after, intervals | M4 |
| `task` | Spawn, await by reference | M4 |
| `statem` | `gen_statem` | Later |

**What is written in Rust (D17).** Bytecode is cut and charged by the interpreter with no effort from its author, so a library function is bytecode. There is no third kind of function: a primitive operation is an instruction, and everything else is bytecode or a host call (contract 04 §6). The two that are Rust are written by hand:

- An **instruction** whose cost depends on its input charges reductions and can stop and resume, with its progress kept in a state of its own (§9.4; `ravm-core`, module `walk`). No macro can make ordinary Rust do that.
- A **host call** (§12) does its work outside the shard and never blocks the scheduler. What is the same for all host calls is generated by a Rust macro: the registration under a name, the check of the number and types of the operands, the capability it asks for, and the typed signature under which the source language sees it.

**Found in M4:** with `MAP_PUT` alone a map is put together one entry at a time, and each entry costs a copy of the map. The functions of `maps` that build a map (`from_list`, `map`, `filter`, `merge`) then cost in proportion to the square of its size: about 650,000 reductions for 1,000 entries, and a turn's ceiling between 3,000 and 6,000 (measured on 16 December 2026 with the large case of the library suite). So contract 04 has `MAP_FROM_LIST` since M4 (issue #74), and these functions end with it: a map of 1,000 entries is about 12,500 reductions (`calibration.md` §9), and what is left is the comparisons of a sort. Not changed by it: a map of any size is still copied for one changed entry (`MAP_PUT`, `MAP_REMOVE`; issue #75), and `binary:concat` and `binary:join` still copy what they have joined for every piece they add.

**Open:** if the language design finds library functions that are too slow as bytecode and are not primitive enough to be instructions, built-in functions called by name would be a third kind. That changes contract 04 §6 and needs a contract of its own (how one is named, called, charged and resumed). It is not decided here; it is looked at with the language design.

---

## 15. Implementation plan

Native first. Nothing touches Cloudflare until M6. Each milestone ends with tests that stay in CI permanently.

**Current position:** S0, M0, M1, M2, M3, M4, M5, M6, M7 and M8 are complete. M0's documents are in `contracts/` (tag `ravm-m0`); M1 is released as `ravm-v0.1.0`, M2 as `ravm-v0.2.0`, M3 as `ravm-v0.3.0`, M4 as `ravm-v0.4.0`, M5 as `ravm-v0.5.0`, M6 as `ravm-v0.6.0`, M7 as `ravm-v0.7.0` and M8 as `ravm-v0.8.0`. M6a is complete: it released no code, and its results are in §18. M9 is next.

| # | Milestone | Deliverables | Exit criteria |
|---|---|---|---|
| **S0** | Repository foundation | Cargo workspace, pinned toolchain, lint policy, dependency policy, CI workflow (see `../engineering_setup.md`) | Empty workspace builds, lints and tests clean — **done** |
| **M0** | Contracts | Opcode table with encodings; module format; RTF; term order; tag layout ADR; turn semantics; error classes | Documents reviewed; no instruction with undefined behaviour — **done** |
| **M1** | Bytecode toolchain | Module encoder/decoder; validator; RASM assembler and disassembler; builder API | Round-trip tests; malformed-module corpus rejected; fuzzer runs clean for a fixed period — **done** |
| **M2** | Sequential VM | Terms; arena; interpreter for data, control, pattern tests, closures, errors, tail calls; reduction counting; resumable built-ins; copying collector | Semantic test suite passes; unbounded tail recursion runs in constant memory; any program can be stopped and resumed at any instruction with identical results; reduction calibration report |
| **M3** | Actors and scheduler | Actors, mailboxes, both receive forms, timeouts, turns and effect buffers, rollback, links, monitors, names, priorities, timer wheel | Ping-pong and fan-out examples; a busy actor cannot starve others; killed turn leaves no trace; **same event log gives the same commit sequence on every run** |
| **M4** | Standard library | `server`, `supervisor`, `timer`, `task`, collections | Supervision fault-injection suite: every strategy and restart type |
| **M5** | Persistence | Storage trait; continuation encode/decode; commit protocol; recovery; passivation; native SQLite adapter | Kill the process at every commit step: recovery always yields a state reachable without the crash; passivate/reload is invisible to actors |
| **M6a** | Platform validation | An experiments Worker that tests each of the 12 facts in §18; results written back into this document | Every `Verify` label resolved; any design change they force is agreed before M6 starts — **done**: §18 has each fact with its result, no place is marked `Verify` any more, and what was decided, with the two changes that are issues of M6, is in `platform.md` §11 |
| **M6** | Wasm and Durable Object | `wasm32` build; Wasmtime host; DO adapter; pump; alarm timers; gateway Worker; module loading from R2 | Conformance suite identical on native, Wasmtime and DO; forced eviction recovery; **measured** bytes per actor, actors per shard, messages per second, cost per million turns |
| **M7** | Distribution | Shard channels; remote send, link, monitor; routing; backpressure; D1 registry | Two-shard and many-shard tests with injected RPC failures and duplicates; ordering and exactly-once application hold |
| **M8** | Code loading and host calls | Releases; upgrade with `code_change`; asynchronous host calls (fetch, R2, D1, Containers); capabilities | Upgrade under load without losing a message; a Container-backed call survives shard eviction |
| **M9** | Hardening | Quotas; overload behaviour; introspection and tracing; isolate recycling; security review; runtime upgrade procedure. What crosses a boundary of these is fixed first, in `contracts/10-hardening.md` | Documented limits; chaos suite repeatable; upgrade and rollback rehearsed |

The first demonstrable product (a durable workflow engine) can start on top of M8.

Where the exit criteria of M3 are shown, all in `crates/ravm-core`:

| Criterion | Shown by |
|---|---|
| Ping-pong and fan-out examples | `examples/actors/ping_pong.rasm` and `fan_out.rasm`, run by `tests/examples.rs` in slices of several sizes |
| A busy actor cannot starve others | `tests/examples.rs`: an actor with a message runs after at most one actor slice of each actor of its own priority that never yields, and the `normal` actor at the front of its queue after at most eight slices of `high` actors that never yield; one further back waits one such round for each actor in front of it (§9.2). Measured in time in `calibration.md` §8.3 |
| A killed turn leaves no trace | `tests/simulation.rs`: a turn killed, or aborted by its ceiling, at every point leaves the shard as if it had not begun |
| The same event log gives the same commit sequence on every run | `tests/simulation.rs`, and the CI check "Simulation", which compares native and Wasm (§9.7) |

Where the exit criterion of M4 is shown, all in `crates/ravm-std`:

| Criterion | Shown by |
|---|---|
| A fault-injection suite over supervision trees | `tests/common/tree.rs`: a seed gives a tree and rounds of faults (kills from outside, servers told to fail or to stop, a shutdown) between any two shard slices. After each round, at rest: the tree is one its specifications allow or it is gone; the actors of the shard are those of the tree and no other; no actor is two children |
| Every strategy and restart type | `tests/supervision.rs`: the seeds it runs must have checked a tree with each restart type under each strategy; each of four faults (killed, fails, ends with `normal`, ends with `shutdown`) is done to each child of a tree that has all three restart types and a supervisor under its supervisor, under each strategy, and who has a new actor afterwards is compared with what `library-conventions.md` §5.3 says; and each actor of that tree is killed after every number of shard slices of its start, of a restart and of its shutdown. The cases of `tests/suite/supervisor.rasm` say what each strategy and restart type does for a child that fails, ends normally or is killed |
| Driven by the deterministic simulation | The suite runs on the replay of `ravm-core`'s simulation (§9.7), so a seed has a commit sequence; the CI check "Simulation" runs `examples/supervise.rs` natively and in Wasm and compares |

The library's examples are `examples/supervised_counter.rasm` and `examples/task_pool.rasm`, run by `tests/examples.rs`; they are also what the benchmarks and the calibration measure of the library (`calibration.md` §10).

Where the exit criteria of M5 are shown, in `crates/ravm-core` unless another crate is named:

| Criterion | Shown by |
|---|---|
| Kill the process at every commit step: recovery always yields a state reachable without the crash | `tests/crash.rs`: a shard is lost at every write of the transactions of seeded logs, the commits among them and each commit also as it returns, and a second shard at every write of its activation and its recovery; every shard that recovers is under the checks of the first, every loss between the same two commits leaves the same rows and leads to the same commit sequence, and what durable actors come to does not depend on where a shard was lost. A store that commits in the wrong place is caught. `ravm-host`'s `tests/simulation.rs` does it over the SQLite file, where a process is killed with a transaction open. The CI check "Simulation" loses the shard of a seed after every commit, natively and in Wasm, and compares: of every seed on a pull request, and of one seed in 25 of the many it runs each night (contract 06 §6.4, §7.4; `engineering_setup.md` §6.3) |
| Passivate/reload is invisible to actors | `tests/passive.rs`: each rule of contract 06 §8 has its case. `tests/simulation.rs`: every seeded log with durable actors is replayed over a store, where the shard drops actors from memory and loads them again, and without one, where none is dropped; both must give the same commit sequence and leave the same continuation of every durable actor. The CI check "Simulation" does the same for every seed |
| The storage trait and the SQLite adapter | `ravm_core::conformance` says what every store must do; `tests/store.rs` runs it against the store in memory and `ravm-host`'s `tests/sqlite.rs` against the file |
| Continuations, the commit protocol and recovery | `tests/continuation.rs` and the fuzz target `continuation_restore` (contract 06 §4); `tests/store.rs`, which spells the rows out (§5, §6); `tests/recovery.rs` (§7, §9.3) |

The examples of durable actors are `crates/ravm-host/examples/durable_counter.rasm`, a counter server that keeps its count when its shard is dropped and activated again, and `idle_actors.rasm`, many durable actors that wait and of which few are in memory; `ravm-host`'s `tests/examples.rs` runs both over the store in memory and over the SQLite file. They are also what the benchmarks and the calibration measure of persistence (`calibration.md` §11).

Where the exit criteria of M8 are shown (`platform.md` §36 has both in Durable Objects, and what was measured of the milestone):

| Criterion | Shown by |
|---|---|
| Upgrade under load without losing a message | Natively `ravm-core`'s `tests/releases.rs` and the log `sim::upgrades()`, in which an actor counts its steps before and after the message that sends it to a release, with the shard lost at every write (`tests/crash.rs`, `ravm-host`'s `tests/simulation.rs`, and through the module `ravm-wasmtime`'s `tests/wasm.rs`); `ravm-std`'s `tests/upgrade.rs`, a supervised server with `code_change`. In Durable Objects the same log as a tape of the conformance run, and `npm run clients -- --upgrade`: eight clients add to ten durable ledgers on two shards while the deployment is written with the next release, the objects are ended and the Worker is deployed anew, and every ledger is asked to go to the release; each ends at the sum of what was added to it, in the module of the new release, and no client sees one go back (`platform.md` §36) |
| A Container-backed call survives shard eviction | Natively `tests/requests.rs` and the log `sim::requests()` under the same losses: a request that was begun is answered `interrupted` and not made again, and one that was not, or that has a key, is given to the host again (contract 09 §5). In Durable Objects `npm run containers`, which ends the object of the shard under a request of each class and the instance under one (`platform.md` §31), and `npm run hosts`, which ends the object at every step of a request (`platform.md` §28) |

### 15.1 Crate layout

Six crates, split further only when a boundary proves real. `ravm-format` is implemented (M1) and `ravm-core` holds the sequential VM (M2) and the shard with its actors and scheduler (M3), and `ravm-std` the standard library (M4); `ravm-host` holds the store in a SQLite file and the native host over it (M5); `ravm-cf` holds the runtime as a Wasm module (M6, contract 07), and `ravm-wasmtime` the host that runs that module in Wasmtime (M6).

| Crate | Content |
|---|---|
| `ravm-format` | Terms as owned values, RTF, module format, opcodes, validator, RASM |
| `ravm-core` | Terms, arena, collector, interpreter, actors, scheduler, effects, the storage trait and the in-memory store — no I/O, no platform types |
| `ravm-host` | The native host and its SQLite store. The host trait comes with host calls (M8); the simulation harness is with the tests of `ravm-core`, and the conformance checks of a store are in `ravm-core` so that every adapter can run them |
| `ravm-std` | Standard-library modules and their build |
| `ravm-cf` | Wasm entry point, DO adapter, gateway Worker |
| `ravm-wasmtime` | The Wasmtime host: the module's imports over any store, and the runtime without Wasm behind the same calls, to compare |

### 15.2 Testing strategy

| Method | Applied to |
|---|---|
| Conformance suite (RASM programs with expected results) | Every host |
| Property tests | Encodings, term order, collector (collect-anywhere equals never-collect), preempt-anywhere equals run-to-completion |
| Fuzzing | Module decoder, validator, RTF and assembler (nightly since M1); the arena's RTF decoder against the one-call decoder (since M3, target `rtf_arena`); the interpreter on validated modules (nightly since M2, target `interp_run`); a shard running validated modules as actors under an event log (since M3, target `shard_run`; since M5 over a store, which must hold the shard after every step); the decoder of continuations (since M5, target `continuation_restore`) |
| Deterministic simulation | Scheduler and turns since M3: seeded event logs with kills, aborted turns, collections, full mailboxes and exhausted memory, replayed natively and in Wasm with the commit sequences compared (`engineering_setup.md` §6.3). Since M5 the loss of a shard at every step of a commit: at every write of a log's transactions, the commits among them, during an activation and a recovery, over the store in memory and over the SQLite file, where the process is also killed; every shard that recovers is under the checks of the first, every loss between the same two commits must leave the same rows and lead to the same run, and what durable actors come to must not depend on where a shard was lost. Later: message duplication and reordering between shards (M7) |
| Benchmarks kept as regressions | Dispatch, calls, allocation, collection, send, spawn, commit; since M5 a durable turn that is committed, recovery, and actors dropped from memory and loaded, over the store in memory and over the SQLite file |

---

## 16. Risks

| Risk | Effect | Mitigation |
|---|---|---|
| Interpreter too slow in Wasm | Low throughput per shard | Measure in M2 before building on it; pre-decoded internal form; superinstructions |
| Actors per shard far below hopes | Product economics | Passivation. Measured in M6 (`platform.md` §22): 16,384 actors as a shard is opened, by `max_actors`; a waiting actor that is not in memory costs 98 bytes of storage and no memory, and 500,000 of them were held in one object with that bound raised |
| One SQLite transaction per turn too costly | Durable tier expensive | Batch turns per shard slice into one transaction; volatile tier for chatter |
| Turn semantics surprise BEAM users | Sends not visible until commit | Document clearly; it is the price of atomicity |
| No source language | Nobody can write actors comfortably | RASM and builder first; the language is decided (D16), its conventions sketched at the start of M4 and its design written after M4 |
| Wasm memory cannot shrink | Shard degrades after a spike | Per-actor limits; isolate recycling |
| Continuation format locks in runtime internals | Painful runtime upgrades | Version it from M5; keep frames simple; prefer server-loop actors |
| A namespace outgrows its shards | A shard at its limits cannot be relieved | A full shard refuses spawns, sends and requests (§7.6, §10.5). A deployment adds shards, and new root actors that have no name are placed on a shard that has room (§10.6), which keeps further load off a full shard; a root actor with a name still goes to the shard of its slot, full or not, and it does not empty a shard, since running actors are not moved and giving a slot away is not designed, and it does not help one group of actors that needs more than a shard, since a spawn stays in its shard. How much one shard carries is measured in M6 |
| Scope | Never finishing | Milestone exit criteria; `Defer` list is binding |
| Cloudflare behaviour differs from assumptions | A design change at M6, after M5 is built | Accepted (D15). Limited by design: the core is platform-neutral, storage chunks assume the smaller 1 MB bound, and the affected parts (pump, alarms, commit ordering, isolate recycling) all sit in the adapter, not the core |

---

## 17. Decisions

All eight questions raised in v0.2 were settled on 14 December 2026 with the recommended answers. They are recorded as D7–D16 in §1. D16 was settled further, and D17 added, on 15 December 2026.

Still open, each with a milestone:

| Question | Decided in |
|---|---|
| Tag layout of the 64-bit term word | Decided in M2: the layout of contract 01 §6 is kept (`calibration.md` §6). The alternatives were not built |
| Reduction budgets and cost table | Measured in M2 (§9.3, `calibration.md`); the charges for sending, receiving, spawning and RTF set in M3 (`calibration.md` §8); the shard slice measured again in a Durable Object in M6: 3 to 6 ms (`calibration.md` §12) |
| Shard memory budget | Measured in M6 (`platform.md` §15, §22): 48 MiB, with `max_actors` for what the count leaves out. Counting that too is open (issue #166) |
| Cutting an exit that many are told of | Decided in M4: it is the shard's work, counted against the shard slice and taken up again in the next; no actor runs until it is done (`contracts/05-execution.md` §4.10, `calibration.md` §8.4). How a commit that waits for such work is written to storage is decided with persistence in M5 |
| Starting an actor on another shard from inside a group, adding a shard without a deploy, load in the fill of a shard (§10.6) | Issue #201 |
| Moving a group of actors, and the actors of a slot with it (§10.6) | Issue #168 |
| Declaring a shard gone: decided (§10.4), not built | Issue #203 |
| Source language | Decided (D16, D17). Conventions and a sketch of their types at the start of M4 (`library-conventions.md`); its design, and whether built-in functions are added (§14), after M4 |

---

## 18. Platform facts tested on Cloudflare (step M6a)

These were deferred by decision D15, and the design used the conservative assumption for each until they were tested. They were tested on 18 and 19 December 2026 with the experiments Worker of `cloudflare/experiments/`. `platform.md` has each experiment, its kept results and what follows from them, under the section named here; this table has the result and where this document and the contracts now say it.

| # | Fact | Found | `platform.md` | Written into |
|---|---|---|---|---|
| 1 | SQLite row and blob size limit in Durable Objects | 8 MiB (8,388,635 bytes), of the whole row | §5.1 | §3; contract 06 §2.1; contract 02 §6.2; contract 03 §4 |
| 2 | Worker bundle size limit and the compressed size of the runtime | 64 MiB uncompressed, the compressed size not counted. The runtime is 562,441 bytes, 192,401 with gzip | §8.1 | §3 |
| 3 | The cheapest in-event yield that lets a DO admit new events, and how CPU limits count across it | `scheduler.wait(0)`, about 16 µs. The limit counts what one event computes; a yield does not begin a new count. Also found: an object is moved to another isolate once, after about 1.4 s of computing, and loses its memory | §6.1, §6.2, §6.4 | §3, §8.4, §9.5, §12.5 |
| 4 | Alarm resolution, minimum delay, and behaviour when armed for "now" repeatedly | Milliseconds; about 10 ms at the least; one every 15 ms when armed again and again; an alarm outlives the object's memory. An object is dropped within 150 s without an event | §6.3 | §3, §9.6 |
| 5 | Whether output gates hold DO-to-DO RPC until writes are durable | Yes, as they hold a response. An object that ends takes the calls that were held with it | §7.1 | §8.3; contract 06 §2.3 |
| 6 | Ordering of concurrent RPC calls between two DOs | The order of sending through one stub; any order through several | §7.2 | §10.2, §12.5 |
| 7 | Maximum RPC payload size | 32 MiB serialized, for a call and for its answer; more is an error at the caller, and neither object is ended | §7.3 | §3, §12.5; contract 02 §6.2 |
| 8 | Whether a DO can cleanly restart its own isolate, and what that costs | Its object, with `abort`: the next event builds it again, about 14 ms later than an event takes. Not its isolate. Memory the object held is given back, Wasm memory too | §9.1 | §7.6, §12.5 |
| 9 | Wasm memory behaviour near 128 MB: what the failure looks like | The isolate is reset, near 192 MiB when measured. Nothing is refused and no error can be caught; the store is what is left | §8.2 | §3, §7.6 |
| 10 | How a deploy rolls across live DOs, and whether two runtime versions coexist | The Worker within seconds; a busy object five minutes later, replaced whole. Two versions run meanwhile, and old code that can no longer write may run on for a while. With two versions that share, each object has one | §9.2, §9.3 | §3, §11 |
| 11 | Storage billing per commit (rows written) for the schema in §8.6 | Rows written and read are billed, not bytes written. A durable turn writes four rows, whatever the actor holds. No transaction of the platform stays open while other events are admitted | §5.2, §5.3, §5.4 | §3, §8.3, §12.5; contract 06 §2.4 |
| 12 | Whether several shards of one namespace run in one isolate and share its 128 MB, and whether that can be chosen (§10.6) | Mostly an isolate each, sometimes one for two; it cannot be chosen | §8.3 | §3, §7.6, §10.6 |

No result contradicts a decision of §2. Two force a change of what is built, and both were made at the beginning of M6: the open transaction of a shard is kept in memory (#120, from fact 11), and a recovery loads no actor it does not need (#121, from facts 3, 4, 9 and 10). The other decisions that were taken from the results are in `platform.md` §11.

---

## 19. Sources

- Durable Objects limits — https://developers.cloudflare.com/durable-objects/platform/limits/
- Workers limits — https://developers.cloudflare.com/workers/platform/limits/
- Worker startup time raised to 1 s — https://developers.cloudflare.com/changelog/post/2025-10-10-increased-startup-time/
- Subrequest limit change — https://developers.cloudflare.com/changelog/post/2026-02-11-subrequests-limit/
- Durable Objects architecture examples (alarms and timers) — https://developers.cloudflare.com/durable-objects/best-practices/architecture-examples/
- D1 limits — https://developers.cloudflare.com/d1/platform/limits/
- Containers limits and instance types — https://developers.cloudflare.com/containers/platform/limits/
- Containers scheduling policies — https://developers.cloudflare.com/containers/configuration/scheduling-policy/
- Dynamic Workers open beta — https://developers.cloudflare.com/changelog/post/2026-03-24-dynamic-workers-open-beta/
- Dynamic Workers getting started — https://developers.cloudflare.com/dynamic-workers/getting-started/

- ETS, owners and heirs — https://www.erlang.org/doc/apps/stdlib/ets.html
- Mnesia system information (log, dump, files) — https://www.erlang.org/doc/apps/mnesia/mnesia_chap7
- Supervision principles (restart intensity) — https://www.erlang.org/doc/design_principles/sup_princ

BEAM behaviour described in §4 is from my own knowledge of the Erlang runtime (the BEAM Book, ERTS documentation), not from a fresh search, except the rows on ETS, DETS and Mnesia, which were checked against the three pages above on 17 December 2026 (the DETS size limit and repair are from memory); check any detail you intend to rely on.
