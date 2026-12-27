# Contract 04 — Instructions

**Status:** Merged
**Milestone:** RAVM M0
**Refines:** `specification.md` §5.1, §5.5, §5.7
**Depends on:** contracts 01 (terms), 02 (RTF), 03 (module format)

This document fixes every instruction of format version 1: its opcode, its operands, what it does to the operand stack, which errors it raises, and its cost class. It also fixes the code validation that every function body must pass (phase 2 of contract 03 §5).

What the actor instructions *mean* — turns, effects, signals, handlers — is contract 05. Here they have an encoding, a stack effect and the errors they raise at once.

---

## 1. Machine model

- Each call has a **frame**: `arity + locals` slots (contract 03 §2.6) and an operand stack of at most `max_stack` terms.
- On entry, slots `0 … arity−1` hold the arguments, first argument in slot 0. **Every other slot holds Nil.** A slot can be read at any time; there is no unassigned slot.
- Slots and the operand stack hold terms. Terms are dynamically typed: an instruction given an operand of the wrong type raises the error stated for it.
- An instruction is one opcode byte followed by its operands. Instructions run in order unless one transfers control.
- All indices and positions are **zero-based**: tuple elements, binary offsets, slots, table indices.

### 1.1 Operand encodings

| Kind | Encoding | Meaning |
|---|---|---|
| `slot` | `uleb` | Frame slot, less than `arity + locals` |
| `atom`, `const`, `func`, `import`, `host` | `uleb` | Index into that table of the module |
| `count` | `uleb` | A number of items; its limit is stated per instruction |
| `label` | `uleb` | Byte offset of an instruction within this function's `code` |
| `int` | `uleb` (64-bit) of the zigzag value | An Integer, encoded as in contract 02 §3 |
| `class` | `u8` | `0` = `error`, `1` = `exit`, `2` = `throw`. Any other value is rejected by the validator |

Every `uleb` must be minimal and, unless stated, 32-bit.

### 1.2 Notation

Stack effects are written `before → after`, top of stack on the right. `a b → c` pops `b`, then `a`, and pushes `c`. "Raises `X`" means an error of class `error` with reason the atom `X` (contract 05).

### 1.3 Cost classes

The reduction numbers are in specification §9.3, as calibrated in M2. The contract fixes each instruction's class.

| Class | Charge | Must be resumable |
|---|---|---|
| **S** — simple | A fixed small amount | No |
| **A** — allocating | Fixed, plus an amount proportional to the words allocated | No |
| **W** — walking | Proportional to the work actually done, which depends on the size of the operands | **Yes** (specification §9.4) |

A class W instruction that runs out of budget stops, leaves its operands on the stack, records its progress in the frame, and continues in a later slice. No other actor can observe the difference. When it continues it is charged only for the work still to do, not a second time for the instruction, so an instruction completes under any positive budget per slice, however small.

---

## 2. Instructions

Opcodes not listed are unassigned and rejected by the validator. `0x00` will never be assigned.

### 2.1 Stack and locals

| Op | Name | Operands | Stack | Cost |
|---|---|---|---|---|
| `0x01` | `NIL` | | `→ []` | S |
| `0x02` | `INT` | `int` | `→ n` | S |
| `0x03` | `ATOM` | `atom` | `→ a` | S |
| `0x04` | `CONST` | `const` | `→ t` | A |
| `0x05` | `DUP` | | `a → a a` | S |
| `0x06` | `POP` | | `a →` | S |
| `0x07` | `SWAP` | | `a b → b a` | S |
| `0x08` | `LOAD_LOCAL` | `slot` | `→ t` | S |
| `0x09` | `STORE_LOCAL` | `slot` | `t →` | S |

None raises. There are no `TRUE` or `FALSE` instructions: booleans are the atoms `true` and `false`, pushed with `ATOM`. `INT` can push any Integer; an integer outside the immediate range of the memory layout allocates, which is not observable.

`CONST` pushes the constant as a term in the actor's arena. An implementation may share one copy among uses; that is not observable.

### 2.2 Arithmetic

| Op | Name | Stack | Raises | Cost |
|---|---|---|---|---|
| `0x10` | `ADD` | `a b → a+b` | `badarith` | S |
| `0x11` | `SUB` | `a b → a−b` | `badarith` | S |
| `0x12` | `MUL` | `a b → a×b` | `badarith` | S |
| `0x13` | `DIV` | `a b → a÷b` | `badarith` | S |
| `0x14` | `REM` | `a b → a rem b` | `badarith` | S |
| `0x15` | `NEG` | `a → −a` | `badarith` | S |
| `0x16` | `INT_TO_FLOAT` | `i → f` | `badarith` | S |
| `0x17` | `FLOAT_TO_INT` | `f → i` | `badarith` | S |
| `0x18` | `BAND` | `a b → a and b` | `badarith` | S |
| `0x19` | `BOR` | `a b → a or b` | `badarith` | S |
| `0x1A` | `BXOR` | `a b → a xor b` | `badarith` | S |
| `0x1B` | `BNOT` | `a → not a` | `badarith` | S |
| `0x1C` | `BSL` | `a n → a shl n` | `badarith` | S |
| `0x1D` | `BSR` | `a n → a shr n` | `badarith` | S |

Rules:

- `ADD`, `SUB`, `MUL`, `DIV`, `NEG` accept two Integers or two Floats (one for `NEG`). **Mixing an Integer with a Float raises `badarith`**; there is no implicit conversion. Any other type raises `badarith`.
- Integer results that do not fit 64 bits raise `badarith`. This includes `−2⁶³ ÷ −1` and `NEG` of `−2⁶³`.
- Integer `DIV` rounds toward zero. Division by zero raises `badarith`, for Integers and Floats.
- Float results follow IEEE-754 round-to-nearest-even, then contract 01 §1.1: NaN or infinity raises `badarith`; −0.0 becomes +0.0.
- `REM` takes Integers only. The result has the sign of the dividend; `REM` by zero raises `badarith`; `−2⁶³ rem −1` is `0`.
- `INT_TO_FLOAT` gives the nearest Float (round-to-nearest-even). `FLOAT_TO_INT` rounds toward zero and raises `badarith` if the result does not fit 64 bits.
- The bitwise instructions take Integers only and treat them as 64-bit two's complement. For `BSL` and `BSR` the shift count `n` must be 0–63, otherwise `badarith`. `BSR` is an arithmetic shift. `BSL` raises `badarith` if the mathematical result `a × 2ⁿ` does not fit 64 bits.

### 2.3 Comparison

| Op | Name | Stack | Raises | Cost |
|---|---|---|---|---|
| `0x20` | `EQ` | `a b → bool` | — | W |
| `0x21` | `NE` | `a b → bool` | — | W |
| `0x22` | `LT` | `a b → bool` | — | W |
| `0x23` | `LE` | `a b → bool` | — | W |
| `0x24` | `GT` | `a b → bool` | — | W |
| `0x25` | `GE` | `a b → bool` | — | W |
| `0x26` | `NOT` | `bool → bool` | `badarg` | S |

`EQ` and `NE` use the equality of contract 01 §2; the others use the total order of contract 01 §3, so any two terms can be compared and none of them raises. `bool` is the atom `true` or `false`. `NOT` raises `badarg` for any other operand.

### 2.4 Construction

| Op | Name | Operands | Stack | Raises | Cost |
|---|---|---|---|---|---|
| `0x30` | `MAKE_TUPLE` | `count` n | `e₀ … eₙ₋₁ → tuple` | — | A |
| `0x31` | `CONS` | | `head tail → list` | `badarg` | A |
| `0x32` | `MAKE_MAP` | `count` n | `k₀ v₀ … kₙ₋₁ vₙ₋₁ → map` | — | W |
| `0x33` | `MAP_PUT` | | `map k v → map` | `badarg`, `system_limit` | W |
| `0x34` | `MAP_REMOVE` | | `map k → map` | `badarg` | W |
| `0x35` | `SET_ELEMENT` | `count` i | `tuple v → tuple` | `badarg` | A |
| `0x36` | `BINARY_CONCAT` | | `b₁ b₂ → binary` | `badarg`, `system_limit` | W |
| `0x37` | `BINARY_FROM_LIST` | | `list → binary` | `badarg`, `system_limit` | W |
| `0x38` | `MAKE_CLOSURE` | `func` f, `count` c | `t₀ … t꜀₋₁ → closure` | — | A |
| `0x39` | `ATOM_TO_BINARY` | | `atom → binary` | `badarg` | A |
| `0x3A` | `MAP_FROM_LIST` | | `list → map` | `badarg`, `system_limit` | W |

- `MAKE_TUPLE`: n is 0–65,535. Element 0 is the value pushed first.
- `CONS` raises `badarg` unless `tail` is a List or Nil (contract 01 §1.5).
- `MAKE_MAP`: n pairs, n at most 32,767. If two keys are equal, the pair pushed later wins. The pairs may be in any order; sorting them is part of the instruction's charge (in the order of n·log n key comparisons). While it runs, the sort uses eight bytes per pair outside the actor's memory, at most 256 KiB; a comparison of nested keys additionally uses scratch in proportion to their depth, as every comparison does.
- `MAP_PUT` adds or replaces one entry. `MAP_REMOVE` removes the entry if present and otherwise returns an equal map. Both raise `badarg` if the first operand is not a Map.
- `SET_ELEMENT` returns a tuple equal to the operand except at index `i`. Raises `badarg` if the operand is not a Tuple or `i` is not less than its size.
- `BINARY_CONCAT` raises `badarg` unless both operands are Binaries.
- `BINARY_FROM_LIST` takes a list of Integers 0–255 and gives the binary of those bytes, first element first. Any other element raises `badarg`. Nil gives the empty binary.
- `MAP_FROM_LIST` takes a list of Tuples of two elements, each a key and its value, and gives the map of them. If two keys are equal, the pair later in the list wins. Nil gives the empty map. Anything else raises `badarg`: an operand that is not a list, a list that does not end in Nil, an element that is not a Tuple of two. The pairs may be in any order, and sorting them is charged as for `MAKE_MAP`; there is no limit of 32,767. While it runs it uses 24 bytes per pair outside the actor's memory: sixteen to lay the pairs side by side and the eight of the sort. The list is passed twice, first to check and count it, so that this room is taken once and never moved. It is the inverse of `MAP_TO_LIST` (§2.5), and the way to make a map of a size that is not known when the code is written: with `MAP_PUT` alone each entry costs a copy of the map (added in M4, issue #74).
- `MAKE_CLOSURE` captures `c` terms, the first pushed being the first captured. The validator requires `c ≤ 255` and `c ≤` the arity of function `f` (§3).
- `ATOM_TO_BINARY` gives the atom's name as UTF-8 bytes. There is no instruction in the other direction (contract 01 §1.2).
- `system_limit` is raised when the result would exceed a limit of contract 01 §5.

No instruction in this group, or anywhere, changes an existing term: each returns a new one (contract 01 §4).

### 2.5 Access

| Op | Name | Operands | Stack | Raises | Cost |
|---|---|---|---|---|---|
| `0x40` | `SIZE` | | `t → n` | `badarg` | S |
| `0x41` | `LENGTH` | | `list → n` | `badarg` | W |
| `0x42` | `GET_ELEMENT` | `count` i | `tuple → e` | `badarg` | S |
| `0x43` | `ELEMENT` | | `tuple i → e` | `badarg` | S |
| `0x44` | `HEAD` | | `list → head` | `badarg` | S |
| `0x45` | `TAIL` | | `list → tail` | `badarg` | S |
| `0x46` | `MAP_GET` | `label` L | `map k → v`, or `map k →` and jump to L | `badarg` | W |
| `0x47` | `MAP_TO_LIST` | | `map → list` | `badarg` | W |
| `0x48` | `BINARY_SLICE` | | `binary start len → binary` | `badarg` | W |
| `0x49` | `BINARY_AT` | | `binary i → byte` | `badarg` | S |

- `SIZE` gives the element count of a Tuple, the entry count of a Map, or the byte length of a Binary. Any other type, including a list, raises `badarg`. The length of a list is `LENGTH`, which accepts Nil (giving 0).
- `GET_ELEMENT` takes the index as an operand; `ELEMENT` takes it from the stack. Both raise `badarg` if the term is not a Tuple or the index is not an Integer from 0 to size−1.
- `HEAD` and `TAIL` raise `badarg` for anything that is not a List. Nil is not a List.
- `MAP_GET`: if the key is present its value is pushed and execution continues with the next instruction. If absent, nothing is pushed and control goes to `L`. `badarg` if the first operand is not a Map. A missing key is not an error.
- `MAP_TO_LIST` gives a list of `{key, value}` tuples in ascending key order.
- `BINARY_SLICE` gives bytes `start … start+len−1`. Raises `badarg` unless `start` and `len` are non-negative Integers with `start + len ≤` the binary's length.
- `BINARY_AT` gives the byte at index `i` as an Integer 0–255, or raises `badarg`.

### 2.6 Type tests and switches

Every test pops one term and pushes nothing. If the test holds, execution continues with the next instruction; if not, control goes to `L`. None raises.

| Op | Name | Operands | Holds when the term is |
|---|---|---|---|
| `0x50` | `IS_INT` | `label` L | An Integer |
| `0x51` | `IS_FLOAT` | `label` L | A Float |
| `0x52` | `IS_ATOM` | `label` L | An Atom |
| `0x53` | `IS_NIL` | `label` L | Nil |
| `0x54` | `IS_LIST` | `label` L | A List (non-empty) |
| `0x55` | `IS_TUPLE` | `label` L | A Tuple of any size |
| `0x56` | `TEST_ARITY` | `count` n, `label` L | A Tuple of exactly n elements |
| `0x57` | `IS_MAP` | `label` L | A Map |
| `0x58` | `IS_BINARY` | `label` L | A Binary |
| `0x59` | `IS_PID` | `label` L | A Pid |
| `0x5A` | `IS_REF` | `label` L | A Reference |
| `0x5B` | `IS_CLOSURE` | `label` L | A Closure |
| `0x5C` | `IS_CAP` | `label` L | A Capability |

All are cost S. To test a term and keep it, `DUP` it first. To test for a particular value, use `EQ` and a conditional jump.

| Op | Name | Operands | Stack | Cost |
|---|---|---|---|---|
| `0x5D` | `SWITCH_ATOM` | `count` n, n × (`atom`, `label`), `label` default | `t →` | W |
| `0x5E` | `SWITCH_INT` | `count` n, n × (`int`, `label`), `label` default | `t →` | W |

A switch pops one term and jumps to the label paired with the entry equal to it, or to `default` if there is none (including when the term is of another type). It never continues with the next instruction and never raises. `n` is 1–65,535. Entries are in strictly ascending order: by atom index for `SWITCH_ATOM`, by integer value for `SWITCH_INT`.

### 2.7 Control flow

| Op | Name | Operands | Stack | Raises | Cost |
|---|---|---|---|---|---|
| `0x60` | `JUMP` | `label` L | `→` | — | S |
| `0x61` | `JUMP_IF_TRUE` | `label` L | `bool →` | `badarg` | S |
| `0x62` | `JUMP_IF_FALSE` | `label` L | `bool →` | `badarg` | S |
| `0x63` | `CALL` | `func` f | `a₀ … aₖ₋₁ → r` | — | A |
| `0x64` | `TAIL_CALL` | `func` f | `a₀ … aₖ₋₁ →` | — | S |
| `0x65` | `CALL_EXT` | `import` i | `a₀ … aₖ₋₁ → r` | `undef` | A |
| `0x66` | `TAIL_CALL_EXT` | `import` i | `a₀ … aₖ₋₁ →` | `undef` | S |
| `0x67` | `CALL_CLOSURE` | `count` n | `a₀ … aₙ₋₁ closure → r` | `badfun`, `badarity`, `undef` | A |
| `0x68` | `TAIL_CALL_CLOSURE` | `count` n | `a₀ … aₙ₋₁ closure →` | `badfun`, `badarity`, `undef` | S |
| `0x69` | `RETURN` | | `r →` | — | S |
| `0x6A` | `RAISE` | `class` | `reason →` | (always) | S |
| `0x6B` | `RERAISE` | | `class reason →` | (always) | S |

- The conditional jumps pop a term that must be `true` or `false`; anything else raises `badarg`.
- **Calls.** `k` is the arity of the called function: from the Functions table for `CALL`, from the import for `CALL_EXT`. The first argument pushed goes to slot 0. A call pushes exactly one result when the callee returns.
- **Tail calls** replace the current frame with the callee's, so a loop written as a tail call runs in constant frame space. The callee's result is returned to the current function's caller.
- `CALL_EXT` and `TAIL_CALL_EXT` resolve the import through the actor's release when executed. They raise `undef` if the release has no such module, or the module has no exported function of that name and arity.
- **Closure calls.** `n` is 0–255. The closure is on top of the stack, above its arguments. Raises `badfun` if that term is not a Closure or does not fit its module (its function index or captured count is out of range, which only a closure decoded from outside can be), and `badarity` if `n + captured` is not the arity of the closure's function. The callee receives the captured terms first, in slots `0 … captured−1`, then the `n` arguments. Raises `undef` if the closure's module cannot be loaded (contract 05).
- `RETURN` pops the result and discards the frame.
- `RAISE` pops a reason and raises it with the class given. `RERAISE` pops a reason, then a class, exactly as a handler received them (contract 05), and raises them again; it raises `badarg` instead if the class term is not one of the atoms `error`, `exit`, `throw`.
- An actor ends itself with `RAISE` of class `exit`; there is no separate exit instruction.

A call allocates the callee's frame in the actor's memory. Running out is not a catchable error: the actor exits with `heap_limit` (contract 05). A frame counts as its slots, its `max_stack` and a fixed overhead (4 words in the current implementation; provisional like the layout of contract 01 §6), and frames and terms share the one limit. The check is made before the call changes anything.

### 2.8 Actors

Meanings are in contract 05. Errors listed here are those raised at the instruction itself.

| Op | Name | Operands | Stack | Raises | Cost |
|---|---|---|---|---|---|
| `0x70` | `SELF` | | `→ pid` | — | S |
| `0x71` | `MAKE_REF` | | `→ ref` | — | A |
| `0x72` | `SPAWN` | | `module function args opts → pid` | `badarg`, `undef`, `system_limit` | W |
| `0x73` | `SPAWN_LINK` | | `module function args opts → pid` | `badarg`, `undef`, `system_limit` | W |
| `0x74` | `SPAWN_MONITOR` | | `module function args opts → {pid, ref}` | `badarg`, `undef`, `system_limit` | W |
| `0x75` | `SEND` | | `dest message →` | `badarg`, `system_limit` | W |
| `0x76` | `RECEIVE` | `label` L | `timeout → message`, or `timeout →` and jump to L | `badarg` | W |
| `0x77` | `RECEIVE_REF` | `label` L | `ref timeout → message`, or `ref timeout →` and jump to L | `badarg` | W |
| `0x78` | `LINK` | | `pid →` | `badarg` | S |
| `0x79` | `UNLINK` | | `pid →` | `badarg` | S |
| `0x7A` | `MONITOR` | | `pid → ref` | `badarg`, `system_limit` | A |
| `0x7B` | `DEMONITOR` | | `ref →` | `badarg` | S |
| `0x7C` | `SET_TRAP_EXIT` | | `bool →` | `badarg` | S |
| `0x7D` | `EXIT_SIGNAL` | | `pid reason →` | `badarg`, `system_limit` | W |
| `0x7E` | `REGISTER` | | `name pid →` | `badarg` | S |
| `0x7F` | `UNREGISTER` | | `name →` | `badarg` | S |
| `0x80` | `WHEREIS` | | `name → pid-or-undefined` | `badarg` | S |
| `0x81` | `YIELD` | | `→` | — | S |
| `0x82` | `HOST_CALL` | `host` h, `count` n | `a₀ … aₙ₋₁ → r` | per host ABI | W |
| `0x83` | `REBIND` | | `release → release` | `badarg` | S |

Operand types checked at the instruction (`badarg` otherwise):

| Instruction | Operand types |
|---|---|
| `SPAWN*` | `module`, `function`: Atoms. `args`: a List or Nil. `opts`: a Map |
| `SEND` | `dest`: a Pid or an Atom |
| `RECEIVE`, `RECEIVE_REF` | `timeout`: an Integer 0 … 2³²−1 (milliseconds) or the atom `infinity`. `ref`: a Reference |
| `LINK`, `UNLINK`, `MONITOR` | A Pid |
| `DEMONITOR` | A Reference |
| `SET_TRAP_EXIT` | `true` or `false` |
| `EXIT_SIGNAL` | `pid`: a Pid. `reason`: any term |
| `REGISTER` | `name`: an Atom other than `undefined`. `pid`: a Pid. Further conditions in contract 05 §6 |
| `UNREGISTER`, `WHEREIS` | An Atom |
| `REBIND` | An Integer that is the number of a release (contract 05 §10.1) |

- `SEND`, `SPAWN*` and `EXIT_SIGNAL` copy a term that will leave the actor, so the size and type rules of contract 02 §5.1 and §6.3 apply at the instruction: `system_limit` if it is too large, `badarg` if it contains a type that cannot be sent to that destination.
- A receive that finds a message pushes it and continues with the next instruction. On timeout it pushes nothing and control goes to `L`.
- `RECEIVE_REF` accepts **any** Reference, whoever created it, and takes the oldest message in the whole mailbox that matches it (contract 05 §3.3). An implementation may skip messages that arrived before the shard issued the reference, to this actor or to another, since they cannot contain it (contract 05 C16). It has no such shortcut for a reference of another shard and must then examine the whole mailbox. The shortcut never changes which message is taken.
- `SEND` to an Atom raises `badarg` if no actor is registered under that name in the sender's shard. `SEND` raises `system_limit` when its turn has sent as much as one turn may (contract 05 §3.5). `EXIT_SIGNAL` does too: its reason counts like a message. `MONITOR` raises `system_limit` when the actor holds as many monitors as it may (contract 05 §4.5).
- `SPAWN*` raise `undef` if the module is not in the spawner's release or does not export `function` with arity `length(args)`. `args` has at most 255 elements, otherwise `badarg`.
- `HOST_CALL` names entry `h` of the module's Host calls table and passes `n` arguments, `n` 0–255. It always pushes exactly one term. What that term is, and which errors a host function raises, are defined by the host ABI.

---

## 3. Code validation

Phase 2 of contract 03 §5. It is applied to each function body, with the module's tables at hand. A body that fails is rejected as `bad_code`; the module is then rejected as a whole.

### 3.1 Decoding

The `code` bytes must decode, from offset 0 to `code_length`, as a sequence of instructions with nothing left over:

- Every opcode is assigned (§2).
- Every operand is complete, every `uleb` minimal and within its width.
- Every index operand is less than the count of its table; every `slot` is less than `arity + locals`.
- Every `count` is within the limit stated for its instruction, and every `class` is 0, 1 or 2.
- `SWITCH` entries are strictly ascending.
- Every `label`, and every handler `start` and `target`, is the offset of an instruction (a label equal to `code_length` is not). Every handler `end` is the offset of an instruction or equals `code_length`.
- `MAKE_CLOSURE f c`: `c ≤ 255` and `c ≤` the arity of function `f`.

### 3.2 Stack heights

The validator assigns to every instruction the height of the operand stack just before it runs. The rules:

1. The first instruction has height 0. (Arguments are in slots, not on the stack.)
2. Each handler `target` has height 2: the class and the reason (contract 05).
3. An instruction with height `h` requires `h ≥` the number of terms it pops, and gives each of its successors the height `h − pops + pushes`. For an instruction with two outcomes (`MAP_GET`, the receives), each outcome has its own pushes, as written in §2.
4. If an instruction is reached along two paths, both must give it the **same** height.
5. No height exceeds the function's `max_stack`.
6. `RETURN` requires height exactly 1.
7. A tail call requires height exactly equal to the terms it pops: the arguments, plus the closure for `TAIL_CALL_CLOSURE`.

Successors:

| Instruction | Successors |
|---|---|
| `JUMP`, `SWITCH_*` | Its labels only |
| `RETURN`, tail calls, `RAISE`, `RERAISE` | None |
| Conditional jumps, type tests, `MAP_GET`, receives | The next instruction and the label |
| Every other instruction | The next instruction |

### 3.3 Further rules

- **No falling off the end.** The last instruction of a body has no "next instruction" successor: it is one of the instructions with none, or `JUMP`, or a `SWITCH`.
- **No unreachable code.** Every instruction is reached from offset 0 or from a handler target by following successors. A toolchain removes dead code before emitting a module.
- **No tail call under a handler.** `TAIL_CALL`, `TAIL_CALL_EXT` and `TAIL_CALL_CLOSURE` must not lie inside any handler's range, because a tail call discards the frame the handler belongs to.

Since locals always hold a term (§1) and terms are dynamically typed, the height is the only thing the validator tracks per instruction. Validation therefore visits each instruction once: its time and memory are linear in `code_length`.

### 3.4 What validation guarantees

For a validated function, whatever its inputs:

- The operand stack never underflows and never exceeds `max_stack`.
- Every slot access is inside the frame, and every table index is inside its table.
- Control never leaves the function's code except by a call, a return or a raise.
- A handler always finds the stack in the shape it expects.

The remaining checks are made when an instruction runs: operand types, ranges of values, and limits. Those produce the raised errors of §2, never undefined behaviour.

### 3.5 Reasons for `bad_code`

A validator reports `bad_code` (contract 03 §6). For diagnostics it should also say which rule failed. The checks run in this order, each over the whole body in code order, and the first failure is the one reported:

1. Decoding and operands (§3.1, except labels and handler bounds).
2. Labels, then handler bounds, fall on instructions.
3. No falling off the end.
4. No tail call under a handler.
5. Stack heights (§3.2).
6. No unreachable code.

Within step 5 the order in which paths are followed is not fixed, so a body that breaks several height rules may be reported under any one of them.

These names are for tools and tests and are not part of the module error:

`unknown_opcode`, `truncated_instruction`, `non_canonical`, `out_of_range`, `bad_index`, `bad_slot`, `bad_count`, `bad_class`, `bad_label`, `switch_not_sorted`, `bad_closure_capture`, `stack_underflow`, `stack_overflow`, `height_mismatch`, `bad_return_height`, `bad_tail_call_height`, `falls_off_end`, `unreachable`, `tail_call_in_handler`, `handler_misaligned`.

---

## 4. Example

A function `add1/1` that returns its argument plus one. Function entry: arity 1, locals 0, `max_stack` 2.

```
08 00      LOAD_LOCAL 0     height 0 → 1
02 02      INT 1            height 1 → 2
10         ADD              height 2 → 1
69         RETURN           height 1
```

Six bytes of `code`, no handlers. It is a conformance vector for M1, together with these rejected variants:

| Change | Reason |
|---|---|
| Drop the final `69` | `falls_off_end` |
| Declare `max_stack` 1 | `stack_overflow` |
| Replace `08 00` by `08 01` | `bad_slot` |
| Replace `10` by `10 10` | `stack_underflow` |
| Replace `02 02` by `02 82 00` | `non_canonical` |
| Replace `69` by `6A 03` (`RAISE` with class 3) | `bad_class` |

Calling it with `1.5` raises `badarith`, because `ADD` does not mix a Float with an Integer.

---

## 5. What is deliberately not an instruction

| Not present | Instead |
|---|---|
| Creating an atom, Pid, Reference or Capability from data | Not possible (contract 01 §1.2, §1.3) |
| Mutating a tuple, map or binary | Not possible (contract 01 §4) |
| General selective receive | `RECEIVE_REF` only (decision D9) |
| Reading the clock, randomness, storage, network | `HOST_CALL`, with a capability |
| Encoding a term to bytes and back | A later format version or a host call |
| List and string library functions | Written in bytecode in the standard library, on `HEAD`, `TAIL`, `CONS` and the binary instructions |
| A sleep instruction | `RECEIVE_REF` on a fresh reference with a timeout |
| A budget check | The interpreter counts reductions itself |

## 6. Differences from BEAM

| BEAM | RAVM |
|---|---|
| Register machine, about 180 generic opcodes | Stack machine, 98 opcodes |
| Arithmetic converts between integer and float | Mixing them raises `badarith` |
| Tuple elements and `element/2` are 1-based | Everything is 0-based |
| Tests read a register and leave it | Tests pop their operand |
| Loader trusts the compiler | Every body is validated; unreachable code is rejected |
| BIFs called through an import table | Primitive operations are instructions; everything else is bytecode or a host call |
