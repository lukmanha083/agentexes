---
id: core-crates
paths:
  - "crates/ravm-format/**"
  - "crates/ravm-core/**"
---

These crates are the VM core. They are `no_std` with `alloc`, compile to `wasm32-unknown-unknown`, and run untrusted bytecode. Flag any of the following:

- Use of `std`, clocks, threads, files, environment variables or randomness.
- Iteration over a `HashMap` or `HashSet` (execution must be deterministic; use `BTreeMap` or an ordered structure).
- `unsafe` code (forbidden by workspace lints).
- `unwrap`, `expect`, indexing or arithmetic that can panic on data coming from a module, message or stored state. Untrusted input must produce an error value, never a panic.
- Built-ins whose cost depends on input size, and RTF decoding/encoding and garbage collection, that do not charge reductions in proportion to the work or cannot stop and resume across slices (spec §9.4). Ordinary bytecode loops are already charged per instruction and are not covered by this rule.
- Instructions or built-ins that mutate an existing heap object (spec §5.3: terms are immutable).
- Encodings that are not canonical or not versioned (spec §5.4, §5.6).
- New dependencies not listed in `docs/engineering_setup.md` §4.2.
