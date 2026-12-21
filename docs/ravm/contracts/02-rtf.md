# Contract 02 — RTF, the canonical term format

**Status:** Merged
**Milestone:** RAVM M0
**Refines:** `specification.md` §5.4
**Depends on:** contract 01 (terms)

RTF is the one byte encoding of terms. It is used for messages between shards, for persisted actor state, for requests from outside, and for constants in modules. This document fixes the bytes, the rule that makes the encoding unique, what a decoder must reject, which term types each kind of input may contain, and the size limits.

---

## 1. Properties

RTF guarantees three things. Sections 2–6 exist to make them true.

1. **Unique.** Every term has exactly one encoding. Two terms are equal (contract 01 §2) exactly when their encodings are byte-for-byte equal.
2. **Strict.** A decoder accepts a byte string only if it is the encoding of some term. So for every accepted input `b`, `encode(decode(b)) = b`.
3. **Safe to decode.** For an input of `N` bytes, whatever it contains, decoding uses memory bounded by a constant multiple of `N` and work bounded by a constant multiple of `N × log₂ N`. All of that work is charged in reductions (§7).

What RTF does **not** promise: the byte order of two encodings says nothing about the term order of contract 01 §3. To order terms, decode and compare.

---

## 2. Primitives

| Name | Encoding |
|---|---|
| `u8` | One byte |
| `uleb` | Unsigned LEB128: 7 bits per byte, least significant group first, high bit set on every byte except the last. **Must be minimal**: the last byte is not `0x00` unless the value is 0 and the encoding is the single byte `0x00` |
| `bytes(n)` | `n` raw bytes |

A `uleb` has a stated maximum (32 or 64 bits) wherever it is used. A value that does not fit, or an encoding longer than that maximum needs (5 bytes for 32 bits, 10 bytes for 64 bits), is rejected.

---

## 3. Term encoding

A term is a one-byte tag followed by the fields of its type.

| Tag | Type | Fields after the tag |
|---|---|---|
| `0x01` | Integer | `uleb` (64-bit) of the zigzag value: `(n << 1) XOR (n >> 63)`, with `>>` arithmetic |
| `0x02` | Float | `bytes(8)`: the IEEE-754 binary64 bits, little-endian |
| `0x03` | Atom | `u8` length `L`, 1–255; `bytes(L)` of UTF-8 |
| `0x04` | Reference | `uleb` (32-bit) shard; `uleb` (64-bit) serial |
| `0x05` | Pid | `uleb` (32-bit) shard; `uleb` (64-bit) serial |
| `0x06` | Capability | `uleb` (32-bit) shard; `uleb` (64-bit) serial |
| `0x07` | Closure | `bytes(32)` module hash; `uleb` (32-bit) function index; `u8` captured count `C`; `C` terms |
| `0x08` | Tuple | `uleb` (32-bit) count `N`, 0–65,535; `N` terms |
| `0x09` | Nil | Nothing |
| `0x0A` | List | `uleb` (64-bit) count `N`, at least 1; `N` terms, first element first |
| `0x0B` | Map | `uleb` (32-bit) count `N`; `N` pairs, each a key term then a value term, in ascending key order |
| `0x0C` | Binary | `uleb` (32-bit) length `L`; `bytes(L)` |

Tags `0x00` and `0x0D`–`0xFF` are not assigned. `0x00` will never be assigned, so a zero-filled buffer is never a term.

A List is written as a count and its elements, not as nested cells. This is possible because lists are always proper (contract 01 §1.5), and it means a long list does not nest.

### 3.1 Document

A **document** is what is actually stored or transmitted:

```
document = version:u8  term
```

- `version` is `0x01` for this contract.
- A document contains exactly one term and nothing after it.
- Terms nested inside a term carry no version byte.

A later version of RTF gets a new version byte. A decoder rejects versions it does not implement; a runtime release states which versions it reads.

### 3.2 Examples

| Term | Document bytes (hex) |
|---|---|
| `0` | `01 01 00` |
| `1` | `01 01 02` |
| `-1` | `01 01 01` |
| `300` | `01 01 D8 04` |
| `1.5` | `01 02 00 00 00 00 00 00 F8 3F` |
| `ok` | `01 03 02 6F 6B` |
| `[]` | `01 09` |
| `{ok, 1}` | `01 08 02 03 02 6F 6B 01 02` |
| `[1, 2, 3]` | `01 0A 03 01 02 01 04 01 06` |
| `#{a => 1}` | `01 0B 01 03 01 61 01 02` |
| Binary `"hi"` | `01 0C 02 68 69` |
| Pid, shard 3, serial 300 | `01 05 03 AC 02` |

These are conformance vectors: the M1 test suite must contain each of them, in both directions.

---

## 4. What makes the encoding unique

An encoder must produce, and a decoder must require, all of the following. A decoder that meets an input violating any of them rejects it.

| Rule | Rejected otherwise as |
|---|---|
| Every `uleb` is minimal and within its width | `non_canonical` / `out_of_range` |
| A Float is finite and is not −0.0 | `bad_float` |
| An Atom's length is 1–255 and its bytes are valid UTF-8 | `bad_atom` |
| A Reference, Pid or Capability serial is not 0 | `bad_serial` |
| A Tuple count is at most 65,535 | `out_of_range` |
| A List count is at least 1 (the empty list is Nil, tag `0x09`) | `non_canonical` |
| Map keys are in **strictly ascending** term order (contract 01 §3). This also excludes duplicate keys | `non_canonical` |
| The tag is assigned | `bad_tag` |
| The document version is implemented | `bad_version` |
| The input does not end before the term is complete | `truncated` |
| Nothing follows the term in a document | `trailing_bytes` |

Map keys are ordered by the **term** order, not by comparing their encoded bytes. A decoder therefore compares each key with the one before it; that comparison is part of the charged cost of decoding (§7).

This is why the work bound in §1 is `N × log₂ N` and not `N`. Comparing two adjacent keys costs at most the size of the smaller one, so one map costs at most its own size. But a key can itself contain a map whose keys are compared, and so on. A map needs at least two keys before any comparison happens, so each level of maps-inside-keys at least doubles the bytes involved: there can be at most `log₂ N` such levels, and each byte is compared at most once per level. An implementation may do better; it must not do worse.

---

## 5. Contexts: which types an input may contain

A decoder is always invoked for a **context**, which says where the bytes came from. The context decides which term types are allowed. A type that is not allowed is rejected as `forbidden_type`, wherever it appears in the term.

| Type | Storage | Channel | External | Constant |
|---|---|---|---|---|
| Integer, Float, Tuple, Nil, List, Map, Binary | Yes | Yes | Yes | Yes |
| Atom | Yes | Yes | Known atoms only | Yes |
| Reference, Pid | Yes | Yes | No | No |
| Closure | Yes | Yes | No | No |
| Capability | Yes | No | No | No |

| Context | The bytes come from |
|---|---|
| **Storage** | This shard's own SQLite or R2 objects: persisted actor state, durable mailboxes, timers |
| **Channel** | Another shard of the same namespace, over the authenticated shard channel (specification §10.2) |
| **External** | Outside the cluster, through the gateway |
| **Constant** | A module's constant pool |

Reasons:

- **External input cannot forge identity.** No Reference, Pid, Capability or Closure can enter from outside, so the unforgeability rule of contract 01 §1.3 holds at the boundary. An outside caller addresses an actor by name through the gateway, never by presenting a Pid.
- **External input cannot grow the atom table.** In the External context an atom is accepted only if the shard already knows it (it is pre-registered or appears in a loaded module); otherwise the document is rejected as `unknown_atom`. Outside callers can therefore never exhaust the table.
- **Capabilities do not cross shards in v1.** A Capability names an entry in the issuing shard's capability table. How a capability may be delegated to another shard is decided with host calls in M8; until then the Channel context rejects it.
- **Constants are plain data.** A closure cannot be a constant, because it would have to contain the hash of the module that contains it.

### 5.1 The same rules on the sending side

An encoder is also given the context it is encoding for, and refuses a term containing a type that context forbids. For a message this happens at the `SEND` instruction:

| Situation | Result |
|---|---|
| `SEND` to an actor in another shard, and the message contains a Capability | `SEND` raises `badarg` |
| `SEND` to an actor in the same shard | Any term is allowed |

A message can break this rule and the size limit of §6 at once. The encoder walks the term in encoding order (the order of the bytes of §3) and reports the **first** violation it reaches: `badarg` if a forbidden type's tag would be written while the size is still within the limit, `system_limit` if the limit is passed first. The encoder stops there; it never walks past the size limit looking for a forbidden type.

This is the one place where sending depends on where the receiver lives. It is accepted for v1 and removed when capability delegation is defined.

### 5.2 Closures and their modules

Decoding a Closure does **not** check that its module is available. The module is resolved when the closure is called (contract 05). This refines specification §5.4, which said a closure with an unloadable module is rejected on arrival: decoding must not depend on fetching a module.

---

## 6. Size limits

### 6.1 Encoded size

`size(t)` is the number of bytes in the encoding of term `t` under §3, not counting the document's version byte. Shared subterms count once per occurrence (contract 01 §5).

**Every limit in this section is a limit on `size(t)`**, with one exception: `max_state_bytes` is a limit on the length of a whole persisted continuation, its frames and all their terms (contract 06 §4.2). It is checked where a continuation is written and never where one is read (contract 06 §4.3, §4.5), so §6.3 does not apply to it; its measure is every byte of the continuation, the version bytes included, and only the encoder checks it. For the other limits encoders and decoders use the same measure: a document is within a limit exactly when its length minus the one version byte is at most the limit. So a term that an encoder accepts is never rejected for size by a decoder using the same limit.

### 6.2 Limits by use

| Parameter | Applies to | Default |
|---|---|---|
| `max_message_bytes` | One message: `SEND`, an external request, a host-call result | 1 MiB (1,048,576) |
| `max_state_bytes` | One actor's persisted continuation: the length of all of it, frames and terms, not `size` of one term (contract 06 §4.2) | 8 MiB |
| `max_atoms` | Atoms in one shard's atom table | 65,536 |

The parameters are set per namespace. The defaults were **Proposed** until the Cloudflare measurements of M6a, which **confirmed** them (specification §18). A row of a Durable Object takes 8 MiB (fact 1) and a call between two takes 32 MiB (fact 7): a message of 1 MiB is within both, with the room a batch of messages needs, and a continuation of 8 MiB is stored in chunks of 1 MiB (contract 06 §5.4), a size that was kept because a row costs the same whatever it holds (fact 11). No measurement bore on `max_atoms`, which stays. The behaviour below is fixed regardless of the values.

Module constants are limited by the module size limits of contract 03.

### 6.3 What happens at a limit

| Event | Result |
|---|---|
| `SEND` of a term with `size(t) > max_message_bytes` | `SEND` raises `system_limit`, unless a forbidden type is reached first (§5.1). The size check is the same whether the receiver is in this shard or another |
| A durable actor's continuation exceeds `max_state_bytes` at the end of a turn | The turn is aborted and the actor exits with reason `system_limit` (contract 01 §5) |
| A document whose term part (its length minus the version byte) exceeds the limit for its use is presented to a decoder | Rejected as `too_large`, before any of it is decoded |
| Decoding would add an atom when the table already holds `max_atoms` | Rejected as `atom_limit` |

An encoder measures by counting as it goes and stops as soon as the limit is passed. It never builds an oversized output first.

What the *caller* of a decoder does with a rejection — drop the message, answer the outside request with an error, mark stored state as corrupt — belongs to the caller's contract (05 for messages and state, the gateway for external requests).

---

## 7. Decoder requirements

A decoder is a security boundary: its input may be chosen by an attacker. Beyond producing the right term, it must:

1. **Check before allocating.** A declared count or length is compared with the bytes remaining before anything is reserved for it. Every term occupies at least 1 byte, every map pair at least 2, and a binary of length `L` exactly `L`; a count that cannot fit in the remaining input is rejected as `truncated` at once.
2. **Use an explicit work stack**, never native recursion (contract 01 §5). Nesting depth is limited only by the document length, so the work stack is at most proportional to the input.
3. **Charge and resume.** Decoding charges reductions in proportion to the bytes consumed and the key comparisons made, and can stop when the budget runs out and continue in a later slice (specification §9.4). This requirement applies to the decoder that runs inside a shard on behalf of an actor (the arena decoder of `ravm-core`). A toolchain decoder that runs outside the scheduler may decode in one call; it must still accept and reject exactly the same inputs.
4. **Respect the destination arena.** Decoding into an actor's arena is subject to that arena's limit. Exceeding it is not a decoding error; it is reported as `heap_limit` to the caller.
5. **Leave no trace on rejection.** A rejected document changes nothing: no term is delivered, and **no atom from it is added to the atom table**. New atoms are registered only after the whole document has been accepted. Registering them is itself work that is charged and can be cut (requirement 3). If other decoders fill the table during such a cut, the document ends with `atom_limit` although it was accepted, and the atoms registered before the cut stay; the arena is left without a trace as for any rejection.
6. **Never panic.** Every malformed input produces one of the errors of §8.

---

## 8. Decode errors

A decoder reports exactly one of these. `too_large` is decided first, from the document's length alone, before any byte is examined; an oversized document is `too_large` even if its version byte or contents are also invalid. Otherwise the decoder reports the first violation it meets in input order.

| Error | Meaning |
|---|---|
| `too_large` | The document's term part exceeds the size limit for its use (§6.1) |
| `bad_version` | Unknown document version byte |
| `truncated` | The input ends early, or a count or length cannot fit in what remains |
| `bad_tag` | An unassigned tag |
| `non_canonical` | A non-minimal `uleb`, a List with count 0, or Map keys not strictly ascending |
| `out_of_range` | A value too large for its field: `uleb` width, tuple count |
| `bad_float` | NaN, an infinity, or −0.0 |
| `bad_atom` | Atom length 0, or bytes that are not valid UTF-8 |
| `bad_serial` | Serial 0 |
| `forbidden_type` | A type the context does not allow |
| `unknown_atom` | External context: an atom the shard does not already know |
| `atom_limit` | The atom table is full |
| `trailing_bytes` | Bytes remain after the term |

These names are for logs, tests and gateway responses. They are not terms that bytecode receives; how a rejection surfaces to an actor, if at all, is defined in contract 05.

---

## 9. Differences from Erlang's external term format

| Erlang ETF | RTF |
|---|---|
| Several encodings for the same term (small/large tuple, integer widths, compressed) | Exactly one |
| Decoder accepts non-minimal forms | Decoder rejects them |
| Map entries in any order | Strictly ascending keys |
| `binary_to_term` can create atoms, pids and funs from any bytes unless `safe` is passed | Allowed types fixed per context; outside input can create none of them |
| Atom cache, distribution header | None |
| Improper lists, bit strings, bignums | Do not exist |

---

## 10. The JSON form

The gateway (`specification.md` §10.7) takes requests from outside as JSON, and gives answers as JSON; so will the WebSockets of #123. The JSON form is a second encoding of the terms of §3, for a text. It is not RTF: a request is decoded from it and encoded to RTF, and an answer is decoded from RTF and encoded to it. What is not in this form is refused, not approximated.

| Term | JSON |
|---|---|
| Integer | a number that is a safe integer, or `{"integer": "−123…"}` for any 64-bit integer, in decimal |
| Binary | a string, as its UTF-8 bytes; `{"bytes": "ff00"}` for bytes that are not text, in hexadecimal |
| Atom | `{"atom": "name"}`, 1 to 255 bytes of UTF-8 |
| Tuple | `{"tuple": [terms]}`, at most 65,535 elements |
| Nil | `[]` |
| List | an array of terms, with at least one element |
| Float | `{"float": 1.5}`: a JSON number that is finite and is not −0.0 (§4) |
| Map | `{"map": [[key, value], …]}`. In a request the pairs come in any order, and no key twice; in an answer they are in the order of the document |
| Pid, reference, capability, closure | refused in a request (§5). In an answer, `{"pid": {"shard": 1, "serial": "2"}}`, and the same for the others, with a closure as `{"closure": {"module": "hex", "index": 3, "captured": [terms]}}` |

A string is a binary, and a binary that is valid UTF-8 is written as a string. So `"hi"` and `{"bytes": "6869"}` are the same term, and the decoder gives the first. A JSON number that is not a safe integer is refused, not rounded.

A float is always in its object: a bare number is an integer, so `1` is the integer and `{"float": 1}` the float, and `1.5` alone is refused. JSON has no NaN and no infinity, and −0.0 is no term (§4): `{"float": -0}` is refused.

The pairs of a map need no order in a request: who writes JSON has the keys and not the order of terms (contract 01 §3). The gateway puts the pairs in that order, which the document needs (§4), and refuses a map that has a key twice, since neither value is the one that was meant. Keys are equal as terms are (contract 01 §2): `1` and `{"float": 1}` are two keys, `"a"` and `{"bytes": "61"}` one. A map in an answer has its pairs in ascending order of the keys, so what was given comes back in that order.

A request that is not in this form, or holds a term that is refused (also an atom the shard does not know, §5), is an error of the request (400, `bad_term`), and nothing is sent. A term of more than 1 MiB (§6.2) is refused as too large (413).

The conformance vectors of §3.2 hold in both directions for the forms that have one: `scripts/terms.mjs` in `cloudflare/runtime` checks them.
