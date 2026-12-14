# Contract 01 — Terms

**Status:** Merged
**Milestone:** M0
**Refines:** `specification.md` §5.2, §5.3, §10.1

A *term* is a value that RAVM bytecode can hold, send or store. This document fixes which terms exist, when two terms are equal, how any two terms are ordered, the size limits, and how terms are laid out in an actor's arena.

Sections 1–5 are **normative and permanent**: bytecode, messages and stored state depend on them. Section 6 (memory layout) is **internal**, and was kept as written by the M2 measurements: nothing outside a running shard can observe it, so it may change after the M2 benchmarks without breaking anything.

---

## 1. Term types

There are twelve types. Every term has exactly one.

| Type | Values | Notes |
|---|---|---|
| **Integer** | −2⁶³ … 2⁶³−1 | Signed 64-bit. No bignums (D12) |
| **Float** | Finite IEEE-754 binary64, excluding −0.0 | §1.1 |
| **Atom** | A name: 1–255 bytes of valid UTF-8 | §1.2 |
| **Reference** | A unique token | §1.3 |
| **Pid** | An actor's identity | §1.3 |
| **Capability** | Permission to use a host resource | §1.3 |
| **Closure** | A function plus captured terms | §1.4 |
| **Tuple** | Fixed sequence of 0–65,535 terms | |
| **Nil** | The empty list, written `[]` | One value |
| **List** | A non-empty list: a head term and a tail that is a List or Nil | §1.5 |
| **Map** | A set of key–value pairs with distinct keys | §1.6 |
| **Binary** | A sequence of bytes | §1.7 |

Deliberately absent:

- **Boolean.** `true` and `false` are atoms, as in Erlang.
- **Null.** There is no "no value" term. Nil is the empty list and nothing else. Libraries use an atom such as `none` by convention.
- **String.** Text is a Binary holding UTF-8. Whether a binary is valid UTF-8 is checked by a built-in, not by the type.

### 1.1 Floats

A Float is never NaN, never infinite and never −0.0.

- An operation whose IEEE-754 result is NaN or ±∞ raises `badarith`.
- An operation whose IEEE-754 result is −0.0 yields +0.0.
- A decoder that reads NaN, ±∞ or −0.0 rejects the input.

Consequence: two Floats are equal exactly when their 64 bits are equal, and every Float has one encoding. This also removes the only source of non-determinism in WebAssembly floating point (NaN bit patterns).

### 1.2 Atoms

- An atom is identified by its name. Two atoms are the same atom exactly when their names are byte-for-byte equal. No Unicode normalisation is applied.
- Inside a shard an atom is stored as an index into the shard's atom table. That index is never visible to bytecode and never leaves the shard: atoms travel as their names.
- The atoms `true`, `false`, `ok`, `error`, `normal`, `kill`, `killed`, `noproc`, `timeout`, `badarg`, `badarith`, `badmatch` and the other reasons defined in contract 05 are pre-registered in every shard.
- Bytecode cannot create an atom from a binary in v1. Atoms come only from module atom tables and from decoded messages (which are limited; contract 02).

### 1.3 Identity types: Reference, Pid, Capability

All three have the same shape: **(shard: u32, serial: u64)**.

- `shard` is the index of the shard that created the value, within its namespace. Identity terms do not cross namespaces in v1 (D11).
- `serial` is taken from a per-shard counter that **never repeats, including across restarts and evictions**. Each of the three types has its own counter. How the counter survives eviction is fixed in contract 05; the guarantee is fixed here.
- Serial 0 is never issued.

Therefore: a Reference is unique for all time within its namespace; a Pid is never reused for a different actor; a message to the Pid of an actor that no longer exists finds nothing.

This refines specification §10.1: a Pid carries **no incarnation number**. Because serials never repeat, a Pid from before a shard restart either still names the same durable actor or names nothing.

These terms are **unforgeable**: no instruction or built-in constructs one from integers or bytes. A Reference comes from `MAKE_REF`; a Pid from `SELF`, a spawn, or a received term; a Capability from a grant. Decoding one is allowed only from the shard's own storage and, for References and Pids, from the shard-to-shard channel; never from an external request (contract 02 §5).

Whether a Pid or Capability *currently names something* is not part of the term. Two Pids with the same shard and serial are equal whether or not the actor is alive.

### 1.4 Closures

A Closure is **(module: 32-byte module hash, function: u32 index, captured: 0–255 terms)**.

- Created only by `MAKE_CLOSURE`, which names a function in the executing module.
- The module hash, not the module name, is stored: a closure always runs the code it was created from, including after an upgrade.
- The captured terms are fixed at creation.

### 1.5 Lists

Lists are **always proper**: the tail of a List is a List or Nil. `CONS` raises `badarg` if the tail operand is any other type. (Erlang permits improper lists; RAVM does not. Every list therefore has a length and a simple encoding.)

### 1.6 Maps

- Keys and values are any terms. Keys are distinct under equality (§2).
- A map has no insertion order. Wherever its entries are observed in sequence — comparison, encoding, iteration built-ins — they appear in ascending key order (§3).
- Because 1 and 1.0 are not equal (§2), they are distinct keys.

### 1.7 Binaries

A Binary is a sequence of 0 or more bytes. There is no bit-level length in v1. A slice of a binary is a Binary; whether it shares storage with the original is not observable.

---

## 2. Equality

There is **one** equality relation. (Erlang has two, `==` and `=:=`; RAVM has only the exact one.)

Two terms are equal exactly when they have the same type and:

| Type | Equal when |
|---|---|
| Integer | Same value |
| Float | Same 64 bits |
| Atom | Same name |
| Reference, Pid, Capability | Same shard and same serial |
| Closure | Same module hash, same function index, same number of captured terms, each pair equal |
| Tuple | Same size, each pair of elements equal |
| Nil | Always |
| List | Heads equal and tails equal |
| Map | Same size, and for every key in one there is an equal key in the other with an equal value |
| Binary | Same length and same bytes |

An Integer is never equal to a Float: `1` and `1.0` are different terms.

Equality is what `EQ`, pattern-matching instructions, map key lookup and `RECEIVE_REF` use.

---

## 3. Total order

Any two terms can be compared. The order is total, and `compare(a, b) = equal` exactly when `a` and `b` are equal under §2.

### 3.1 Across types

```
Integer, Float  <  Atom  <  Reference  <  Closure  <  Capability  <  Pid
                <  Tuple  <  Map  <  Nil  <  List  <  Binary
```

Integer and Float share the first rank and are compared with each other by value (§3.3). This is Erlang's order, with Capability in the place of Erlang's port.

### 3.2 Within a type

| Type | Order |
|---|---|
| Integer | By value |
| Float | By value |
| Atom | By name, as unsigned bytes, lexicographic; a proper prefix comes first |
| Reference, Pid, Capability | By shard, then by serial |
| Closure | By module hash (unsigned bytes, lexicographic), then function index, then number of captured terms, then captured terms pairwise from first to last |
| Tuple | By size, then elements pairwise from first to last |
| Map | By size; then the two key sequences (each ascending) pairwise from first to last; then, if all keys are equal, the values pairwise in key order |
| List | Elements pairwise from first to last; if one list ends first, it is the smaller |
| Binary | As unsigned bytes, lexicographic; a proper prefix comes first |

"Pairwise" means: the first pair that is not equal decides.

### 3.3 Integer against Float

Compared by mathematical value, exactly — never by converting the integer to a float, which loses precision above 2⁵³.

To compare Integer `a` with Float `b`:

1. If `b ≥ 2⁶³`, then `a < b`.
2. If `b < −2⁶³`, then `a > b`.
3. Otherwise let `t` be `b` rounded toward zero. `t` fits in a signed 64-bit integer exactly.
   - If `a ≠ t`, the result is the comparison of `a` with `t`.
   - If `a = t`: when `b` has a fractional part, `a < b` if `b > 0` and `a > b` if `b < 0`.
   - If `a = t` and `b` has no fractional part, the values are numerically the same, and **the Integer is the smaller**.

The last rule keeps the order total and consistent with §2: `1 < 1.0`, and neither equals the other.

### 3.4 Where the order is used

`LT`, `GT`, the order of map entries, the canonical encoding of maps (contract 02), and sorting built-ins. Nothing in RAVM depends on any other ordering — in particular not on atom table indices, arena addresses or hash values.

---

## 4. Immutability

Restating specification §5.3 as requirements:

1. No instruction, built-in or host call changes an existing term.
2. A term can only contain terms that existed before it was created. So no term contains itself, directly or indirectly, and every term is a finite tree (with possible sharing of subtrees).
3. Whether two equal subterms share storage is never observable. There is no identity comparison, only equality.

---

## 5. Limits (v1)

| Limit | Value | When exceeded |
|---|---|---|
| Integer range | −2⁶³ … 2⁶³−1 | `badarith` |
| Atom name | 1–255 bytes, valid UTF-8 | Module or message rejected |
| Tuple size | 65,535 elements | `system_limit` |
| Closure captured terms | 255 | Module rejected by the validator |
| Map size | 2³²−1 entries | `system_limit` |
| Binary length | 2³²−1 bytes | `system_limit` |
| List length | None, beyond memory | — |
| Nesting depth | None, in memory or encoded | — |
| Encoded size | The limit of the use: message size or persisted state size (values in contract 02) | See below |
| Total size of an actor's terms | The actor's arena limit | Actor exits with `heap_limit` |

In practice the arena limit is reached long before the map and binary limits. The limits exist so that every length fits a fixed-width field.

There is deliberately no nesting limit: depth alone never makes a term impossible to encode.

**Encoded size is limited, and it is not the same as size in memory.** The encoded form of a term is a tree: a subterm that is shared in memory is written out once for every place it occurs (§4 rule 3: sharing is not observable, so it is not preserved). A term built by repeatedly pairing a term with itself occupies a few words in an arena and doubles in encoded size at each level. So a term that fits in memory is **not** guaranteed to fit an encoded-size limit.

When encoding a term would exceed the limit that applies, the outcome is defined:

| Use | Outcome |
|---|---|
| Sending a message | The send raises `system_limit` in the sender |
| Persisting a durable actor's state at the end of a turn | The turn is aborted and the actor exits with reason `system_limit` |

The encoder must detect the excess by counting as it goes, and stop; it must not first materialise the oversized output. The same expansion applies to copying a term into another actor's arena, where the receiver-side limits of contract 05 apply.

Because nesting depth is unlimited, **every operation that walks a term — equality, comparison, copying, encoding, decoding, collection — must use an explicit work stack, never native recursion**, and must charge reductions in proportion to the work and be able to stop and resume (specification §9.4).

---

## 6. Memory layout (internal)

This section describes how the reference implementation is expected to lay terms out in an arena. It is **not observable** from bytecode, from messages or from storage: continuations and messages use the encoded form of contract 02, never this layout. It can therefore be changed without a format version change. It was provisional until the M2 benchmarks, which kept it (`../calibration.md` §6).

### 6.1 Words

A term is one 64-bit word. An arena is an array of 64-bit words; a *pointer* is a word index into the owning actor's arena, never a machine address.

The low 3 bits of a word are its tag:

| Tag | Meaning | Upper 61 bits |
|---|---|---|
| `000` | Not a term: the header of a boxed object (§6.2), or an all-zero word | — |
| `001` | Small integer | Signed value, −2⁶⁰ … 2⁶⁰−1 |
| `010` | Atom | Atom table index |
| `011` | Nil | Zero |
| `100` | List | Pointer to a 2-word cell: head, tail |
| `101` | Boxed | Pointer to a header word |
| `110` | Local Pid | Serial, when the Pid belongs to this shard and the serial is below 2⁶¹ |
| `111` | Forwarding pointer | Used only by the collector, during a collection |

A zeroed word is never a valid term, so uninitialised memory is detected rather than misread.

A Pid of another shard, or one whose serial does not fit 61 bits, is a boxed object.

### 6.2 Boxed objects

A boxed object starts with a header word. Its low 3 bits are the tag `000`, the next 8 bits are the kind (never zero) and the upper 53 bits are the length.

The tag is what lets the collector walk an arena from one end to the other: a list cell has no header and holds two terms, so every word it meets is either a term or, with tag `000`, the header of an object whose size the header gives.

| Kind | Length field | Following words |
|---|---|---|
| Integer (outside the small range) | — | 1: the `i64` |
| Float | — | 1: the `f64` bits |
| Tuple | Element count | One term per element |
| Map | Entry count | Keys in ascending order, then values in the same order |
| Binary | Byte length | Bytes, eight to a word with the first byte lowest, padded to a whole word |
| Closure | Captured count | 4 words of module hash, 1 word of function index, then captured terms |
| Reference, Pid, Capability | — | 2: shard, serial |

The words after a header that are not terms (an integer, a float's bits, a binary's bytes, a hash, a function index, a shard and serial) are plain 64-bit values with no tag. The kind says which words those are.

A small map is the flat sorted layout above; lookup is a binary search. A hash-trie form for large maps is a later optimisation behind the same semantics.

### 6.3 Invariants the collector relies on

- An arena is divided into regions by age (at least: before the current turn, and the current turn). No word in an older region points into a newer region. This is §4 rule 2, expressed in the layout. Within the region it is copying, the collector may place objects in any order.
- The pre-turn region of an arena is never written during a turn (specification §7.4).
- A collection copies only objects of the region it collects, and writes only there: a forwarding word (tag `111`) replaces the first word of each object it has copied, so that every reference to the object is given the same copy. Sharing inside a term is therefore kept, and a term never grows by being collected.
- A collection walks its copies from one end to the other instead of keeping a work stack, so its extra memory does not depend on how deep terms are.

### 6.3.1 Pointers are checked

Beside the words, an arena keeps one bit per word that is set where an object begins (a header, or the head of a list cell). A pointer is followed only if its bit is set and the word there has the right shape. So an index into the middle of an object, such as the bytes of a binary, is recognised as invalid instead of being read as a term.

This does not identify the arena a pointer came from: a pointer holds an index, not an arena. A word taken from another arena is either invalid here or names some whole object of this arena, possibly the wrong one. What is guaranteed is that every pointer that is followed leads to a complete, well-formed object, so terms remain finite trees whatever words a caller supplies. The cost is 1/64 of the arena's size and, as measured in M2, at most a few percent of time on work that follows many pointers (`../calibration.md` §6). It stays.

### 6.4 Alternatives

| Alternative | Possible gain | Cost |
|---|---|---|
| NaN-boxing (floats immediate) | No allocation for floats | Fewer tag bits; pointers and integers narrower |
| 16-byte Rust enum per term | Simplest code | Twice the memory per term |
| 32-bit words with a separate large-object area | Half the memory | Small integers limited to about 29 bits |

These were to be measured in M2. They were not built: the layout above was measured on its own, found fast and compact enough, and kept (`../calibration.md` §6). They remain open, since the layout can change without a format change.

---

## 7. Differences from Erlang, in one place

| Erlang | RAVM |
|---|---|
| Arbitrary-precision integers | 64-bit, overflow raises |
| `==` and `=:=` | One exact equality |
| −0.0 is a distinct float | −0.0 does not exist |
| Improper lists | Not allowed |
| Bitstrings | Whole bytes only |
| Ports | Capabilities |
| `list_to_pid`, `binary_to_term` on any data | Identity terms are unforgeable |
| `list_to_atom` | No atom creation from data in v1 |
