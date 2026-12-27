# Contract 03 — Module format

**Status:** Merged
**Milestone:** RAVM M0
**Refines:** `specification.md` §5.6, §5.7, §11
**Depends on:** contracts 01 (terms) and 02 (RTF)

A *module* is the unit of code: one file of bytes holding functions and the tables they refer to. This document fixes the layout of that file, how a module is identified, the limits, and the structural checks every module must pass before any of its code runs.

It does not define the instructions inside a function body (contract 04) or what handlers do when an error is raised (contract 05).

---

## 1. Overview

```
module  = magic  format_version  section*
section = id:u8  length:uleb  payload:bytes(length)
```

| Field | Value |
|---|---|
| `magic` | The four bytes `52 41 56 4D` (`RAVM`) |
| `format_version` | `0x01` for this contract |

Primitives (`u8`, `uleb`, `bytes(n)`) are those of contract 02 §2. Every `uleb` must be minimal. Unless a table below says otherwise, a `uleb` is 32-bit.

### 1.1 Sections

| Id | Section | Required | Content |
|---|---|---|---|
| `0x01` | Atoms | Yes | Names used by the module |
| `0x02` | Meta | Yes | Module name, host ABI version, flags |
| `0x03` | Constants | Yes | Terms too large or complex for an instruction operand |
| `0x04` | Imports | Yes | Functions of other modules that this module calls |
| `0x05` | Host calls | Yes | Host functions this module may call |
| `0x06` | Functions | Yes | One entry per function: name, arity, frame size |
| `0x07` | Code | Yes | One body per function: instructions and handlers |
| `0x08` | Debug | No | Opaque data for tools |

Rules:

- Sections appear in ascending id order, each at most once. Every required section is present, even when its table is empty.
- No other section id is valid in format version 1.
- A section's `length` is exactly the number of bytes its content occupies. A parser that finishes a section's content before or after `length` bytes rejects the module (`bad_section_length`; §6 fixes how this differs from `truncated`).
- The file is a sequence of sections and nothing else. Whatever follows a section is parsed as the next section, under the check order of §6, which alone decides the error. There is no separate "trailing bytes" case: stray bytes at the end fail as a bad or incomplete section.

So a module with no functions is 30 bytes (§7).

### 1.2 Tables

Most sections are a table: a `uleb` count followed by that many entries. An *index* into a table is zero-based and written as a `uleb`. Any index that is not less than its table's count is rejected as `bad_index`.

---

## 2. Sections in detail

### 2.1 Atoms (`0x01`)

```
count  ( length:u8  name:bytes(length) )*
```

- Each name is 1–255 bytes of valid UTF-8 (contract 01 §1.2).
- Names are in **strictly ascending** order, compared as unsigned bytes with a proper prefix first. This makes every name unique and lets a parser check it in one pass.

Every atom the module mentions outside its constants — its own name, function names, import names, host call names, atom operands of instructions — is an index into this table. When a module is loaded, each entry is mapped once to the shard's atom table.

### 2.2 Meta (`0x02`)

```
name:atom_index  abi_version:uleb  flags:u8
```

| Field | Meaning |
|---|---|
| `name` | The module's name |
| `abi_version` | The host ABI version the module was built for. `1` for the first host ABI |
| `flags` | Must be `0x00` in format version 1 |

### 2.3 Constants (`0x03`)

```
count  ( length:uleb  term:bytes(length) )*
```

Each entry is one term in RTF (contract 02 §3) **without** a document version byte: the module's format version fixes the RTF version (format version 1 uses RTF version 1). The term must be accepted by a strict RTF decoder in the **Constant** context (contract 02 §5): plain data only, no Reference, Pid, Capability or Closure. `length` is exactly the term's encoded size.

Atoms inside a constant are written by name, as RTF requires. They need not appear in the Atoms section.

Constants need not be distinct.

### 2.4 Imports (`0x04`)

```
count  ( module:atom_index  function:atom_index  arity:u8 )*
```

Each entry names a function of another module, called with `CALL_EXT` or `TAIL_CALL_EXT`. Entries are in strictly ascending order of (`module`, `function`, `arity`), comparing the index numbers.

An import is resolved when it is called, through the actor's release (specification §11). A module can be loaded while a module it imports is missing; calling the missing function raises `undef`.

A module may import from itself by name. Such a call goes through the release like any other external call.

### 2.5 Host calls (`0x05`)

```
count  ( name:atom_index )*
```

Each entry names one host function, for example `clock.now`. The names and their meaning are defined by the host ABI of the version given in Meta. Entries are in strictly ascending index order.

This table is the module's complete declaration of what it may ask of the host: the `HOST_CALL` instruction takes an index into it and can name nothing else. Declaring a host function is necessary but not sufficient to use a resource; the actor also needs a capability for it (specification §12.2).

### 2.6 Functions (`0x06`)

```
count  ( name:atom_index  arity:u8  flags:u8  locals:uleb  max_stack:uleb )*
```

| Field | Meaning |
|---|---|
| `name`, `arity` | Identify the function. `arity` is the number of parameters, 0–255 |
| `flags` | Bit 0: **exported**. All other bits must be 0 |
| `locals` | Number of local slots in addition to the parameters |
| `max_stack` | The greatest operand-stack height the body can reach |

- Entries are in strictly ascending order of (`name`, `arity`), comparing index numbers. So (`name`, `arity`) is unique within a module.
- A function's frame has `arity + locals` slots, at most 65,535. Slots `0 … arity−1` hold the arguments on entry; every other slot holds Nil (contract 04 §1).
- `max_stack` is at most 65,535. It is a claim that the validator checks, not a hint.
- An **exported** function can be called from other modules through an import, and can be the starting function of a spawned actor. A function that is not exported can be named only inside its own module, by `CALL`, `TAIL_CALL` and `MAKE_CLOSURE`.
- A closure may be made over any function of its module, exported or not, and `CALL_CLOSURE` can invoke it from any module and any actor that holds it. Export controls who can *name* a function, not who can call a closure they were given.

The position of an entry is the function's **index**, used by `CALL`, `TAIL_CALL` and `MAKE_CLOSURE`, and stored in closures (contract 01 §1.4).

### 2.7 Code (`0x07`)

```
count  body*
body    = code_length:uleb  code:bytes(code_length)  handler_count:uleb  handler*
handler = start:uleb  end:uleb  target:uleb
```

- `count` equals the Functions count. Body `i` belongs to function `i`.
- `code` is a sequence of instructions (contract 04). `code_length` is at least 1.
- A handler covers the byte range `start ≤ offset < end` of this body's `code` and transfers control to `target` when an error is raised by an instruction in that range (contract 05).

Handler rules checked here:

| Rule | |
|---|---|
| `start < end ≤ code_length`, and `target < code_length` | |
| Any two handlers of one body are either disjoint or one's range contains the other's | Ranges never partly overlap |
| A handler comes before every handler whose range contains its range | So the first handler in table order that covers an offset is the innermost |
| No two handlers have the same range | |

Whether `start`, `end` and `target` fall on instruction boundaries is checked with the instructions (contract 04).

### 2.8 Debug (`0x08`)

Opaque bytes. A runtime never interprets them and execution never depends on them. Their format is defined by the toolchain, not by this contract.

The Debug section **is** part of the module's identity (§3). A module with its debug data removed is a different module.

---

## 3. Identity

**A module's identity is the SHA-256 hash of the entire module file**, from the first byte of `magic` to the last byte of the last section. It is 32 bytes; in text it is written as 64 lowercase hexadecimal digits.

This is the "module hash" stored in closures (contract 01 §1.4), bound to actors, listed in releases and used as the storage key.

- A module is immutable: changing any byte gives a different module.
- Two files with the same content are the same module wherever they came from.
- A runtime that loads a module by hash **must** recompute the hash of the bytes it received and reject a mismatch (`hash_mismatch`).

SHA-256 was chosen over BLAKE3 (the open question in specification §17) because it is available natively on the platform (Web Crypto, R2 checksums) and in every toolchain, so anyone can verify a module's identity with standard tools. Speed is irrelevant: a module is at most 1 MiB and is hashed once per load.

The module's **name** (Meta) is not its identity. A release maps names to hashes (specification §11); when a module is registered in a release under a name, that name must equal the name in its Meta section. As built, a release is given as the identities of its modules, each under the name of its Meta section, so two modules of one name are no release (contract 07 §3.1).

---

## 4. Limits (v1)

| Limit | Value |
|---|---|
| Module file size | 1 MiB (1,048,576 bytes) |
| Entries in each of Atoms, Constants, Imports, Host calls, Functions | 65,535 |
| Function arity | 255 |
| Frame slots (`arity + locals`) | 65,535 |
| `max_stack` | 65,535 |
| Handlers per function | 65,535 |
| One constant | Bounded by the module size |

Exceeding a count limit is `out_of_range`; exceeding the file size is `too_large`, decided from the length alone before any byte is examined (as in contract 02 §8).

The 1 MiB file limit keeps a module within one storage chunk (contract 06 §2.1). It was **Proposed** until M6a, which **confirmed** it: a row of a Durable Object takes 8 MiB, and the chunk stays at 1 MiB (specification §18, facts 1 and 11). The other limits follow from field widths.

---

## 5. Validation

A module passes through three checks. The first two depend only on the module's bytes, so their result is the same on every shard and can be computed once, by the toolchain or at upload. The third depends on the shard.

| Phase | Checks | Defined in |
|---|---|---|
| 1. Structure | Everything in §1, §2 and §4 | This contract |
| 2. Code | Every instruction, operand, branch target, stack height and local use | Contract 04 |
| 3. Load | The shard can host the module | §5.2 |

**A module that has not passed phases 1 and 2 is never executed, in whole or in part.** Passing them is what makes the claim of specification §5.7 true: validated code cannot corrupt the runtime or reach another actor's data.

### 5.1 Requirements on a validator

The validator's input may be hostile. It must:

1. Check every count and length against the bytes remaining before reserving anything for it.
2. Use no native recursion.
3. Do work bounded by the RTF decode bound of contract 02 §1 for the Constants section, by `h × log₂ h` for the nesting check of a handler table of `h` entries, and linear in the module size for everything else.
4. Never panic: every malformed module produces one of the errors of §6.
5. Leave no trace on rejection: no atom is registered and nothing is cached.

### 5.2 Load-time checks

| Check | Failure |
|---|---|
| The recomputed hash equals the requested hash | `hash_mismatch` |
| The shard implements `abi_version` | `unsupported_abi` |
| The host provides every function named in Host calls, at that ABI version, and every `HOST_CALL` passes the number of arguments its function takes (contract 09 §3.1; checked from M8) | `unknown_host_call` |
| The module's atoms, and the atoms in its constants, fit the shard's atom table | `atom_limit` (contract 02 §6) |

Imports are **not** checked at load (§2.4).

Loading is all-or-nothing, like decoding: a module that fails any check leaves the shard unchanged.

---

## 6. Errors

A validator reports exactly one error: `too_large` if the file exceeds the size limit, otherwise the first violation in file order.

The order of checks for each section is fixed, so that every malformed file has one error:

1. If no byte remains, the file has ended. A required section that has not appeared is `bad_section`.
2. Read `id`. If it is not a valid section id, or is not greater than the previous section's id, or skips a required section: `bad_section`. This is decided from the `id` byte alone, before `length` is read.
3. Read `length`. If the file ends inside it: `truncated`. If it is not minimal: `non_canonical`.
4. If fewer than `length` bytes remain in the file: `truncated`.
5. Parse the content strictly inside those `length` bytes. Running out of bytes *inside* a payload is therefore always `bad_section_length`, never `truncated`. Example: in the module of §7, replacing `03 01 00` by `03 00` gives a Constants section with no room for its count; that is `bad_section_length`.

| Error | Meaning |
|---|---|
| `too_large` | File larger than the limit |
| `bad_magic` | One of the first four bytes is present and is not the corresponding byte of `RAVM`. A file that is a proper prefix of `RAVM` is `truncated` |
| `bad_version` | Unknown format version |
| `truncated` | The **file** ends early: inside `magic`, before the version byte, inside a section's `length`, or before the end of a section's declared payload |
| `bad_section` | Unknown section id, a section out of order or repeated, or a required section missing |
| `bad_section_length` | The section's declared payload is fully present in the file, but its content does not occupy exactly `length` bytes: a field, count or entry would run past the end of the payload, or bytes are left over |
| `non_canonical` | A non-minimal `uleb` |
| `out_of_range` | A count or field above its limit; frame slots above 65,535; `code_length` of 0 |
| `bad_atom` | An atom name of length 0 or not valid UTF-8 |
| `not_sorted` | A table that must be strictly ascending is not (this includes duplicates) |
| `bad_index` | An index not less than its table's count |
| `bad_flags` | A reserved flag bit is set |
| `bad_constant` | A constant rejected by the RTF decoder, or not exactly `length` bytes |
| `bad_count` | The Code count differs from the Functions count |
| `bad_handler` | A handler breaks a rule of §2.7 |
| `bad_code` | A body rejected by the code validation of contract 04 |

Load-time errors (§5.2) are `hash_mismatch`, `unsupported_abi`, `unknown_host_call` and `atom_limit`.

---

## 7. Example: the smallest module

A module named `m` with no constants, imports, host calls or functions, built for host ABI 1:

```
52 41 56 4D        magic "RAVM"
01                 format version 1
01 03  01 01 6D    Atoms: 1 entry, length 1, "m"
02 03  00 01 00    Meta: name = atom 0, abi 1, flags 0
03 01  00          Constants: 0 entries
04 01  00          Imports: 0 entries
05 01  00          Host calls: 0 entries
06 01  00          Functions: 0 entries
07 01  00          Code: 0 bodies
```

30 bytes. It is a conformance vector for M1: the validator must accept it, and must reject each of the 30 files obtained by removing its last 1 to 30 bytes.

---

## 8. Differences from the BEAM file format

| BEAM | RAVM |
|---|---|
| IFF container with optional chunks in any order; unknown chunks ignored | Fixed sections in fixed order; anything unknown rejected |
| Identity is the module name; an MD5 is carried as metadata | Identity is the SHA-256 of the file; the name is a label |
| A loaded module can be replaced under the same name | A module never changes; a release points names at hashes |
| Loader accepts compiler output on trust | Every module is validated before it can run |
| Line and literal chunks, compressed | One opaque Debug section; constants are RTF |
