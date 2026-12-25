# Contract 09 — Host calls and capabilities

**Status:** Proposed
**Milestone:** RAVM M8
**Refines:** `specification.md` §10.7, §12, §13
**Depends on:** contracts 01 (terms), 02 (RTF), 03 (module format), 04 (instructions), 05 (execution), 06 (persistence), 07 (the host boundary), 08 (shard channels)

Until M8 a program cannot reach anything outside its shard: `HOST_CALL` is an instruction no host answers, and a Capability is a term nothing makes. This document says which host functions there are, what each takes and gives, what a capability is and where one comes from, what is promised of a call when the shard or the service is lost in the middle of it, what is stored, and what crosses the boundary.

Contract 05 §9 fixed how a host call fits into a turn and stands: an immediate call gives its result in the turn, an asynchronous one gives a Reference, is an effect of the turn, and is answered by exactly one `{host_reply, Ref, Result}`. Contract 03 §2.5 fixed how a module declares the functions it calls, and contract 04 the instruction. This contract is the **host ABI, version 1**, which a module names in its Meta section (03 §2.2).

No code comes with this document. The issues of M8 that build it are named where they begin.

---

## 0. Choices made here

They are binding like the rest of the contract. Values marked **Proposed** stand until M8 has measured host calls in Durable Objects.

| # | Choice | Section |
|---|---|---|
| A1 | **Every host function takes a capability as its first argument**, the clock and the log too. There is no host function a program can call by its declaration alone, so what a function can reach is what it was handed | §3 |
| A2 | **A capability names a resource of the deployment.** The deployment declares its resources by name (a bucket and a key prefix, a URL prefix, a database, sandboxes and Containers by a prefix of their names); a shard has one capability for each, the same term in every life. A program cannot make one, and cannot narrow one | §2 |
| A3 | **To hold the term is to hold the right.** A capability is passed like any term: in the arguments of a spawn, in a message within the shard, in the state of a durable actor. There is no table of which actor holds what | §2.3 |
| A4 | **A resource that the deployment takes away is revoked everywhere at once.** Its capability stays a term and names nothing: a call with it is `denied` | §2.4 |
| A5 | **A capability does not cross shards**, in version 1 as before. It can be added without a change to what is here | §2.5 |
| A6 | **Everything of a call is checked at the instruction**: the capability, its kind, its rights, its scope and the shape of the arguments. A call that fails a check raises there and no request is made | §3.2 |
| A7 | **A call has a class that says what may happen twice**: one that can be made again is made again; one whose service knows the key of the request is asked again with the key; one that is neither is marked as begun before it is made, and after a loss in the middle it is answered `interrupted` and not made again | §5 |
| A8 | **The shard ends a call that takes too long**, by the time it is told, with `{error, timeout}`. A host need not keep a deadline, and a reply comes whatever the service does | §5.4 |
| A9 | **A root actor gets its capabilities from the deployment**, by the entry it was started through, never from the request that started it | §2.6, §8 |
| A10 | **A caller from outside has a key of the deployment**, with the entries it may start and the names it may reach, in place of the one token | §8 |

---

## 1. Terms used here

| Term | Meaning |
|---|---|
| **Host function** | What `HOST_CALL` names: an atom such as `clock.now` (03 §2.5) |
| **Resource** | A thing outside the shard that the deployment lets its programs use, declared under a name (§2.1) |
| **Kind** | What sort of thing a resource is: `clock`, `random`, `log`, `http`, `r2`, `d1`, `sandbox`, `container` |
| **Scope** | The part of a kind's things a resource covers: a prefix of URLs, of keys or of names |
| **Request** | An asynchronous call that was committed with its turn and is not yet answered |
| **Class** | What may be done with a request after a loss: made again, asked again, or neither (§5) |
| **Entry** | A way to start a root actor that the deployment declares: a module, a function, and the resources it is granted (§2.6) |

---

## 2. Capabilities

### 2.1 Resources

A deployment declares a list of resources. Each has:

| Field | |
|---|---|
| `name` | 1 to 64 bytes of UTF-8, unique in the deployment |
| `kind` | One of the kinds of §1 |
| `rights` | A set of `read` and `write`. What each allows is in the tables of §4 |
| `scope` | Bytes, by the kind: see below. At most 1,024 |
| `keyed` | Whether the service behind it recognises the key of a request (§5.2). Only for `http` and `container` |

| Kind | Scope | A call is inside it when |
|---|---|---|
| `clock`, `random`, `log`, `d1` | Empty | Always |
| `http` | A URL: `https://`, a host, and a path that ends with `/` | The URL of the request begins with the scope's bytes. A URL of a request is absolute, is `https`, has no user part and no fragment, and is at most 8,192 bytes |
| `r2` | A prefix of keys, which may be empty | The key begins with it |
| `sandbox`, `container` | A prefix of names, which may be empty | The name begins with it |

The scope of `http` ends with `/` so that a prefix cannot be continued into another host or another directory. Which bucket, database, sandbox class or Container class stands behind a name is the host's to know (a binding of the Worker) and is no part of what the shard is told.

The host gives the shard the list before it opens it, in every life (§9.1). The list is the deployment's as it is then.

### 2.2 The capability of a resource

A Capability is `(shard, serial)` (01 §1.3). A shard has **one capability for each name of a resource it was ever given**, and keeps which serial belongs to which name in the table `capability` (§7.1). The serial is taken from the counter of capabilities (05 §7) when the name is first seen, at an activation, and is never given to another name.

So a capability is the same term in every life of its shard, a durable actor finds its capabilities good after a recovery, and the table grows only with the names a deployment has ever used: at most `max_capabilities` (§6), beyond which a shard does not open.

What a capability allows is what its resource says **now**: kind, rights and scope are read from the list of the life that runs, not stored. A deployment that widens or narrows a resource does so for every holder.

### 2.3 Holding one

A capability is a term. Whoever has the term may use it, and an actor gives another the right by giving it the term:

- in the arguments of `SPAWN*`, which is how a spawner grants (this is the grant that 05 §5.1 left open: `opts` gets no key for it);
- in a message to an actor of the same shard;
- in what it keeps, which for a durable actor is stored with its continuation (02 §5, the Storage context).

There is no way to ask for a capability: no instruction and no host function gives one that the caller did not already hold. A program cannot make a capability that allows less than one it holds (§12).

### 2.4 A resource that is gone

A capability whose name is not in the list of the life that runs is **revoked**. It is still a term, it is equal to itself, and `IS_CAP` holds of it. A call with it raises `denied` (§3.2). If the deployment declares the name again, the capability is good again, with what the resource then says.

### 2.5 Other shards

A capability is not sent to another shard: `SEND` and `EXIT_SIGNAL` raise `badarg` as before (02 §5.1), and a reason that holds one is told there as `invalid_reason` (05 §4.1). Contract 02 §5 said this would be decided here. It stays, for these reasons:

- A serial means something only in the shard that issued it, and the shard that is asked to act must check the call itself (A6).
- An actor is spawned in its spawner's shard, and a root actor gets its capabilities from the deployment wherever it is placed (§2.6). So no program is stopped by it today.

Every shard of a namespace is given the same resources, so a later version can carry a capability as the name of its resource, which the receiving shard looks up in its own table. Nothing here is in the way of that.

### 2.6 Root actors

An actor that is started from outside cannot be handed a term by its caller: input from outside holds no Capability (02 §5). The deployment declares **entries**:

| Field | |
|---|---|
| `name` | 1 to 64 bytes, unique in the deployment |
| `module`, `function` | What is started |
| `durable` | Whether the actor is durable |
| `grants` | Names of resources, at most 32 |

A start through an entry gives the function one argument before those of the request: a **Map from the name of each granted resource, as a Binary, to its capability**. A resource that is named and not declared is left out of the map. The keys are Binaries and not Atoms so that a deployment's names never touch the atom table.

Which entries a caller may use is §8. A start that names a module and a function directly, as before M8, is still there for a caller with the right to it (§8) and grants nothing.

---

## 3. Calling

### 3.1 The instruction

`HOST_CALL h n` (04 §2) names entry `h` of the module's Host calls table and takes `n` arguments. The function and the number of its arguments are those of the tables in §4.

At load (03 §5.2), the host ABI of the module must be 1 (`unsupported_abi`), every name in its Host calls table must be a function of §4, and every `HOST_CALL` of its code must pass the number of arguments that function takes. A module that fails either of the last two is refused with `unknown_host_call`.

### 3.2 The checks

Made at the instruction, in this order. The first that fails decides, and then no request is made and nothing is charged beyond the check.

| Check | Otherwise raises |
|---|---|
| The first argument is a Capability | `badarg` |
| The other arguments have the types and the bounds the function asks (§4) | `badarg` |
| The capability is of this shard, has a resource in this life (§2.4), and the resource is of the function's kind | `denied` |
| The resource has the right the call needs (§4) | `denied` |
| The call is inside the scope (§2.1) | `denied` |
| For an asynchronous call: the arguments, encoded, are at most `max_message_bytes` (02 §6) | `system_limit` |
| For an asynchronous call: the actor has fewer than `max_actor_requests` requests, and the shard fewer than `max_requests` (§6) | `system_limit` |

`denied` is an error of class `error` like `badarg`, and can be caught. A program cannot tell a capability that was revoked from one of the wrong kind or the wrong scope; a deployment can, from its own list.

### 3.3 An immediate call

Gives its result as the term the instruction pushes. Its result is not part of the committed state (05 §9): a turn that is lost and runs again may be given another.

### 3.4 An asynchronous call

Pushes a new Reference and is an effect of the turn (05 §2.2). It counts as one message of its turn, with the encoded size of its arguments, against what a turn may send (05 §3.5). When the turn commits it becomes a **request**; if the turn aborts, nothing came of it.

For every request exactly one message arrives at the actor that made it, if it still exists (05 §9):

```
{host_reply, Ref, {ok, Value}}
{host_reply, Ref, {error, Reason}}
```

`Value` is by the function (§4). `Reason` is one of:

| Reason | |
|---|---|
| `timeout` | The request was not answered in its time (§5.4). What was asked may have happened, or may still |
| `interrupted` | The request was begun and what came of it is not known, and it is not made again (§5.3). What was asked may have happened |
| `denied` | The resource was taken away or narrowed between the instruction and the time the host acted |
| `not_found` | The thing asked for is not there: an object, a file |
| `too_large` | The result does not fit `max_message_bytes` (05 §9) |
| `unavailable` | The service could not be reached, or refused for a reason that is not the request's: it was not acted on |
| `{failed, Text}` | The service acted and reports a failure: `Text` is a Binary of at most 1,024 bytes that says what, for a person to read |

The reply is a message like any other: it counts for the mailbox, is never refused by a full one (as `'DOWN'` is not, 05 C23), and brings a durable actor that was dropped from memory back like any message (06 §8.3).

### 3.5 An actor that ends

When an actor exits, its requests end with it: nothing arrives for them (05 §4.1), their rows are deleted in the transaction of the exit, and the host is told that they are no longer wanted (§9.3). What was asked of a service may have happened all the same.

---

## 4. The functions

`Cap` is the capability. A Binary that is said to be text must be UTF-8. `Opts` is a Map that may be empty; its one key in version 1 is `timeout`, an Integer of milliseconds from 1 to the function's greatest (§5.4). A Map with a key that is not named is `badarg`.

### 4.1 Immediate

| Function | Arguments | Gives | Right | |
|---|---|---|---|---|
| `clock.now` | `Cap` | An Integer: milliseconds since 1970 | — | The time the shard was last told (05 §3.4). It does not move within a slice, and never goes back |
| `random.bytes` | `Cap`, `N`: 0 to 1,024 | A Binary of `N` bytes | — | From the host's source of randomness, fit for secrets |
| `log.write` | `Cap`, `Level`: `debug`, `info`, `warn` or `error`; `Text`: a Binary of text, at most 4,096 bytes | `ok` | — | A line for the operator. It is written when the instruction runs, so a turn that aborts leaves its lines, and a turn that runs again writes them again. Nothing of it can be read back by a program |

The clock is the shard's own time, so a log of events replays it without a record of its own. The other two reach the host during the instruction (§9.2) and are what a deterministic host records.

### 4.2 `http`

| Function | Arguments | Right |
|---|---|---|
| `http.fetch` | `Cap`, `Request`, `Opts` | `read` for the methods `GET` and `HEAD`; `write` for every other |

`Request` is a Map: `method` (a Binary, upper case; `GET` if absent), `url` (a Binary of text, required), `headers` (a list of `{Name, Value}`, both Binaries; none if absent), `body` (a Binary; none if absent).

`Value` is a Map: `status` (an Integer), `headers` (as above, names in lower case), `body` (a Binary).

- A redirect is not followed: it would leave the scope. It is given as its status.
- Any status is `{ok, …}`: the service answered. `unavailable` is for no answer.
- For a method that needs `write` the host adds the header `Idempotency-Key` with the key of §5.1. A program cannot set that header.

### 4.3 `r2`

| Function | Arguments | `Value` | Right |
|---|---|---|---|
| `r2.get` | `Cap`, `Key`, `Opts` | A Binary | `read` |
| `r2.put` | `Cap`, `Key`, `Bytes`, `Opts` | `true` | `write` |
| `r2.delete` | `Cap`, `Key`, `Opts` | `true` if there was an object, else `false` | `write` |
| `r2.list` | `Cap`, `Prefix`, `Opts` | A Map: `keys` (a list of Binaries, in order, at most 1,000), `more` (`false`, or the key to go on from) | `read` |

`Key` and `Prefix` are Binaries of text of at most 1,024 bytes, inside the scope. `Opts` of `r2.get` may also have `offset` and `length` (Integers), for a part of an object that does not fit a message; `Opts` of `r2.list` may have `from` (a key to go on from) and `limit` (1 to 1,000).

### 4.4 `d1`

| Function | Arguments | `Value` | Right |
|---|---|---|---|
| `d1.query` | `Cap`, `Sql`, `Params`, `Opts` | A Map: `columns` (a list of Binaries), `rows` (a list of lists), `changes` (an Integer) | `write` |

`Sql` is a Binary of text with one statement. `Params` is a list of at most 100 of: an Integer, a Float, a Binary of text, `{blob, Binary}`, `undefined` for NULL. A value in a row is one of the same.

A database has no scope, and a statement cannot be held to reading by anything a host can check cheaply: a capability of kind `d1` is the whole database, and needs `write`.

### 4.5 `sandbox`

A sandbox is a Linux user space in an object of its own, with files that last and no process between two commands (the project `agentexes_sandbox`, whose documents are to become `docs/sandbox/` here). It is addressed by a name; a name that was never used is a new sandbox.

| Function | Arguments | `Value` | Right |
|---|---|---|---|
| `sandbox.exec` | `Cap`, `Name`, `Request`, `Opts` | A Map: `status` (`exited`, `signaled`, `timeout` or `deadlock`), `code` (an Integer), `stdout`, `stderr` (Binaries), `truncated` (`true` or `false`) | `write` |
| `sandbox.read` | `Cap`, `Name`, `Path`, `Opts` | A Binary | `read` |
| `sandbox.write` | `Cap`, `Name`, `Path`, `Bytes`, `Opts` | `true` | `write` |

`Name` is a Binary of 1 to 64 bytes of letters, digits, `_` and `-`, inside the scope. `Request` is a Map: `cmd` (a Binary of text, required), `stdin` (a Binary), `limit` (an Integer: the most instructions the command may run).

A `status` of `timeout` is the sandbox's own: the command reached `limit`. It is an answer and comes as `{ok, …}`. `{failed, Text}` with the texts `out_of_memory` and `no_room` says the work does not fit a sandbox (it belongs in a Container).

### 4.6 `container`

| Function | Arguments | `Value` | Right |
|---|---|---|---|
| `container.request` | `Cap`, `Name`, `Request`, `Opts` | As of `http.fetch` | `read` for `GET` and `HEAD`; `write` for every other |

`Name` is as a sandbox's and names an instance of the resource's Container class, which is started when it is not running. `Request` is as of `http.fetch` with `path` (a Binary of text that begins with `/`) in place of `url`. Nothing in a Container lasts (specification §12.3).

---

## 5. What is promised of a request

### 5.1 The key

A request has the idempotency key of 05 §9: the Pid of its actor, the number of the turn, and its index among the asynchronous calls of the turn. As text it is

```
s<shard>.a<serial>.t<turn>.c<index>
```

with the numbers in decimal. The host puts the name of the deployment before it where a service is shared by several. A Pid is never used again (01 §1.3), so a key is never used again.

### 5.2 Classes

| Class | Means | After the shard lost its memory with the request unanswered |
|---|---|---|
| **Again** | Making the request twice comes to what making it once does, or it changes nothing | It is made again |
| **Keyed** | The service is given the key and knows a key it has seen: it answers with what came of the first, or that it does not know | It is asked again, with the key |
| **Once** | Neither | If it was not begun, it is made. If it was begun, it is answered `interrupted` and not made |

| Function | Class |
|---|---|
| `http.fetch`, `container.request` with `GET` or `HEAD` | Again |
| `http.fetch`, `container.request` with another method | Keyed if the resource is `keyed`, else Once |
| `r2.get`, `r2.list`, `sandbox.read` | Again |
| `r2.put`, `r2.delete`, `sandbox.write` | Again: the same bytes under the same key, or nothing under it, twice |
| `d1.query` | Once |
| `sandbox.exec` | Keyed |

Two things follow and are a program's to know:

- An **Again** write that is made a second time is made later. If another actor wrote the same key in between, the second making puts the first value back. A program that shares keys between writers orders them itself.
- A **Keyed** service may answer that it does not know what came of a request it began: a command of a sandbox that was lost while it ran and had already changed files is such. That is `interrupted`.

The class is decided by the shard at the instruction, from the function, the method and the resource as it is then, and is part of the request.

### 5.3 Begun

A request of the class Once is made in two steps. The host first tells the shard that it is about to make it (§9.3), the shard marks the request **begun** in its store, and only when that is committed does the host act. So for such a request the store always says whether a service may have seen it:

- not begun: no service saw it. After a loss it is given to the host like a new one;
- begun and unanswered after a loss: the shard answers it `{error, interrupted}` itself, in its recovery, and the host is not given it.

This costs a commit for each request of the class Once, and nothing for the others. A host takes the two steps for every such request and need not know whose it is; for one of a volatile actor the mark is in memory only, as the request is, and both are lost with the actor (§7.2).

What is promised, then: the reply is delivered once (05 §9); a request of the class Once reaches its service at most once; one of the class Again at least once, unless it timed out first; one of the class Keyed as its service makes of the key.

### 5.4 Time

A request has a time by which it must be answered: the time the shard knew at the commit plus the `timeout` of its `Opts`, or the function's default.

| Function | Default | Greatest |
|---|---|---|
| `http.fetch`, `r2.*`, `d1.query`, `sandbox.read`, `sandbox.write` | 30 s | 300 s |
| `sandbox.exec` | 60 s | 600 s |
| `container.request` | 60 s | 900 s |

**Proposed.** When the shard is told a time at or past it, the request is answered `{error, timeout}`, and the host is told that it is no longer wanted. A result that comes later is dropped. The times of requests count for the time a shard reports as its next (07 §3.3), so an object that has only requests is brought back for them.

The shard's time stands still while its object is out of memory, and is told again at the next life: a request that was unanswered across a loss is timed out then, before it would be made or asked again.

---

## 6. Limits and charges

Per-namespace parameters, as those of 05 §3.5. **Proposed.**

| Parameter | Default |
|---|---|
| `max_capabilities`: names of resources a shard has ever been given | 1,024 |
| `max_actor_requests`: requests of one actor that are unanswered | 16 |
| `max_requests`: requests of a shard that are unanswered | 1,024 |

The arguments of a request and a result are each at most `max_message_bytes` (02 §6). How many requests a host acts on at once is the host's, by what its platform lets it hold open; the others wait with it, and their time runs.

**Charges.** `HOST_CALL` is of class W (04 §2). An immediate call is charged a fixed amount, and `random.bytes` and `log.write` by their bytes besides. An asynchronous call is charged like a `SEND` of its arguments, which it encodes, and a fixed amount for the request. The amounts are set with the code and written into specification §9.3, as every charge is.

**The budget.** A request of a volatile actor counts for the memory of its shard by the bytes of its arguments, and is part of what admission is held against (specification §7.6). A stored request counts as a stored record of a channel does (08 §8): not for admission.

---

## 7. What is stored

### 7.1 `capability`

| Table | Key | Value |
|---|---|---|
| `capability` | `serial:u64be` | `name: text` |

One row for each name of a resource the shard was ever given, written in the transaction of the activation that first saw the name. A row is never deleted and never changed. At activation the shard reads the table whole, which `max_capabilities` bounds.

### 7.2 `host_call`

| Table | Key | Value |
|---|---|---|
| `host_call` | `serial:u64be` of the request's Reference | `actor:uleb(64) turn:uleb(64) index:uleb(32) function:u8 class:u8 begun:u8 until:uleb(64) name:text`, then the arguments after the capability, each a `term` |

One row for each unanswered request of a **durable** actor (the table 06 §5 kept the name for). `name` is the resource's. The row is written in the transaction that commits the turn, changed when the request is marked begun (§5.3), and deleted in the transaction that stores the reply in the mailbox, that times the request out, or in which its actor exits.

A request of a volatile actor is in memory only. A loss of memory takes the actor (06 §7.2) and its requests with it; what was asked of a service may have happened.

A recovery reads the table whole, as it reads `outbox` (08 §7.4): what is in it is work under way, which `max_requests` bounds. It answers the begun requests of the class Once (§5.3) and holds the others for the host.

### 7.3 A capability in a continuation

Nothing new: a Capability is a term of the Storage context (02 §5) and is encoded in a continuation and a stored message as it always was.

### 7.4 The format of the store

A store that holds a row of `capability` or of `host_call` has the format **3** (06 §5.1), written in the first transaction that writes such a row. A build of this contract reads 1, 2 and 3; a build of M7 refuses 3.

A shard gets format 3 at the first activation at which its deployment declares a resource. So a deployment that declares none stays readable by the release before, and a release is kept before resources are declared (specification §11).

---

## 8. Callers from outside

Until M8 one bearer token opens everything (specification §10.7). In its place a deployment has **keys**. A key has a name, a secret that the caller sends as the bearer token, and rights:

| Right | Allows |
|---|---|
| `start` | Starting a root actor through the entries it lists (§2.6) |
| `reach` | Asking, sending to and stopping the actors under the names that begin with the prefixes it lists |
| `address` | Asking, sending to and stopping an actor by an address the gateway gave (specification §10.6) |
| `admin` | Everything else: the door of a shard, the registry, the modules, and a start without an entry |

- A request is held against the key whose secret it carries, in the gateway, before any shard is asked. One that goes beyond the key is answered `403` and reaches no shard.
- A secret is never in the repository or in the registry, which may hold a digest of it.
- A key says nothing of resources. What a root actor may reach is its entry's (A9): a caller chooses among the entries its key lists and gets what those grant.
- The token of the deployment as it is today is the key with `admin`, and stays the one the scripts and the pipeline use.

What a caller sends and is given is unchanged: terms without identity (02 §5). A capability is never given to a caller; in an answer it is shown as contract 02 §10 shows it and cannot come back.

---

## 9. The boundary

What contract 07 gets for this contract, with the issue that builds each. Each raises the number of the boundary when it is built (07 §1.2). The layouts are in the words of 07 §2.3.

### 9.1 Resources (the issue of capabilities)

| Export | Input | |
|---|---|---|
| `ravm_resources(len: i32) → i32` | A `uleb` count, and for each: `name: text`, `kind: u8`, `rights: u8`, `keyed: u8`, `scope: bytes` | Before `ravm_open`, like the modules (07 §3.1). Names in ascending order, each once. A second call replaces the first |
| `ravm_start(len: i32) → i32` | As `ravm_spawn` (07 §3.4) without `about`, then a `uleb` count of at most 32 and that many `name: text` | A root actor with the map of §2.6 as its first argument. Output as of `ravm_spawn` |

`kind` is 1 `clock`, 2 `random`, 3 `log`, 4 `http`, 5 `r2`, 6 `d1`, 7 `sandbox`, 8 `container`. `rights` is 1 for `read`, 2 for `write`, 3 for both. A list that is not well formed is `bad_input`; one that would take the table past `max_capabilities` fails `ravm_open` with `system_limit`.

The entries and the keys of §8 are the host's and the gateway's and do not cross the boundary: a host turns an entry into a call of `ravm_start`.

### 9.2 Immediate calls (the issue of immediate host calls)

| Import | |
|---|---|
| `random(at, len: i32) → i32` | 0. Fills `len` bytes of the module's memory at `at` |
| `log(level, at, len: i32) → i32` | 0. Takes a line: `level` 0 `debug` to 3 `error` |

Both return in the call (07 §6.1), do not fail and do not touch the store. They are the first imports that are not the store's (07 H3). `clock.now` needs none.

### 9.3 Requests (the issue of host calls through the boundary)

New records of `ravm_take` (07 §3.6), given like the others only for what is committed:

| Record | Layout |
|---|---|
| A request to make | `0x04`, `ref: u64`, `actor: u64`, `turn: uleb`, `index: uleb`, `function: u8`, `class: u8`, `until: i64`, `name: text`, a `uleb` count and that many `term`: the arguments after the capability |
| A request that is no longer wanted | `0x05`, `ref: u64` |

`function` is the place of the function in the order of §11, from 1. `class` is 0 Again, 1 Keyed, 2 Once. After a recovery the first `ravm_take` gives every request the shard holds for the host again.

| Export | Input | |
|---|---|---|
| `ravm_begun(len: i32) → i32` | `ref: u64` | Marks a request of the class Once begun (§5.3). An input (07 §3.4): the host follows it with `ravm_run` or `ravm_persist` and acts only when nothing is left open. 0 if there is no such request |
| `ravm_result(len: i32) → i32` | `ref: u64`, `term` | The result, `{ok, Value}` or `{error, Reason}`, decoded as input from outside (02 §5). 1 if a reply was delivered, 0 if the request is not there any more. A result for a request of the class Once that is not begun is `bad_input` |

### 9.4 What a host does

1. It gives the resources before it opens the shard, from the deployment as it is.
2. It makes a request only after it took it with `ravm_take`, which is after its commit (07 §6.2).
3. For the class Once it calls `ravm_begun`, has it committed, and then acts.
4. It checks the request against the resource as it has it (kind, rights, scope) before it acts, and answers `denied` if it does not hold: the shard checked against the list it was given, and the host is the one that reaches the service.
5. It gives each result once, as an input, and follows it with a commit.
6. It drops what it holds of a request it is told is no longer wanted, and ends what it can of it.
7. It need keep nothing of a request across the loss of its instance: the next life is given what is still to do.

---

## 10. What the earlier documents get

| Document | Change |
|---|---|
| Contract 02 §5 | A capability stays out of the Channel context; the sentence that M8 would decide points to §2.5 here |
| Contract 03 §5.2 | The check of the number of arguments of a `HOST_CALL` at load (§3.1) |
| Contract 05 §5.1, §9 | The grant at spawn is the arguments (§2.3); the ABI is this contract |
| Contract 05 §11 | The atoms of §11 here, with the code |
| Contract 06 §5 | `capability` and `host_call`, and the format 3 (§7) |
| Contract 07 | The exports, imports and records of §9, each with its code |
| Specification §10.7, §12, §13 | Keys in place of the one token; the functions and the classes |

The pointers are changed with this document. What needs code to be true is changed with the code.

---

## 11. Atoms

Pre-registered in every shard with the code of this contract (05 §11), so that a result can be decoded as input from outside:

| Group | Atoms |
|---|---|
| Functions, in the order of their numbers | `clock.now`, `random.bytes`, `log.write`, `http.fetch`, `r2.get`, `r2.put`, `r2.delete`, `r2.list`, `d1.query`, `sandbox.exec`, `sandbox.read`, `sandbox.write`, `container.request` |
| Raised | `denied` |
| Reasons | `interrupted`, `not_found`, `unavailable`, `failed` (with `timeout` and `too_large`, which are there) |
| Keys | `method`, `url`, `path`, `headers`, `body`, `status`, `offset`, `length`, `from`, `limit`, `keys`, `more`, `columns`, `rows`, `changes`, `cmd`, `stdin`, `stdout`, `stderr`, `code`, `truncated` |
| Values | `debug`, `info`, `warn`, `blob`, `exited`, `signaled`, `deadlock` |

---

## 12. What this version leaves out

| | Why, or when |
|---|---|
| A capability that allows less than another, made by a program | It would need rows that are made at run time and a rule for when one is dropped. A deployment narrows by declaring another resource |
| A capability in a message to another shard | §2.5 |
| The tables of programs (06 §2.6): how a program reads and writes them | A contract of its own, after M8 |
| Introspection as a host function (specification §12.1) | M9, with tracing |
| A call to an AI model | A resource of kind `http` reaches one today; a kind of its own when what it needs beyond that is known |
| A stream as a result, and a result larger than a message | `r2.get` reads a part; otherwise later |
| A request that a program takes back | Later. An actor that ends takes its requests with it (§3.5) |
| Moving work from a sandbox to a Container | With Containers, in M8: the platform starts the Container and names the sandbox's transfers to it |
