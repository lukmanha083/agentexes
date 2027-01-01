# Contract 09 — Host calls and capabilities

**Status:** Proposed
**Milestone:** RAVM M8
**Refines:** `specification.md` §10.7, §12
**Depends on:** contracts 01 (terms), 02 (RTF), 03 (module format), 04 (instructions), 05 (execution), 06 (persistence), 07 (the host boundary), 08 (shard channels)

Until M8 a program cannot reach anything outside its shard: `HOST_CALL` is an instruction no host answers, and a Capability is a term nothing makes. This document says which host functions there are, what each takes and gives, what a capability is and where one comes from, what is promised of a call when the shard or the service is lost in the middle of it, what is stored, and what crosses the boundary.

Contract 05 §9 fixed how a host call fits into a turn and stands: an immediate call gives its result in the turn, an asynchronous one gives a Reference, is an effect of the turn, and is answered by exactly one `{host_reply, Ref, Result}`. Contract 03 §2.5 fixed how a module declares the functions it calls, and contract 04 the instruction. This contract is the **host ABI, version 1**, which a module names in its Meta section (03 §2.2).

The issues of M8 that build it are named where they begin. Built so far, in `ravm-core`: the immediate functions of §4.1, the checks at load and at the instruction (§3.1, §3.2) and the capabilities of a shard (issue #209); the asynchronous functions of §4.2 to §4.4 with their requests, replies, classes and times (§3.4, §3.5, §5), the limits and charges of §6, and the rows of §7 with the format 3 (issue #210). The functions of §4.5 are built since the issue of the sandbox (#218): the shard holds a name, a path and a command against the resource, a command has the time of §5.4, and a Durable Object reaches the object of a sandbox by a binding of its class (`platform.md` §30). The function of §4.6 is built since the issue of Containers (#213): the shard holds a name, a method and a path against the resource, and a Durable Object reaches the object of a Container by a binding of its class, which starts the instance (`platform.md` §31), and gives it the files of the sandbox of its name when the deployment says so (`platform.md` §33). The boundary (§9) has all of it since the number 8 of contract 07: the resources, the start of an actor that is granted some, the two imports of the immediate calls, and the requests with their results, in `ravm-cf` and on both sides of `ravm-wasmtime`. A Durable Object is a host of §9.4 since the issue of host calls in it: it makes the requests of `http.fetch`, `r2.*` and `d1.query` after their commit, by the bindings of its Worker, six at once, and its alarm brings back an object that ended with one under way (`platform.md` §28). The native host (`ravm-host`) is one of the immediate calls: it declares `clock`, `random` and `log` to every life of its shard, and starts its first actor with those it is told to grant. A deployment of Durable Objects keeps its resources, its entries and the digests of its keys in its registry (specification §10.3) since the issue of capabilities: the bootstrap writes them from `deployment.json` and gives every shard the resources, the gateway starts through an entry by `ravm_start`, and holds every request against its key (§8; `platform.md` §29).

---

## 0. Choices made here

They are binding like the rest of the contract. Values marked **Proposed** stand until M8 has measured host calls in Durable Objects.

| # | Choice | Section |
|---|---|---|
| A1 | **Every host function takes a capability as its first argument**, the clock and the log too. There is no host function a program can call by its declaration alone, so what a function can reach is what it was handed | §3 |
| A2 | **A capability names a resource of the deployment.** The deployment declares its resources by name (a bucket and a key prefix, a URL prefix, a database, sandboxes and Containers by a prefix of their names); a shard has one capability for each that it has granted, the same term in every life. A program cannot make one, and cannot narrow one | §2 |
| A3 | **To hold the term is to hold the right.** A capability is passed like any term: in the arguments of a spawn, in a message within the shard, in the state of a durable actor. There is no table of which actor holds what | §2.3 |
| A4 | **A resource that the deployment takes away is revoked for every holder.** Its capability stays a term and names nothing: a call with it is `denied`, by the host as soon as the host has the new list, and by a shard from its next life | §2.4 |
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
| `keyed` | Whether the service behind it recognises the key of a request (§5.2). Only for `http`, `container` and `sandbox` |

| Kind | Scope | A call is inside it when |
|---|---|---|
| `clock`, `random`, `log`, `d1`, `inspect` | Empty | Always |
| `http` | A URL: `https://`, a host in lower case, and a path that ends with `/`, without a query and without an upper-case letter anywhere | The URL of the request begins with the scope's bytes. A URL of a request is absolute, is `https`, has no user part and no fragment, is at most 8,192 bytes, and its path has no segment that is `.` or `..`, no backslash, and none of `%2e`, `%2f` and `%5c` in any case of their letters: nothing a service could decode into a dot segment or into another boundary of the path. A URL that is not so is `badarg` |
| `r2` | A prefix of keys, which may be empty | The key begins with it |
| `sandbox`, `container` | A prefix of names, which may be empty | The name begins with it |

The scope of `http` ends with `/` so that a prefix cannot be continued into another host or another directory, and a path has no dot segment so that nothing a service or a library resolves leads out of it. The host sends the URL with the bytes that were checked, and does not send one that its platform would change (§9.4). Which bucket, database, sandbox class or Container class stands behind a name is the host's to know (a binding of the Worker) and is no part of what the shard is told.

A resource of kind `http` or `container` may also have **headers that the host adds** to every request made through it: a credential of the service. They are the host's, kept as its secrets are, and are no part of what the shard is told; a program neither sees them nor can set a header of the same name (§4.2). So a program holds the right to use a service and never the secret that proves it.

The host gives the shard the list before it opens it, in every life (§9.1). The list is the deployment's as it is then; where a deployment keeps it is the host's. A deployment of Durable Objects keeps it in its registry, with what stands behind each name (the name of a binding, and for a header the name of a secret, never the secret), and gives it to the object of every shard, which keeps it beside what it activates itself from and gives it to the shard at every activation: so a list that changes is the shard's from its next life, and the host's, for the requests it makes, as soon as the object is given it (§2.4). A deployment that points a name at another thing of the same kind does so for every holder, and for requests that are under way: it is the deployment's to give the other thing another name.

### 2.2 The capability of a resource

A Capability is `(shard, serial)` (01 §1.3). A shard has **one capability for each name of a resource it has ever granted** (§2.6), and keeps which serial belongs to which name in the table `capability` (§7.1). The serial is taken from the counter of capabilities (05 §7) when the name is first granted, and is never given to another name.

So a capability is the same term in every life of its shard, a durable actor finds its capabilities good after a recovery, and the table grows only with the names a shard has ever granted: at most `max_capabilities` (§6). A name beyond that is not granted (§2.6), and the shard runs on.

What a capability allows is what its resource says **now**: kind, rights and scope are read from the list of the life that runs, not stored. A deployment that widens or narrows a resource does so for every holder.

### 2.3 Holding one

A capability is a term. Whoever has the term may use it, and an actor gives another the right by giving it the term:

- in the arguments of `SPAWN*`, which is how a spawner grants (this is the grant that 05 §5.1 left open: `opts` gets no key for it);
- in a message to an actor of the same shard;
- in what it keeps, which for a durable actor is stored with its continuation (02 §5, the Storage context).

There is no way to ask for a capability: no instruction and no host function gives one that the caller did not already hold. A program cannot make a capability that allows less than one it holds (§12).

### 2.4 A resource that is gone

A capability whose name is not in the list of the life that runs is **revoked**. It is still a term, it is equal to itself, and `IS_CAP` holds of it. A call with it raises `denied` (§3.2). If the deployment declares the name again, the capability is good again, with what the resource then says.

A shard has the list it was opened with for as long as it lives, and a host has the deployment's. So when a resource is taken away or narrowed, an asynchronous call is refused from then on, by the host before it acts (§9.4), and an immediate call from the shard's next life. A host that must have it sooner ends the instance (07 §6.4). A resource that is added or widened is there from the next life.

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

A start through an entry gives the function one argument before those of the request: a **Map from the name of each granted resource, as a Binary, to its capability**. A resource that is named and not declared is left out of the map, and so is one that would be the shard's first grant of a name past `max_capabilities`; the host is told how many were left out (§9.1), for the operator. The keys are Binaries and not Atoms so that a deployment's names never touch the atom table.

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
| For an asynchronous call: the arguments after the capability are terms that mean something outside the shard (the External context of 02 §5: no Pid, Reference, Closure or Capability among them) | `badarg` |
| For an asynchronous call: the arguments, encoded, are at most `max_message_bytes` (02 §6) | `system_limit` |
| For an asynchronous call: the actor has fewer than `max_actor_requests` requests, and the shard fewer than `max_requests` (§6), and the arguments of the shard's requests are less than `max_request_bytes`, each counted with the asynchronous calls this turn has made already | `system_limit` |

The limits of the shard are held against the requests that are committed when the instruction runs. Turns of several actors that are under way at once can so take a shard past them, by no more than those turns ask; they are bounds of what a shard is asked to hold, not of a count that is exact.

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
| `quota` | The namespace is over a quota of this kind of call, or of the names it reaches (contract 10 §2.4): the host did not make the request in this life |
| `invalid` | The host cannot make the request as it was asked: a header or a method its platform does not send, a value it cannot give a service. It was not acted on |
| `{failed, Text}` | The service acted and reports a failure, or gave what is no term (a number that is no Float of contract 01): `Text` is a Binary of at most 1,024 bytes that says what, for a person to read. The shard gives `{failed, <<"atom_limit">>}` itself for a result with more new atoms than its table has room for (02 §7.5) |

The limit of `max_message_bytes` is held of `{ok, Value}` or `{error, Reason}`, as 05 §9 says; the message around it may be the few bytes of its tag and Reference larger.

The reply is a message like any other: it counts for the mailbox, is never refused by a full one (as `'DOWN'` is not, 05 C23), and brings a durable actor that was dropped from memory back like any message (06 §8.3).

### 3.5 An actor that ends

When an actor exits, its requests end with it: nothing arrives for them (05 §4.1), their rows are deleted in the transaction of the exit, and the host is told that they are no longer wanted (§9.3). What was asked of a service may have happened all the same.

---

## 4. The functions

`Cap` is the capability. A Binary that is said to be text must be UTF-8. `Opts` is a Map that may be empty; its one key in version 1 is `timeout`, an Integer of milliseconds from 1 to the function's greatest (§5.4). A Map with a key that is not named is `badarg`, in `Opts` and in `Request` alike. An Integer that counts or measures (`offset`, `length`, `limit`) is not negative. Where no bound is given, a Binary is bounded by what the arguments of a call may be together (§3.2). The shard holds against a function what it can hold with a bounded look at the arguments, whatever their size: the shapes, the counts and the bytes that are held against a scope. Whether a body, a statement or a parameter that is said to be text is UTF-8 is the host's to see when it makes the request, and one that is not is answered `invalid`.

### 4.1 Immediate

| Function | Arguments | Gives | Right | |
|---|---|---|---|---|
| `clock.now` | `Cap` | An Integer: milliseconds since 1970 | — | The time the shard was last told (05 §3.4). It does not move within a slice, and never goes back |
| `random.bytes` | `Cap`, `N`: 0 to 1,024 | A Binary of `N` bytes | — | From the host's source of randomness, fit for secrets |
| `log.write` | `Cap`, `Level`: `debug`, `info`, `warn` or `error`; `Text`: a Binary of text, at most 4,096 bytes | `ok` | — | A line for the operator. It is written when the instruction runs, so a turn that aborts leaves its lines, and a turn that runs again writes them again. Nothing of it can be read back by a program. A host keeps `Text` as data of the line and never as lines of its own: a program cannot write what looks like the line of another |

The clock is the shard's own time, so a log of events replays it without a record of its own. The other two reach the host during the instruction (§9.2) and are what a deterministic host records.

Contract 10 §4 adds two more, of a resource of the kind `inspect`: `inspect.actor` and `inspect.shard`, which give what an actor of the shard and the shard are. Their result follows from the shard and its inputs, as the clock's does, and reaches no host.

### 4.2 `http`

| Function | Arguments | Right |
|---|---|---|
| `http.fetch` | `Cap`, `Request`, `Opts` | `read` for the methods `GET` and `HEAD`; `write` for every other |

`Request` is a Map: `method` (a Binary of 1 to 16 upper-case letters of ASCII; `GET` if absent), `url` (a Binary of text, required, as §2.1 says of a URL), `headers` (a list of at most 64 `{Name, Value}`, both Binaries, a name of 1 to 256 bytes, and names and values of at most 16 KiB together; none if absent), `body` (a Binary; none if absent).

`Value` is a Map: `status` (an Integer), `headers` (as above, names in lower case), `body` (a Binary).

- A redirect is not followed: it would leave the scope. It is given as its status.
- Any status is `{ok, …}`: the service answered. `unavailable` is for no answer.
- For a method that needs `write` the host adds the header `Idempotency-Key` with the key of §5.1.
- A `Request` with a header named `Idempotency-Key`, or named as a header the resource adds (§2.1), in any case of letters and whatever the method, is `badarg` at the instruction. The shard is told the names of the headers a resource adds, never their values (§9.1).
- A header's name is a token of RFC 9110 §5.6.2 (letters, digits and ``!#$%&'*+-.^_`|~``), so that no host can trim or fold it into the name of another header, and its value has no byte below `0x20` and not `0x7F`: otherwise `badarg`.

### 4.3 `r2`

| Function | Arguments | `Value` | Right |
|---|---|---|---|
| `r2.get` | `Cap`, `Key`, `Opts` | A Binary | `read` |
| `r2.put` | `Cap`, `Key`, `Bytes`, `Opts` | `true` | `write` |
| `r2.delete` | `Cap`, `Key`, `Opts` | `true`, whether or not there was an object: a request that is made again finds none | `write` |
| `r2.list` | `Cap`, `Prefix`, `Opts` | A Map: `keys` (a list of Binaries, in order, at most 1,000), `more` (`false`, or the key to go on from) | `read` |

`Key` and `Prefix` are Binaries of text of at most 1,024 bytes, inside the scope. `Opts` of `r2.get` may also have `offset` and `length` (Integers), for a part of an object that does not fit a message; `Opts` of `r2.list` may have `from` (a key to go on from) and `limit` (1 to 1,000).

### 4.4 `d1`

| Function | Arguments | `Value` | Right |
|---|---|---|---|
| `d1.query` | `Cap`, `Sql`, `Params`, `Opts` | A Map: `columns` (a list of Binaries), `rows` (a list of lists), `changes` (an Integer) | `write` |

`Sql` is a Binary of text with one statement. `Params` is a list of at most 100 of: an Integer, a Float, a Binary of text, `{blob, Binary}`, `undefined` for NULL. A value in a row is one of the same.

A database has no scope, and a statement cannot be held to reading by anything a host can check cheaply: a capability of kind `d1` is the whole database, and needs `write`.

### 4.5 `sandbox`

A sandbox is a Linux user space in an object of its own, with files that last and no process between two commands (the component `sandbox/` of this repository, with its documents in `sandbox/docs/sandbox/`). It is addressed by a name; a name that was never used is a new sandbox.

| Function | Arguments | `Value` | Right |
|---|---|---|---|
| `sandbox.exec` | `Cap`, `Name`, `Request`, `Opts` | A Map: `status` (`exited`, `signaled`, `timeout` or `deadlock`), `code` (an Integer), `stdout`, `stderr` (Binaries), `truncated` (`true` or `false`) | `write` |
| `sandbox.read` | `Cap`, `Name`, `Path`, `Opts` | A Binary | `read` |
| `sandbox.write` | `Cap`, `Name`, `Path`, `Bytes`, `Opts` | `true` | `write` |

`Name` is a Binary of 1 to 64 bytes of letters, digits, `_` and `-`, inside the scope. `Request` is a Map: `cmd` (a Binary of text, required), `stdin` (a Binary of text), `limit` (an Integer from 1: the most instructions the command may run; the sandbox's own if absent).

`Path` is a Binary of text of at most 1,024 bytes. A `status` of `timeout` is the sandbox's own: the command reached `limit`. It is an answer and comes as `{ok, …}`. `{failed, Text}` with the texts `out_of_memory` and `no_room` says the work does not fit a sandbox (it belongs in a Container).

- What a command printed is given as far as one message holds both: `stdout` and `stderr` are each cut to half of a message, and `truncated` is `true` then, as it is when the sandbox cut them itself. The status and the code of a command are never lost to its output.
- A file that is not there is `not_found`, for `sandbox.read`; a file longer than a message is `too_large`, and is read in parts by a command.
- **A sandbox that is lost under a request** (its object is ended by the platform, which what it had stored outlives) is the host's to mend, and comes to one reply. A file is read or written again. A command of a resource that is not `keyed` is asked about: the sandbox says whether what the command changed is stored, and whether the command had come to act outside the sandbox. One that left nothing anywhere is run again; any other is `interrupted`, since its changes are there and its output is lost, and it is not run twice. A command of a `keyed` resource is sent again with its key, and the sandbox answers with what came of the first, or that it does not know, which is `interrupted`.
- A sandbox is `keyed` when it keeps the key of a command with what came of it, in the write of what the command changed, until the time of the request (§5.4), which the host sends with it; it runs no command whose time has passed, so a key it has dropped is never run again.
- **The tools of a sandbox on other systems** (its command `tool`) act by access tokens that the platform passes with a request. They are the deployment's to hold, as the secrets behind a header of `http` are (§2.1), and never a program's: a term cannot carry one. Version 1 passes none, so a command an actor runs has no tool that needs a grant (§12).

### 4.6 `container`

| Function | Arguments | `Value` | Right |
|---|---|---|---|
| `container.request` | `Cap`, `Name`, `Request`, `Opts` | As of `http.fetch` | `read` for `GET` and `HEAD`; `write` for every other |

`Name` is as a sandbox's and names an instance of the resource's Container class, which is started when it is not running. `Request` is as of `http.fetch` with `path` (a Binary of text that begins with `/`, at most 8,192 bytes, under the rule of §2.1 for the segments of a path) in place of `url`. A `keyed` Container is given the key in the header `Idempotency-Key`, as a service of `http` is. Nothing in a Container lasts (specification §12.3).

- The path is of visible ASCII and has no `#`. A header is as of `http.fetch`: none of the name `host`, and none that the resource adds.
- **The server of a Container** listens on the port 8080 and answers `GET /health` once it does, with any status: the host asks that after a start, and makes no request of an instance before it is answered. A Container that does not start in 30 s, or by the time of the request, is `unavailable`, and its server was not asked.
- An instance that is left alone for a minute is ended by its host, and the next request starts one anew, with nothing of the one before.
- **An instance or its object that is lost under a request** comes to one reply. A request of the class Again is made again, three times at most, and is `unavailable` after them. One of a `keyed` resource is sent again with its key to the instance it was sent to, and is `interrupted` after its tries. A Container knows a key only while its instance runs, so the host keeps which instance a key was sent to, until the time of the request: a key of an instance that has ended is answered `interrupted` and is given to no other instance, which would make the request a second time. A request that is made once is `interrupted` when the object was lost, and `{failed, Text}` when the instance ended under it.
- What the platform does not send (a method it does not know, a body with a `GET`, a header it cannot write) is `invalid`, and no instance is started for it.
- The body of an answer past 1 MiB is `too_large` (§6).
- **The files of a sandbox.** A deployment may give the Containers of a resource the files of its sandboxes (`files` of the resource, beside its binding: where the sandboxes keep them). An instance of the name `N` then reads and writes the transfers and the store of the sandbox of the name `N` (the sandbox's specification §5.7, its contract 03), and those of no other: it asks the host `sandbox.files` by HTTP, with `GET`, `PUT` and `DELETE` of `/transfer/NAME` and of `/store/NAME`, under the bounds the sandbox has for them, and its host answers. That is the one way out of an instance. So work moves from a sandbox to a Container under one name: a command of the sandbox puts a transfer, a request has the Container of that name work on it, and a command takes in what the Container put. The actor makes the three calls, each through its capability. A deployment that names the files gives the resource of the Containers a scope of sandboxes as well: who holds its capability reaches the files of the sandboxes of those names, through a Container, with whatever rights the capability has. The files are the instance's from the first such request until it ends, whichever resource it is asked through afterwards.

The exit criterion of M8, a call to a Container that survives the loss of its shard (specification §15), is of a request that is made or asked again: a `GET`, or any method of a `keyed` resource. One of the class Once is answered `interrupted` after such a loss, which is the promise of that class and not a survival.

---

## 5. What is promised of a request

### 5.1 The key

A request has the idempotency key of 05 §9: the Pid of its actor, the number of the turn, and its index among the asynchronous calls of the turn. As text it is

```
s<shard>.a<serial>.t<turn>.c<index>
```

with the numbers in decimal. A Pid is never used again in its store (01 §1.3), so this is never used again in its store. A host **always** puts before it what makes it unique among every store that can reach the same service: for a Durable Object the id of the object, which no other deployment, preview or namespace has. A store that is emptied is not used again under the same id.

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
| `sandbox.exec` | Keyed if the resource is `keyed`, else Once |

Two things follow and are a program's to know:

- A deployment gives a resource of `http` or `container` the right `read` only when `GET` and `HEAD` of its service may be made twice, as HTTP asks of them. A service that changes something at a `GET` is declared without `read`, and is then reached by another method, under `write` and its class.
- An **Again** write that is made a second time is made later. If another actor wrote the same key in between, the second making puts the first value back. A program that shares keys between writers orders them itself.
- A **Keyed** service may answer that it does not know what came of a request it began: a command of a sandbox that was lost while it ran and had already changed files is such. That is `interrupted`.
- A deployment declares a resource `keyed` only when its service keeps that promise. What a sandbox must do to be `keyed` is in §4.5. One that does not keep the keys of its commands is declared without it, and its commands are of the class Once. The sandbox of this repository keeps them (its specification §7).

The class is decided by the shard at the instruction, from the function, the method and the resource as it is then, and is part of the request. A deployment may change `keyed` while a request is under way: a host that is given a request of the class Keyed for a resource that is not `keyed` any more does not act, and answers `interrupted`, since it cannot know whether the request was made before (§9.4).

### 5.3 Begun

A request of the class Once is made in two steps. The host first tells the shard that it is about to make it (§9.3), the shard marks the request **begun** in its store, and only when that is committed does the host act. So for such a request the store always says whether a service may have seen it:

- not begun: no service saw it. After a loss it is given to the host like a new one;
- begun and unanswered after a loss: the shard answers it `{error, interrupted}` itself, in its recovery, and the host is not given it. This comes before its time is looked at (§5.4): `interrupted` says more than `timeout`.

This costs a commit for each request of the class Once, and nothing for the others. A host takes the two steps for every such request and need not know whose it is; for one of a volatile actor the mark is in memory only, as the request is, and both are lost with the actor (§7.2).

What is promised, then: the reply is delivered once (05 §9); a request of the class Once reaches its service at most once; one of the class Again at least once, unless it timed out first; one of the class Keyed as its service makes of the key.

### 5.4 Time

A request has a time by which it must be answered: the time the shard knew at the commit plus the `timeout` of its `Opts`, or the function's default.

| Function | Default | Greatest |
|---|---|---|
| `http.fetch`, `r2.*`, `d1.query`, `sandbox.read`, `sandbox.write` | 30 s | 300 s |
| `sandbox.exec` | 60 s | 600 s |
| `container.request` | 60 s | 900 s |

When the shard is told a time at or past it, the request is answered `{error, timeout}`, and the host is told that it is no longer wanted. A result that comes later is dropped. The times of requests count for the time a shard reports as its next (07 §3.3), so an object that has only requests is brought back for them. A shard that was built again has a recovery to run, which its host does before anything else (06 §7.3), and the requests it holds for the host are records of that run: a host takes what a shard has recorded after every run, so nothing more is needed to bring it back for them.

The shard's time stands still while its object is out of memory, and is told again at the next life, before anything else (07 §6.2). A request whose time has passed by then is timed out before it would be made or asked again: the recovery does not give it to the host, and it is answered when the recovery is over and the shard is told the time again. One whose time has not passed is given to the host (§5.2).

---

## 6. Limits and charges

Per-namespace parameters, as those of 05 §3.5. **Proposed.**

| Parameter | Default |
|---|---|
| `max_capabilities`: names of resources a shard has ever been given | 1,024 |
| `max_actor_requests`: requests of one actor that are unanswered | 16 |
| `max_requests`: requests of a shard that are unanswered | 1,024 |
| `max_request_bytes`: the encoded arguments of a shard's unanswered requests, together | 8 MiB |

The arguments of a request and a result are each at most `max_message_bytes` (02 §6). How many requests a host acts on at once is the host's, by what its platform lets it hold open; the others wait with it, and their time runs.

**Charges.** `HOST_CALL` is of class W (04 §2). An immediate call is charged a fixed amount, and `random.bytes` and `log.write` by their bytes besides. An asynchronous call is charged like a `SEND` of its arguments, which it encodes, and a fixed amount for the request. The amounts are set with the code and written into specification §9.3, as every charge is: an immediate call is 4, and 1 for every 64 bytes it gives or writes; an asynchronous one is 4, 1 for every 64 bytes it holds against a scope or a list of headers, the encoding of its arguments, and 16 for the request.

**The budget.** A shard holds its unanswered requests in memory, those of durable actors too, as it holds the records of its channels (specification §10.2): they are work under way, not part of an actor, and an actor that is dropped from memory leaves them there. `max_request_bytes` bounds them as `max_outbox_bytes` bounds a channel. A request of a volatile actor counts for the memory of its shard by the bytes of its arguments, and is part of what admission is held against (specification §7.6). A stored request counts as a stored record of a channel does (08 §8): not for admission.

---

## 7. What is stored

### 7.1 `capability`

| Table | Key | Value |
|---|---|---|
| `capability` | `serial:u64be` | `name: text` |

One row for each name of a resource the shard has ever granted, written in the transaction of the first start that was granted it (§2.6). A row is never deleted and never changed. At activation the shard reads the table whole, which `max_capabilities` bounds.

### 7.2 `host_call`

| Table | Key | Value |
|---|---|---|
| `host_call` | `serial:u64be` of the request's Reference | `actor:uleb(64) turn:uleb(64) index:uleb(32) function:u8 class:u8 begun:u8 until:uleb(64) name:text`, then the arguments after the capability, each a `term` |

One row for each unanswered request of a **durable** actor (the table 06 §5 kept the name for). `name` is the resource's. The row is written in the transaction that commits the turn, changed when the request is marked begun (§5.3), and deleted in the transaction that stores the reply in the mailbox, that times the request out, or in which its actor exits.

A request of a volatile actor is in memory only. A loss of memory takes the actor (06 §7.2) and its requests with it; what was asked of a service may have happened.

A recovery reads the table whole, as the runtime reads `outbox` at the end of a recovery (specification §10.2): what is in it is work under way, which `max_requests` and `max_request_bytes` bound. It does so first, before it looks at any actor, answers the begun requests of the class Once (§5.3) one in each of its pieces, and holds the others for the host. A row that is no request's, or of an actor that is not there, is deleted. A row under a Reference that this life may issue was never committed with its bound, and goes at the activation (06 §6.3); so does such a row of `capability`.

### 7.3 A capability in a continuation

Nothing new: a Capability is a term of the Storage context (02 §5) and is encoded in a continuation and a stored message as it always was.

### 7.4 The format of the store

A store that holds a row of `capability` or of `host_call` has the format **3** (06 §5.1), written in the first transaction that writes such a row. A build of this contract reads 1, 2 and 3; a build of M7 refuses 3.

A shard gets format 3 with the first root actor that is granted a resource, or the first request of a durable actor: never by a deploy alone. So a release can be rolled back for as long as no entry with a grant is used, and a deployment gives its entries grants in a step after the release is kept (specification §11). A release's own check starts nothing through such an entry.

---

## 8. Callers from outside

Until M8 one bearer token opens everything (specification §10.7). In its place a deployment has **keys**. A key has a name, a secret that the caller sends as the bearer token, and rights:

| Right | Allows |
|---|---|
| `start` | Starting a root actor through the entries it lists (§2.6) |
| `reach` | Sending to the actors under the names that begin with the prefixes it lists, and a request of them through the entries it lists |
| `address` | The same of an actor by its address (specification §10.6) |
| `inspect` | Being told what the actors under the names that begin with the prefixes it lists are, and with `shards` what the shards are, and with `addresses` what an actor is by its address (contract 10 §4.5). It allows nothing else: a key that sends to an actor is not told what it is by that |
| `admin` | Everything: what the rights above allow, for every entry, name and address, and the door of a shard, the registry, the modules, and a start without an entry |

- A key that may send to an actor may send it any message but `{upgrade, Release}` (specification §11), which the gateway takes from `admin` alone: a release is declared to a shard by `admin`, and when an actor goes there is the deployment's to say too. An actor of the shard can still send it, as any message.
- A request is held against the key whose secret it carries, in the gateway, before any shard is asked. One that goes beyond the key is answered `403` and reaches no shard.
- A secret is never in the repository or in the registry, which may hold a digest of it.
- A **request** (specification §10.7) starts a function in the shard of the actor it asks, and a function can find, send to and end any actor of its shard. So a key without `admin` makes a request only through an entry it lists, which fixes the module and the function; the entry's grants are given as at a start. A key with `admin` names any function, as today.
- An address is no secret and can be guessed (specification §10.6): the right `address` is the right to every actor of the namespace, by the entries the key lists. A deployment gives it to callers it trusts with that.
- A key says nothing of resources. What a root actor may reach is its entry's (A9): a caller chooses among the entries its key lists and gets what those grant.
- The token of the deployment as it is today is the key with `admin`, and stays the one the scripts and the pipeline use.

As built, in the gateway of the Durable Objects: the registry has a key's name, the SHA-256 of its secret and its rights, and the secret is made by whoever makes the key, of 32 to 512 printable bytes, random ones. The rights are `{"admin": true}`, or any of `"start": [entries]`, `"reach": {"names": [prefixes], "entries": [entries]}`, `"address": {"entries": [entries]}` and `"inspect": {"names": [prefixes], "shards": true, "addresses": true}`, of which `shards` and `addresses` are left out when they are not given; a prefix that is empty is every name. A start or a request names its entry in its body (`"entry"`, in place of `"module"` and `"function"`), and one that names a module and a function is the `admin` key's. The gateway reads the keys and the entries from a copy that it holds for 10 seconds, and looks for one it does not have at most once a second: a key that is taken away, or given other rights, is so everywhere within 10 seconds, or within a minute while the registry is not reached, after which nothing is answered by a copy; and a new one is found within one second. A request without a key is `401`, one beyond its key `403`, and an entry the deployment does not have `404` `no_entry`; a key other than `admin` reaches nothing but the gateway.

What a caller sends and is given is unchanged: terms without identity (02 §5). A capability that is in an answer is of no use to a caller: nothing a caller sends can hold one (02 §5).

---

## 9. The boundary

What contract 07 has for this contract (07 §3.9, §4.4), which raised the number of the boundary to 8 (07 §1.2). The layouts are in the words of 07 §2.3.

### 9.1 Resources

| Export | Input | |
|---|---|---|
| `ravm_resources(len: i32) → i32` | A `uleb` count, and for each: `name: text`, `kind: u8`, `rights: u8`, `keyed: u8`, `scope: bytes`, a `uleb` count of at most 16 and that many `text`: the names of the headers the resource adds | Before `ravm_open`, like the modules (07 §3.1), and refused after it (`bad_state`). Names in ascending order, each once. A second call replaces the first |
| `ravm_start(len: i32) → i32` | `module: text`, `function: text`, `priority: u8`, `durable: u8`, a `uleb` count of at most 253 and that many `term`, a `uleb` count of at most 32 and that many `name: text`, and it may end with `about: u64` (all as of `ravm_spawn`, 07 §3.4) | A root actor, or the actor of a request through an entry (§8), whose function is given: the Pid of `about` if there is one, then the map of §2.6, then the terms. Output as of `ravm_spawn`, then `left_out: uleb`: how many of the names are not in the map. A name that is there twice is granted once. Refused as `ravm_spawn` is (07 §3.7); a capability that was made for a name by a start that is then refused stays the name's, with its row (§7.1), which is the one thing such a start leaves |

`kind` is 1 `clock`, 2 `random`, 3 `log`, 4 `http`, 5 `r2`, 6 `d1`, 7 `sandbox`, 8 `container`, 9 `inspect` (contract 10 §8: with `rights` 0, `keyed` 0 and an empty scope). `rights` is 1 for `read`, 2 for `write`, 3 for both, and 0 for a kind that needs none. `keyed` is 0 or 1. A list that is not well formed (§2.1) is `bad_input`, and the list before it stays. A shard that is opened without the call has no resources: a capability it granted in an earlier life names nothing (§2.4).

The entries and the keys of §8 are the host's and the gateway's and do not cross the boundary: a host turns an entry into a call of `ravm_start`.

### 9.2 Immediate calls

| Import | |
|---|---|
| `random(at, len: i32) → i32` | 0. Fills `len` bytes of the module's memory at `at` |
| `log(level, at, len: i32) → i32` | 0. Takes a line: `level` 0 `debug` to 3 `error` |

Both return in the call (07 §6.1), do not fail and do not touch the store. They are the imports that are not the store's (07 H3, §4.4). The line of a log is also the one thing an immediate call leaves outside the shard, which 05 §9 says with this document. `clock.now` needs none.

### 9.3 Requests

New records of `ravm_take` (07 §3.6), given like the others only for what is committed:

| Record | Layout |
|---|---|
| A request to make | `0x04`, `ref: u64`, `actor: u64`, `turn: uleb`, `index: uleb`, `function: u8`, `class: u8`, `until: i64`, `name: text`, `count: uleb`, `arguments: bytes`: the `count` arguments after the capability |
| A request that is no longer wanted | `0x05`, `ref: u64` |

`ref` and `actor` are the serials of the Reference and of the Pid, and with `turn` and `index` and the shard's number they are the key of §5.1. `function` is the place of the function in the order of §11, from 1. `class` is 0 Again, 1 Keyed, 2 Once. `until` is the time of §5.4, and `name` the resource. The `arguments` are terms of the External context (02 §5) as the shard holds them: each without the byte of the version a document begins with (02 §3.1), one after the other, so a host reads `count` terms from them and finds nothing after the last. After a recovery the first `ravm_take` that follows a commit gives every request the shard holds for the host again.

| Export | Input | |
|---|---|---|
| `ravm_begun(len: i32) → i32` | `ref: u64` | Marks a request of the class Once begun (§5.3). An input (07 §3.4): the host follows it with `ravm_run` or `ravm_persist` and acts only when nothing is left open. Output `there: u8`: 0 if there is no such request any more (it timed out, or its actor ended), and the host then does not act; 1 otherwise, of any class |
| `ravm_result(len: i32) → i32` | `ref: u64`, `term` | The result, `{ok, Value}` or `{error, Reason}`, decoded as input from outside (02 §5): what does not decode is `bad_term`, so an atom of a result is one of §11 or one the shard knows. Output `delivered: u8`: 1 if the reply was delivered, 0 if the request is not there any more. A term that is neither of the two, and a result for a request of the class Once that is not begun, is `bad_input`: but `{error, quota}` and `{error, unavailable}` are taken for one that is not begun, since they say that the host did not make it (contract 10 §8; from the boundary 11). A `term` longer than `max_message_bytes` is taken as `{error, too_large}` (§3.4), whatever it holds |

A request the host of this life was not given is not there for it: one whose time had passed when the shard recovered (§5.4), and one of the class Once that was begun in an earlier life (§5.3).

### 9.4 What a host does

1. It gives the resources before it opens the shard, from the deployment as it is.
2. It makes a request only after it took it with `ravm_take`, which is after its commit (07 §6.2).
3. For the class Once it calls `ravm_begun`, has it committed, and then acts; it does not act when `ravm_begun` gave 0.
4. It checks the request against the resource as it has it (kind, rights, scope) before it acts, and answers `denied` if it does not hold: the shard checked against the list it was given, and the host is the one that reaches the service. It sends a URL as the bytes that were checked; where its platform would send other bytes (a host or a path it writes differently), it answers `denied`. For the class Keyed it holds `keyed` against the resource too (§5.2).
5. It gives each result once, as an input, and follows it with a commit.
6. It drops what it holds of a request it is told is no longer wanted, and ends what it can of it.
7. It need keep nothing of a request across the loss of its instance: the next life is given what is still to do. It does see to it that there is a next life while a request is under way, and not only at the request's time: a host that can be lost arms what brings it back before it acts.
8. It reads no more of a result than a message may hold, and answers `too_large` for one that is longer, without the rest.

What a service gives that the contract has no place for is the host's to say with its platform, and is written where the host is described: for a Durable Object, the columns of a statement that gave no row, which its database does not name (`platform.md` §28).

---

## 10. What the earlier documents get

| Document | Change |
|---|---|
| Contract 02 §5 | A capability stays out of the Channel context; the sentence that M8 would decide points to §2.5 here |
| Contract 03 §5.2 | The check of the number of arguments of a `HOST_CALL` at load (§3.1) |
| Contract 05 §5.1, §9 | The grant at spawn is the arguments (§2.3); the ABI is this contract; a line of the log is what an immediate call may leave outside the shard |
| Contract 05 §11 | The atoms of §11 here, with the code |
| Contract 06 §2.6, §5, §10 | `capability` and `host_call`, and the format 3 (§7). The tables of programs are not of M8 any more (§12): that is a change of plan, not a pointer |
| Contract 07 | The exports, imports and records of §9 (07 §3.9, §4.4), and the number 8; H3 and §7, since the module imports more than the store; `ravm_next_timer` counts the times of requests (§5.4) |
| Specification §8.6, §10.7, §12 | Keys in place of the one token; the functions and the classes; what §12.1 names and version 1 has not |

The pointers are changed with this document. What needs code to be true is changed with the code.

---

## 11. Atoms

Pre-registered in every shard with the code of this contract (05 §11), so that a result can be decoded as input from outside:

| Group | Atoms |
|---|---|
| Functions, in the order of their numbers | `clock.now`, `random.bytes`, `log.write`, `http.fetch`, `r2.get`, `r2.put`, `r2.delete`, `r2.list`, `d1.query`, `sandbox.exec`, `sandbox.read`, `sandbox.write`, `container.request`; and `inspect.actor` and `inspect.shard`, the numbers 14 and 15, with contract 10, whose atoms are after every atom of this table (10 §10) |
| Raised | `denied` |
| Reasons | `interrupted`, `not_found`, `unavailable`, `invalid`, `failed` (with `timeout` and `too_large`, which are there); and `quota`, with contract 10, after every atom of this table |
| Keys | `method`, `url`, `path`, `headers`, `body`, `status`, `offset`, `length`, `from`, `limit`, `keys`, `more`, `columns`, `rows`, `changes`, `cmd`, `stdin`, `stdout`, `stderr`, `code`, `truncated` |
| Values | `debug`, `info`, `warn`, `blob`, `exited`, `signaled`, `deadlock` |

---

## 12. What this version leaves out

| | Why, or when |
|---|---|
| Looking for a function a request may name by something other than an entry (a list of functions for a key) | An entry does it |
| A capability that allows less than another, made by a program | It would need rows that are made at run time and a rule for when one is dropped. A deployment narrows by declaring another resource |
| A capability in a message to another shard | §2.5 |
| The tables of programs (06 §2.6): how a program reads and writes them | A contract of its own, after M8 |
| Introspection as a host function (specification §12.1) | Built with contract 10 §4 (M9): a resource of the kind `inspect` and two immediate functions |
| A call to an AI model | A resource of kind `http` reaches one today; a kind of its own when what it needs beyond that is known |
| A stream as a result, and a result larger than a message | `r2.get` reads a part; otherwise later |
| A request that a program takes back | Later. An actor that ends takes its requests with it (§3.5) |
| The grants of a sandbox's tools on other systems (§4.5) | With the first program that needs one: a resource of kind `sandbox` then names the secrets of the deployment its commands may use |
| Moving work from a sandbox to a Container | Built with Containers, in M8: a Container of the name of a sandbox is given its transfers and its store (§4.6; `platform.md` §33). The actor moves the work itself, by the three calls; a host that moves it when a sandbox says `no_room` is later |
