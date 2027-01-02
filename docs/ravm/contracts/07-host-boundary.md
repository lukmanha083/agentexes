# Contract 07 — The host boundary

**Status:** Proposed
**Milestone:** RAVM M6
**Refines:** `specification.md` §8.3, §9.5, §9.6, §12.4, §12.5
**Depends on:** contracts 02 (RTF), 03 (module format), 05 (execution), 06 (persistence)

The runtime is one Wasm module. Two hosts reach it as such: Wasmtime, which confirms that the Wasm build does what the native one does, and a Durable Object, which is production (specification §12.4). This document says what crosses between the module and its host: what the module exports, what it imports, how bytes get from one side to the other, and what a host must and must not do. The native host of M5 links the same core as a library and is not bound by the calls here; it is bound by §6, which says what any host owes a shard.

The aim is that **a host can be written from this document alone**, and that two hosts that follow it run a shard to the same rows and the same commit sequence.

---

## 0. Choices made here

| # | Choice | Section |
|---|---|---|
| H1 | **Plain exports and imports of the Wasm module**, with integers as arguments. No binding generator, no component model, no dependency for it: the other side is written by hand, in TypeScript for a Durable Object and in Rust for Wasmtime | §1 |
| H2 | **Bytes cross through buffers the module owns.** The host writes its input into the module's memory where the module says, and reads results from where the module says. The module never reads memory through an address a host gave it | §2 |
| H3 | **The module imports the store, and the two things an immediate host call reaches**: three reads and one write that takes a whole transaction, random bytes, and a line of the log (contract 09 §9.2). It has no clock and no other I/O of its own | §4 |
| H4 | **A commit crosses the boundary as one call** with every write of the transaction in it. That it is whole is then a property of one call of the host, not of a sequence of calls | §4.3 |
| H5 | **An instance is one shard, for one life.** After a failure of the store, a stop of the shard or a trap, the instance is dropped and a new one is activated over the store. Nothing is repaired in place | §6.4 |
| H6 | **No call is made while another is under way.** An import does not call an export, and an import does not wait: every export returns in the event it was called in | §6.1 |
| H7 | **The boundary has a number**, which the host asks for before anything else. A host and a module with different numbers do not run together | §1.2 |
| H8 | **What leaves a shard is given only for transactions that are committed.** The module holds back what the open transaction did; a host cannot let it out by mistake | §5.5 |

An actor goes to another release by an instruction of its own (contract 05 §10.1), asked by a message, for which this boundary has no call beside `ravm_send`. The levels a build runs at are §3.14, and the level a shard is opened at a parameter of §3.2 (contract 10 §6.2), which raised the number of the boundary to 16. How many of its actors are volatile a shard says in `ravm_status` (§3.5), for a host that ends it to give memory back, which raised the number of the boundary to 15. The trace of a shard is §3.13 (contract 10 §5), which raised the number of the boundary to 14. What an actor of a shard, or the shard, is, is §3.12 (contract 10 §4.5), which raised the number of the boundary to 13. What a shard says of its load is §3.11 (contract 10 §3.1), which raised it to 12; the two results `ravm_result` takes for a request that is not begun (contract 10 §8) raised it to 11. A module an actor waits for, and the releases and modules that are taken away from a shard, are §3.10, which raised the number of the boundary to 10; a release as a shard is declared it is in §3.1, which raised it to 9. Host calls are contract 09, whose §9 defines what this boundary has for them, named in §3.9 here: the resources of a deployment and the start of an actor that is granted some, two imports that are not the store's (§4.4), and the requests of asynchronous calls with their results. They raised the number to 8. The times of requests count for `ravm_next_timer` (§3.3) with the timeouts of actors (contract 09 §5.4): a shard with an unanswered request and no actor that waits does not answer −1. Messages to and from other shards came with M7: their calls are contract 08 §10 and are named in §3.8 here, and they raised the number to 6. Each adds calls and raises the number of §1.2; none changes a call defined here but as this paragraph says.

## 1. The module

### 1.1 What it is

A module for `wasm32-unknown-unknown`, built from `ravm-cf`. It exports its linear memory as `memory` and the functions of §3, and imports the functions of §4 from the module name `ravm_host`. It imports nothing else and has no start function that does work. Beside these it may export the globals `__data_end` and `__heap_base`, which the toolchain adds and a host does not use.

All arguments and results of the functions are `i32` or `i64`. An `i32` that is a length or an address is unsigned; a result that can be negative says so.

### 1.2 The number of the boundary

`ravm_abi() → i32` gives the number of this contract's boundary: **16**. A host calls it first and runs the module only if the number is the one the host was written for. The number is raised when a call is added, removed or changed; the host and the module of one build always agree, so a mismatch is a build that was put together wrongly, and is not something a deploy with two versions brings about (specification §11): each object has the module of its own version.

## 2. How bytes cross

### 2.1 The two buffers

The module owns two buffers in its memory:

- the **input buffer**, which the host writes before a call that takes bytes;
- the **output buffer**, in which the module leaves the bytes a call gives.

| Export | Gives |
|---|---|
| `ravm_input(len: i32) → i32` | The address of the input buffer, which is `len` bytes long from now on. The host writes its `len` bytes there |
| `ravm_output() → i32` | The address of the output buffer. Its length is what the last call returned |

An address is good until the next call of an export: any call may grow the memory or move a buffer. A host reads `memory` again after every call (in JavaScript `memory.buffer` is another object once the memory has grown) and never keeps an address.

A call that takes bytes is given the `len` it asked the input buffer for; with another it is refused (`bad_input`) and does nothing. `ravm_input` with a `len` the module cannot give returns 0, and the call that would have used it is not made: the host treats this as a failure of §6.4. A length is at most 2³¹ − 1.

### 2.2 Results

A call that gives bytes returns an `i32`:

- `≥ 0`: it succeeded, and the output buffer holds that many bytes;
- `< 0`: it did not, and the number says why (§3.7). The output buffer holds nothing.

### 2.3 Layouts

Inside the buffers, as in the other contracts: fixed integers are little-endian; `uleb` is an unsigned LEB128 number, minimal (contract 02 §2); `bytes` is a `uleb` length and that many bytes; `text` is `bytes` that are UTF-8; a `term` is `bytes` that are an RTF document (contract 02 §3.1). A layout is a sequence of these and nothing after them: input with bytes left over is refused (`bad_input`).

## 3. What the module exports

### 3.1 Before the shard, and modules

| Export | Input | Output | |
|---|---|---|---|
| `ravm_abi() → i32` | | | §1.2 |
| `ravm_load(len: i32) → i32` | The bytes of a module file (contract 03) | Its identity, 32 bytes (contract 03 §3) | Decodes and validates the module and adds it to the release the shard will run, or to that of the shard that runs. The modules of the standard library are in the runtime and are not loaded |
| `ravm_hold(len: i32) → i32` | The bytes of a module file | Its identity, 32 bytes | Decodes and validates the module and holds it under its identity, in no release: for a release that names it. A module the instance holds or has loaded is that one, and its identity is given again. Bytes that `ravm_load` would refuse as no module, or whose atoms do not fit, are refused here (`bad_module`), before `ravm_open` at the opening as for `ravm_load`; a name that is taken is no reason |
| `ravm_release(len: i32) → i32` | `number: uleb(32)`, `count: uleb(32)`, then `count` identities of 32 bytes | | Declares the release `number` as the modules of these identities, each loaded or held before (specification §11). Before `ravm_open`, or to the shard that runs |
| `ravm_open(len: i32) → i32` | `shard: u32`, `now: u64`, `config` (§3.2) | `incarnation: uleb`, `recovering: u8` | Activates the shard over the store (contract 06 §7.1), at the time `now`. Once, after every `ravm_load`, `ravm_hold` and `ravm_release`, and after `ravm_resources` (§3.9) |

Every export of §3.3 to §3.6, of §3.8 and of §3.9 but `ravm_resources` before `ravm_open` has succeeded is refused (`bad_state`).

**Releases.** A shard has the **base release**, the number 0: the modules of the standard library and those `ravm_load` gave, one for a name. `ravm_release` declares a release of a number from 1: for each name at most one of its modules, and with them the modules of the standard library, which are of the runtime and of every release. The same modules under a number that is declared are that release again, in whatever order they are named; other modules under it, the number 0, an identity the instance neither holds nor has loaded, and two modules of one name are refused (`bad_release`), and so is a new release when the shard has 1,024. A refusal changes nothing. A release is not changed, and is taken away by `ravm_retire` alone, when no actor is of it (§3.10).

An actor is bound to one release, by which its `CALL_EXT` and its `SPAWN*` find their modules (contract 05 §10): a child to that of its spawner, and an actor that `ravm_spawn` or `ravm_start` makes to the release of the **greatest number** that is declared then, or to the base release if none is. The function a spawn from outside names is looked up there. Declaring a release changes no actor that there is. The binding of a durable actor is stored with it (contract 06 §5.3), and the releases are not: the shard keeps none in its store. An actor of a release its shard was not declared in this life finds no module by a name (`undef`), though the modules its continuation names by their identities are there if they are held.

`ravm_load` after `ravm_open` adds the module to the release of the shard that runs. A module is only added: what an actor runs does not change, and one of a name the release has is refused (`bad_module`), whatever its bytes. Its atoms that the shard's table does not hold are added to it and written with the next commit (contract 06 §5.2). Nothing in the shard waits for a module by its name: a host gives a module before it gives what needs it, and a spawn of a function of a module that is not there is `undef`, as is a `CALL_EXT` to one (contract 05 §8.3). A closure names its module by its identity, and an actor may wait for that one (§3.10). Which module a name means is a release's; an actor that goes from one release to another comes with the upgrade (specification §11).

A host loads, before every `ravm_open`, every module it gave the shard in an earlier life, holds every module it held, and declares every release it declared, under its number, but those `ravm_retire` said it took away (§3.10): a continuation names the modules it runs, and an actor whose module is not there exits with `undef` when it is loaded (contract 06 §9.3). The host keeps them so that each life has them, in the same store if it can, and writes there that it gave one before it gives the shard anything that needs it.

`ravm_open` reads the store through the imports, and writes: the activation is a transaction (contract 06 §7.1), which is committed before the call returns. If it fails, nothing is activated and the instance is dropped (§6.4).

### 3.2 The parameters of a shard

`config` is a `uleb` count and that many pairs of `id: u8` and `value: uleb`, in ascending order of `id`, each at most once. A parameter that is not given has its default (contract 05 §3.5, contract 02 §6.2, specification §9.1). An `id` that is not in this table, and a value the shard cannot run with, is refused (`bad_input`).

| `id` | Parameter | | `id` | Parameter |
|---|---|---|---|---|
| 1 | `actor_slice` | | 9 | `max_turn_messages` |
| 2 | `shard_slice` | | 10 | `max_turn_message_bytes` |
| 3 | `max_actors` | | 11 | `max_monitors` |
| 4 | `actor_words` | | 12 | `max_state_bytes` |
| 5 | `max_turn_reductions` | | 13 | `max_loaded` |
| 6 | `max_message_bytes` | | 14 | `passivate_after` |
| 7 | `max_mailbox_messages` | | 15 | `shard_bytes` |
| 8 | `max_mailbox_bytes` | | 16 | `max_outbox_messages` |
| | | | 17 | `max_outbox_bytes` |
| | | | 18 | `level` |
| | | | 19 | `max_trace_records` |

`level` is the level of the deployment as the host says it at this opening (contract 10 §6.2), and is not kept from an opening before. One that is none of `ravm_levels` (§3.14) is `bad_input`, and so is one below a level the store was committed at: a shard does not go back. Without it a shard is opened at the oldest level of its build.

`max_message_bytes` above 1 MiB is refused: a row holds a message (contract 06 §2.1). So is a value above 2³² − 1 for a parameter that counts actors, words, messages, monitors or bytes (every one but `actor_slice`, `shard_slice`, `max_turn_reductions` and `passivate_after`): the module's memory is addressed with 32 bits, and a host that wants no limit gives 2³² − 1.

### 3.3 Time and running

| Export | Gives | |
|---|---|---|
| `ravm_advance(now: i64) → i32` | How many timeouts fired; negative as §3.7 | Tells the shard the time, in milliseconds (contract 05 §3.4). A time before the one it has is taken as the one it has |
| `ravm_run() → i32` | 0: no actor is runnable. 1: actors are still runnable, or a batch of another shard is not yet applied (§3.8). Negative: §3.7 | One shard slice. If it leaves the shard settled, the open transaction is committed before the call returns (contract 06 §6.1) |
| `ravm_persist() → i32` | 1: nothing is left open. 0: the shard is not settled, and its transaction stays open. Negative: §3.7 | Ends the open transaction if the shard is settled. A host calls it after an input it gave between two runs, before it tells anybody that the input was taken |
| `ravm_next_timer() → i64` | The time at which the first timeout expires, of an actor or of a request (contract 09 §5.4); −1 if there is none, and also when there is no shard that runs (before `ravm_open`, or after the end of the instance) | What the host sets its alarm by (specification §9.6) |

### 3.4 Inputs from outside

| Export | Input | Output | |
|---|---|---|---|
| `ravm_spawn(len: i32) → i32` | `module: text`, `function: text`, `priority: u8` (0 max, 1 high, 2 normal), `durable: u8` (0 volatile, 1 durable), a `uleb` count of at most 255 and that many `term` | `serial: u64` of the new actor's Pid | An actor made from outside (contract 05 §5). A durable one is stored before this call returns: its rows are committed, and it is there in the next instance (contract 06 §6.2). Refused with `system_limit` if the shard is not settled or its continuation does not fit (contract 06 §4.5). A `durable` other than 0 or 1 is `bad_input`. The input may end with `about: u64` after the terms: then the Pid of the actor of this shard with that serial is the first argument of the function, before the terms, and the call is refused with `noproc` if the shard has no such actor (one that is in the store only is loaded for it). It is how a host that was given a serial has an actor of its making reach that actor (specification §10.6), since no term of an input holds a Pid. With it a function has at most 254 terms: the Pid is one of its 255 arguments. Looking for that actor loads it, as a message to it would, and one whose stored form cannot be read ends by that (contract 06 §9.3) whatever the call then answers: this is the one refusal after which the shard may not be as it was (§3.7) |
| `ravm_send(len: i32) → i32` | `serial: u64`, `term` | | A message to the actor of this shard with that serial, which arrives at once (contract 05 §3) |
| `ravm_whereis(len: i32) → i32` | `name: text` | `serial: u64`, or 0 if no actor has the name | The registry of the shard (contract 05 §6) |

A `term` of an input is decoded as input from outside (contract 02 §5): it holds no Pid, no Reference, no Capability and no closure, and an atom it names must be one the shard knows already: input from outside does not add to the atom table. It is at most `max_message_bytes` long. What does not decode is refused with the decoder's error (§3.7) and changes nothing.

An input is part of the open transaction and is durable when that is committed: by the `ravm_run` that follows, or by `ravm_persist`.

### 3.5 What the shard is

`ravm_status() → i32` gives, in the output buffer: `actors: uleb` (alive), `in_memory: uleb`, `runnable: u8`, `settled: u8`, `recovering: u8`, `held: uleb`, and then `admitted: uleb`, `max_actors: uleb`, `shard_bytes: uleb`, `shard: uleb`, and `volatile: uleb`. It changes nothing and reads no row.

`admitted` is the part of what the shard counts that spawning and sending are held against (specification §7.6), which does not depend on what is in memory; `max_actors` and `shard_bytes` are the parameters the shard was opened with (§3.2), and `shard` is its number. With `actors` they are what a host makes the fill of the shard of (specification §10.6): the module says the counts and the caps, and the host what share is too much.

`held` is what the actors in memory and the channels to other shards hold, in bytes, as the shard counts it (specification §7.6): words as eight bytes, and messages, continuations and the terms of a channel's records as what they encode to. It is the same for every build of the module. `volatile` is how many of the actors that are alive are volatile: those that are lost with the memory of the instance (specification §8.4), which a host that ends the instance to give its memory back (specification §7.6) ends by doing so. It does not depend on what is in memory, since a volatile actor is nowhere else.

How much memory the instance holds is not asked of the module: the host reads the size of `memory`, and holds the one against the other to see how much of the memory is not in use (specification §7.6).

### 3.6 What leaves the shard

`ravm_take() → i32` gives what has happened in **committed** transactions since the last `ravm_take`, in order, and forgets it: a sequence of records to the end of the output.

| Record | Layout |
|---|---|
| An actor began | `0x01`, `serial: u64`, `parent: u64` (0 if it was spawned from outside), `priority: u8`, `durable: u8` |
| An actor ended | `0x02`, `serial: u64`, `how: u8`, and for `how` 1 to 3 and 8 the reason as a `term` |
| A batch was applied | `0x03`, `peer: u32`, `incarnation: uleb`, `number: uleb`: the answer to a batch of that shard (§3.8; contract 08 §6.5, §10.2) |
| A request to make | `0x04`, and what contract 09 §9.3 says of it (§3.9) |
| A request that is no longer wanted | `0x05`, `ref: u64` (contract 09 §9.3) |
| A module an actor waits for | `0x06`, `identity: 32 bytes` (§3.10) |

`how` is: 0 its function returned (`normal`); 1, 2, 3 an exception of class `error`, `exit`, `throw` that was not caught; 4 `heap_limit`; 5 `turn_limit`; 6 `mailbox_full`; 7 `name_conflict`; 8 an exit signal; 9 `system_limit`; 10 a defect of the runtime (an instruction it does not run, or a fault), which a host reports and does not hide; 11 `outbox_full` (contract 08 §8).

A reason that cannot leave the shard as a term (it holds a closure or a capability) is given as the atom `undefined`.

What the open transaction did is held back until it is committed, and is dropped if the shard stops first (contract 06 §9.1). What was committed before the shard stopped is not dropped: `ravm_take` is the one export that is still answered after `stopped`, and gives it. A host that lets out only what `ravm_take` gave cannot say what did not happen.

### 3.7 Errors

A negative result is one of:

| | Name | Meaning |
|---|---|---|
| −1 | `stopped` | An operation of the store failed, now or before: the shard runs no actor and takes no input (contract 06 §9.1). The host follows §6.4 |
| −2 | `bad_state` | The call is not one for this moment: before `ravm_open`, a second `ravm_open` |
| −3 | `bad_input` | The input is not the layout of the call, has bytes left over, or names a parameter that is not one |
| −4 | `undef` | `ravm_spawn`: no such module, or it exports no such function with that many arguments |
| −5 | `system_limit` | The shard admits no more actors; its budget (`shard_bytes`) has no room for the actor or the message (specification §7.6); the arguments of a spawn do not fit an actor's memory; a result is too long to be given |
| −6 | `noproc` | `ravm_send`: no such actor is alive. The message is dropped (contract 05 §3.6). `ravm_spawn` with `about`: no such actor is alive, and nothing is spawned. `ravm_inspect`: no such actor is alive |
| −7 | `mailbox_full` | `ravm_send`: the mailbox is full. The message is dropped (contract 05 §3.5) |
| −8 | `bad_term` | A `term` of the input does not decode as input from outside (contract 02 §8) |
| −9 | `bad_module` | `ravm_load`, `ravm_hold`: the bytes are not a valid module (contract 03 §6), or its host ABI is not the shard's or it names a host function the shard has not or with another number of arguments (contract 09 §3.1), or, for `ravm_load` alone, one with its name is loaded or is in the standard library, or, after `ravm_open`, its atoms do not fit the shard's table. `ravm_open`: a module that was loaded cannot be made ready for the shard (its atoms do not fit the atom table) |
| −10 | `busy` | `ravm_deliver`: another batch is not yet applied, or the shard recovers (contract 08 §10.3). `ravm_inspect`: the shard recovers |
| −11 | `bad_batch` | `ravm_deliver`: the bytes are not a batch |
| −12 | `bad_version` | `ravm_deliver`: the batch is of a version the build does not read |
| −13 | `bad_release` | `ravm_release`: the number is 0, or is declared with other modules; a module is neither held nor loaded; two of the modules have one name; or the release is a new one and the shard has 1,024. `ravm_open`: a release that was declared is none for the shard |
| −16 to −31 | | `ravm_open` did not activate the shard (contract 06 §9.2): −16 the store has a format the build does not read, −17 it is another shard's, −18 a row of the shard itself is missing or cannot be read, −19 a stored atom is not one, −20 there are more stored atoms than the table takes, −21 a row of the capabilities cannot be read (contract 09 §7.1) |

Only `stopped` and a failed `ravm_open` end the life of the instance (§6.4). A second `ravm_open` is not one: it is refused, and the shard that runs is as it was. After any other error the shard is as it was before the call.

### 3.8 Other shards

What a shard has for other shards and what they have for it crosses in four exports, which contract 08 §10 defines with their layouts, and a host does with them what its §11 says:

| Export | |
|---|---|
| `ravm_channels() → i32` | How many messages of other shards were dropped, and the shards this one has a batch for |
| `ravm_batch(peer: i32) → i32` | The batch for that shard, or nothing. `peer` is the index of a shard, unsigned |
| `ravm_acked(len: i32) → i32` | An answer of another shard: the records up to it are dropped |
| `ravm_deliver(len: i32) → i32` | A batch of another shard, which the `ravm_run` that follow apply |

The answer to a batch is a record of `ravm_take` (§3.6). `ravm_acked` and `ravm_deliver` are inputs: they are part of the open transaction (§3.4), and a host follows them with `ravm_run` or `ravm_persist` (§6.2).

### 3.9 Host calls

What a shard has for the host calls of its actors crosses in four exports and two records of `ravm_take`, which contract 09 §9 defines with their layouts, and a host does with them what its §9.4 says:

| Export | |
|---|---|
| `ravm_resources(len: i32) → i32` | The resources of the deployment as they are now. Before `ravm_open`, in every life; refused after it (`bad_state`) |
| `ravm_start(len: i32) → i32` | An actor made from outside that is granted resources: `ravm_spawn` with the names of the resources, and a map of their capabilities as an argument |
| `ravm_begun(len: i32) → i32` | The host is about to make a request that is made once at most |
| `ravm_result(len: i32) → i32` | The result of a request, which is the one reply to the actor that asked |

`ravm_start`, `ravm_begun` and `ravm_result` are inputs: they are part of the open transaction (§3.4), and a host follows them with `ravm_run` or `ravm_persist` (§6.2). A request is given by `ravm_take` when the turn that asked is committed, and again by the first `ravm_take` after the recovery of a later life, for as long as it is unanswered.

### 3.10 Modules that are asked for, and releases that are taken away

| Export | |
|---|---|
| `ravm_fetching(len: i32) → i32` | One byte: 1 if the host gives the modules the shard asks for, 0 if not, as it is after `ravm_open`. Nothing is given |
| `ravm_absent(len: i32) → i32` | The identity of a module, 32 bytes: the host has none of it. Nothing is given |
| `ravm_retire(len: i32) → i32` | `most: uleb`, the most rows of actors the shard may read. Gives `done: u8`, `count: uleb` and as many `number: u32`, `count: uleb` and as many `identity: 32 bytes` |

All three are refused before `ravm_open` (`bad_state`), in every life: a host that gives modules says so after every opening.

**A module that is asked for.** With a host that gives modules, an actor that calls a closure of a module the shard does not hold waits for it in its turn (contract 05 §10), and `ravm_take` gives the record `0x06` with the identity of the module: once for a module, however many actors wait for it. The record is no part of a transaction: it is given when no transaction is open, and what it says holds for the instance that gave it only. The host answers with `ravm_hold` of the module file of that identity, which it keeps with what it holds before every `ravm_open` from then on, since the actor may come to stand in the module (§3.1); or with `ravm_absent`. After either, the actors that waited are runnable, and a host follows it with `ravm_run`. An instance that is lost before the answer has asked nothing: the next life runs the turn of a durable actor again, from its last commit, and asks again; a volatile actor is lost with the instance, as any is. Without `ravm_fetching`, and for a module that was said to be absent, the call is `undef`, as it was before this number of the boundary.

**What is taken away.** `ravm_retire` takes away the releases that no actor of the shard is bound to, but the one of the greatest number, and forgets, of the modules that no release names then, those that no actor stands in: in a frame of its stack in memory, or of its stored continuation. A release that is taken away is as one that was never declared: its number may be declared again. A module that is forgotten is not held: a closure of it that is called is asked for as above, and `ravm_hold` of its file makes it the module it was. The standard library and the modules `ravm_load` gave are of the base release, and stay. `done` is 0, with nothing changed and both lists empty, when the shard recovers or a commit is under way, and when it has more durable actors than `most`: the shard reads the `actor` row of each, and the first piece of its continuation when a module could be forgotten, and writes nothing. A host that is given a release or a module here stops holding and declaring it before the openings that follow; one that goes on does no harm, and the next `ravm_retire` says it again.

### 3.11 The load of a shard

| Export | |
|---|---|
| `ravm_busy() → i32` | `runnable: uleb`, `since: i64`, `requests: uleb`, `refused: uleb`, `dropped_full: uleb`, `dropped_bad: uleb`: what the shard says of its load (contract 10 §3.1) |

It changes nothing, reads no row and is no input: nothing follows it. Before `ravm_open` it is refused (`bad_state`). `refused` counts the calls of `ravm_spawn`, `ravm_start` and `ravm_send` of this instance that were refused with `system_limit` or `mailbox_full` (§3.7); the two counts after it are those of `ravm_channels` (§3.8).

### 3.12 What an actor is

| Export | Input | Output |
|---|---|---|
| `ravm_inspect(len: i32) → i32` | `serial: u64` | For 0, of the shard: `shard`, `actors`, `max_actors`, `admitted`, `shard_bytes`, `runnable`, `requests`, `release`, each a `uleb`. For the serial of an actor: `status: u8` (0 `running`, which no host is told, 1 `runnable`, 2 `waiting`), `priority: u8` (0 `max`, 1 `high`, 2 `normal`), `durable: u8`, then `release`, `mailbox`, `mailbox_bytes`, `words`, `links`, `monitors`, each a `uleb`, then `name` (`u8` 0, or `u8` 1 and a `text`), `requests: uleb` and `trap_exit: u8` |

What the fields are is contract 10 §4.2 and §4.3, and nothing of them depends on what the shard has in memory. The call is refused with `noproc` when no such actor is alive, with `busy` while the shard recovers, and with `bad_input` for an input that is not eight bytes (§3.7). It is no input and writes nothing, with one exception, that of `ravm_spawn` with `about` (§3.4): an actor that is in the store only is loaded for it, and one whose stored form cannot be read ends by that. The call then answers `noproc` and leaves a transaction open, so a host follows every `noproc` of it with `ravm_run` or `ravm_persist` (§6.2).

### 3.13 The trace

| Export | Input | Output |
|---|---|---|
| `ravm_tracing(len: i32) → i32` | `what: u8`, a `uleb` count of at most 64, that many `serial: u64` | Nothing |
| `ravm_trace() → i32` | | `lost: uleb`, then the records of contract 10 §5.2 |

`what` is the set of kinds of contract 10 §5.1, 0 for none, and the serials the actors that are traced alone; a set with another bit, a count above 64, a serial 0 and bytes after the last are `bad_input`, and leave the trace as it was. Both are refused before `ravm_open` (`bad_state`). Neither is an input: they open no transaction, write nothing and are followed by nothing, and a shard that is traced commits what one that is not commits (contract 10 §5.3). The flag is of the instance, so a host that wants a trace says so after every opening. `max_trace_records` (§3.2) is the most records the shard holds between two calls of `ravm_trace`.

### 3.14 The levels of a build

| Export | Output |
|---|---|
| `ravm_levels() → i32` | `oldest: uleb`, `newest: uleb`: the levels the build runs at (contract 10 §6.2) |

It is of the build and not of a shard: it is answered before `ravm_open` and after it, reads no row and changes nothing. A host asks it before it opens a shard, and a release before it deploys the build (contract 10 §6.4).

## 4. What the module imports

From the module name `ravm_host`. Those of §4.1 to §4.3 are the operations of a store (contract 06 §2.1) as the module needs them: it keeps the open transaction in its own memory (`ravm_core::pending`, contract 06 §2.4), so it only reads the store, and gives it whole transactions. The two of §4.4 are what an immediate host call reaches.

A `table` is the name of a table (contract 06 §2.1), given as an address and a length in the module's memory; so is a key or a bound. The host reads them during the call and keeps no address.

### 4.1 Reads

| Import | Gives |
|---|---|
| `get(table, table_len, key, key_len: i32) → i64` | The length of the value under `key`; −1 if no row is there; −2 if the read failed |
| `next(table, table_len, from, from_len: i32) → i64` | Of the row with the least key `≥ from`: the length of its key in the upper 32 bits and of its value in the lower; −1 if there is none; −2 if the read failed |
| `prev(table, table_len, before, before_len, bounded: i32) → i64` | The same of the row with the greatest key `< before`, or of the last row of the table if `bounded` is 0 |
| `take(at, len: i32) → i32` | 0. Copies what the last read found into the module's memory at `at`: for `get` the value, for `next` and `prev` the key and then the value. `len` is their length together |

A read that finds a row keeps it on the host's side until the module takes it with `take`, which it does at once and before any other import. So a host holds at most one row for the module, and a value of 1 MiB is not copied twice.

A table the store never wrote to has no row. A bound is any bytes, not only a key (contract 06 §2.1).

The module holds the lengths a read gives against contract 06 §2.1: a key of 1 to 512 bytes and a value of at most 1,049,600. A row of another length is no row of a store: the module does not take it, and holds the read for one that failed, so it answers the export with `stopped` (§4.2, §6.4). So the answer 0 of `next` or `prev`, a key of no bytes, is a failure, while 0 of `get` is a value of no bytes.

### 4.2 Failure

A read that fails returns −2, and the host follows §6.4 once the export has returned: the module answers the export with `stopped`. **An import never throws and never traps**: an exception that would cross the module leaves it in a state nothing is known of.

### 4.3 The commit

`commit(at, len: i32) → i32` is given the whole open transaction: a sequence of writes to the end of `len`, to be done in their order.

| Write | Layout |
|---|---|
| `put` | `0x01`, `table: text`, `key: bytes`, `value: bytes` |
| `delete` | `0x02`, `table: text`, `key: bytes` |
| `delete_range` | `0x03`, `table: text`, `from: bytes`, `to: bytes`: the rows with `from ≤ key < to` |
| `delete_range` to the end | `0x04`, `table: text`, `from: bytes`: the rows with `from ≤ key` |

It returns 0 when **all** of them are in the store and the transaction is committed in the sense of contract 06 §2.3, and −2 when not, in which case **none** of them is in the store. There is nothing between. A table is made by the first `put` into it; a `delete` of a row or a table that is not there is no error.

A transaction with no write is committed by a `commit` of length 0, since a commit of nothing is a commit (contract 06 §2.2); a host may do nothing for it.

The module gives the writes of each table together: the ranges first, then the deletes, then the puts, each in the order of their keys (contract 06 §2.4). A host may rely on the order of the sequence and on nothing else about it.

The bytes of a transaction are in the module's memory twice while `commit` runs, as it holds them and as it gives them. A host counts this against the shard's budget (specification §7.6); a transaction is bounded by what a shard writes between two points at which it is settled.

### 4.4 Random bytes and the log

| Import | |
|---|---|
| `random(at, len: i32) → i32` | 0. Fills `len` bytes of the module's memory at `at` with random bytes, fit for secrets |
| `log(level, at, len: i32) → i32` | 0. Takes a line of the log, `len` bytes of UTF-8 at `at`: `level` is 0 `debug`, 1 `info`, 2 `warn`, 3 `error` |

They are called while an actor runs an immediate host call (contract 09 §4.1, §9.2), so within `ravm_run`. Both return in the call (§6.1), do not fail and do not touch the store. A host that cannot give random bytes does not answer as if it had: it ends the instance (§6.4). A host keeps the bytes of a line as data of the line, and never as lines of its own. A host that is to give the same run for the same calls, as a test is, gives random bytes that follow from a seed; a host of a deployment never does.

## 5. What the bytes of the store are

The module asks for tables, keys and values; how a host keeps them is the adapter's (contract 06 §2.4). What this contract fixes is that **the same calls give the same rows**: a store that was written through one host is read through another, and a shard that is moved from a SQLite file under Wasmtime to a Durable Object finds itself.

`ravm_check_store() → i32` runs the checks every store must pass (`ravm_core::conformance`, contract 06 §2.4) against the imports, and gives 0 if they hold. If one does not, it gives the length of what it left in the output buffer, which is more than 0: words that say what does not hold, as UTF-8. A negative result is one of §3.7 (`bad_state` after `ravm_open`). It is called on a store that is empty, in an instance that is dropped afterwards, and leaves rows in tables whose names begin with `c_`: for the tests of an adapter, never in a shard that runs. Every export of §3 that is called after it is refused (`bad_state`), and `ravm_next_timer` gives −1. `ravm_abi` and the two buffers of §2.1 are as they were, so the words are read through `ravm_output`.

## 6. What a host does

### 6.1 One call at a time

- No export is called while an export or an import is under way. An import does not call an export.
- An import returns in the call it was made in. An import of the store may read and write the store with calls that are done when they return, as SQLite's are and a Durable Object's `sql.exec` and `transactionSync`; it does not wait for a promise, a timer or anything else that would let another event run. So every export returns in the event it was called in, and no other event of the host runs inside one.
- Between two exports a host may wait, and other events may run and call exports.

### 6.2 The order in an event

1. **The time first.** Before a host gives the shard anything or lets it run, it tells it the time (`ravm_advance`), in every event (contract 05 §3.4).
2. **Inputs, then a commit, then the news.** After an input the host calls `ravm_run` or `ravm_persist`, and tells nobody that the input was taken before one of them has left nothing open.
3. **Slices with room between them.** After a `ravm_run` that returned 1 the host lets other events in before the next (specification §9.5), and gives their inputs between the two.
4. **What leaves, after the commit.** The host calls `ravm_take` after a commit and lets out only what it gave. Whether it must also wait until the commit is durable is contract 06 §2.3: a host whose engine holds back what leaves until then need not.
5. **The alarm before the news.** When no actor is runnable the host arms its one alarm for `ravm_next_timer`, and without a timer it arms none. After a commit that leaves an actor runnable, and when an event ends with one, it arms the alarm for now, unless one is armed for no later than now. It begins to arm it before it tells anybody of the commit, so that an object that ends right after an answer has its alarm: the alarm is what brings back the work that was left (specification §9.5).

### 6.3 What a host must not do

- Write to the store by any way but `commit`, or read it while an export is under way by any way but the imports. Rows of its own belong in tables it names itself, which are not those of contract 06 §5 or of a program (§2.6), and are written in the `commit` they belong to.
- Change the bytes of a row, or their order.
- Call anything of the module after a result that ends its life (§6.4), but `ravm_take` after `stopped` (§3.6).
- Run two instances over one store.

### 6.4 The end of an instance

An instance ends when:

- an export returns `stopped`, or `ravm_open` fails;
- an import had to return −2;
- the module traps. The runtime does not panic on any input (a rule of the project), so a trap is a defect; the host reports it;
- `ravm_input` returns 0;
- the host learns that the store is no longer its own: a Durable Object whose write is refused because it was moved, replaced or reset (specification §12.5).

The host then drops the instance and everything it took from it that it has not let out, and when it is to go on, makes a new instance, loads the modules and calls `ravm_open`: the shard recovers (contract 06 §7). A failure that comes again at the same place is not one to go on from: the host stops activating, and the shard needs an operator (contract 06 §9.1).

## 7. What this version leaves out

| | Comes with |
|---|---|
| The slices of a trace (`Record::Slice`) | M9: contract 10 §5, with what the boundary gets for it (10 §8). The slices are records of a call of their own, `ravm_trace`, and not of `ravm_take`. Reading what an actor is, which was left out with it, is §3.12 |

Each is an addition: new exports, new records of `ravm_take` with tags above `0x06`, new writes of `commit` never. A host of version 1 that meets a record it does not know has met a module of another number, which §1.2 rules out.
