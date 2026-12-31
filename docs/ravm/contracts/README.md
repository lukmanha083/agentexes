# RAVM contracts

These documents fix the exact behaviour that code in M1 and later must implement. `../specification.md` says what RAVM is and why; the contracts say precisely what each part does. Where a contract is more detailed than the specification, the contract wins; where they disagree, that is a defect to fix in the same pull request.

| # | Document | Fixes | Status |
|---|---|---|---|
| 01 | [Terms](01-terms.md) | Term types, equality, total order, limits, in-memory layout | Merged |
| 02 | [RTF — canonical term format](02-rtf.md) | Byte encoding of terms, uniqueness rules, decoder requirements, input contexts, size limits | Merged |
| 03 | [Module format](03-module-format.md) | Sections, tables, module identity (SHA-256), limits, structural validation and its errors | Merged |
| 04 | [Instructions](04-instructions.md) | Opcodes, operand encodings, stack effects, raised errors, cost classes, code validation | Merged |
| 05 | [Execution](05-execution.md) | Exceptions and handlers, turns and their commit or abort, messages, exit signals, links, monitors, spawn, names, serial counters, host calls in turns | Merged |
| 06 | [Persistence](06-persistence.md) | The store and its transactions, the continuation format, the tables and their keys, what a commit writes, recovery, passivation, failures of the store | Merged (M5); its values confirmed by M6a |
| 07 | [The host boundary](07-host-boundary.md) | What the runtime as a Wasm module exports and imports, how bytes cross, the commit as one call, what a host must and must not do | Proposed (M6) |
| 08 | [Shard channels](08-shard-channels.md) | What crosses between two shards: the records, their positions and the batch, what each end stores, links and monitors across shards, the limits of a channel, two releases at once, the calls of the boundary that carry a batch | Proposed (M7) |
| 09 | [Host calls and capabilities](09-host-calls.md) | The host functions with their arguments and results, what a capability is and where one comes from, the checks of a call, what is promised of a request across a loss, its limits, what is stored, the keys of callers from outside, the calls of the boundary for all of it | Proposed (M8) |
| 10 | [Hardening](10-hardening.md) | The quotas of a namespace and of a key, what a shard says of its load and what is refused under overload, introspection as a host function and from outside, the records of a trace, and the levels by which a release of the runtime turns on what the release before it cannot read | Proposed (M9) |

They are written in this order because each depends on the ones before it.

The first five are milestone M0; the sixth was written at the start of M5, before its code, the seventh at the start of M6, the eighth at the start of M7, the ninth at the start of M8 and the tenth at the start of M9.

**M0 is done when** all five are merged and no instruction, encoding or comparison has behaviour that a reader must guess. That point was reached on 14 December 2026 (tag `ravm-m0`).

The contracts stay the source of truth after M0. Contracts 01 to 04 are implemented by `ravm-format` (release `ravm-v0.1.0`); contract 05 is implemented from M2 on, and contract 06 in M5. A change to a contract and the code that follows it go in the same pull request.

## Conventions

- **Must**, **must not** and **may** are requirements on an implementation.
- "Raises `X`" means an error of class `error` with reason `X` in the running actor (defined in document 05).
- Sizes are in bytes unless stated. Integers in layouts are little-endian.
- A limit marked *v1* can be raised in a later format version, never lowered.
