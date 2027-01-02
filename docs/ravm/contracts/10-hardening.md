# Contract 10 — Hardening: quotas, overload, introspection, tracing, the upgrade of the runtime

**Status:** Proposed
**Milestone:** RAVM M9
**Refines:** `specification.md` §7.6, §10.5, §10.7, §11, §12.1, §13
**Depends on:** contracts 02 (RTF), 05 (execution), 06 (persistence), 07 (the host boundary), 08 (shard channels), 09 (host calls and capabilities)

Until M9 a namespace is bounded shard by shard: each has its limits (05 §3.5, 08 §8, 09 §6) and refuses at its budget (specification §7.6). Nothing bounds a namespace as a whole, a shard says of its load only that it is full, a program cannot ask what an actor is doing, a failure is found from rows and answers alone, and how a release of the runtime turns on what the release before it cannot read is left open (08 §9, specification §11). This document fixes the five, before they are built.

Three of them were named as left out by the contracts before: the slices of a trace and reading what an actor is (07 §7), introspection as a host function (09 §12), and how a release learns that no shard of the release before it is left (08 §12). Each is an addition. No call, record, row or batch that is defined before this contract changes, with one exception that §8 states: `ravm_result` takes two results for a request that was not begun.

The issues of M9 that build it are named where they begin: §2 to §5 are built, §6 not yet.

---

## 0. Choices made here

They are binding like the rest of the contract. Values marked **Proposed** stand until M9 has measured them in Durable Objects.

| # | Choice | Section |
|---|---|---|
| G1 | **A quota is of a namespace or of a key, is declared by the deployment, and is held outside the shards.** A shard cannot count what a namespace of many shards uses, and its own limits stay what they are | §2 |
| G2 | **A rate is never passed; an amount is a check at a start.** Callers at once are counted in several places, each of which holds a share of what is left of a rate, and the shares are together never more than the quota. An amount is held against what the shards last said, which may be old: it stops new groups, and bounds nothing that runs | §2.1, §2.3 |
| G3 | **A request over a quota is answered as such**, `429` and `quota`, apart from a shard that is full or overloaded. A caller can tell "you asked too much" from "the namespace has too much to do" | §2.4 |
| G4 | **A shard says its load in numbers, and its host says what is too much**, as with its fill (07 §3.5). The numbers are the same in every run of the same inputs | §3.1 |
| G5 | **Overload refuses what comes from outside, and nothing that was promised.** A start, a message and a request through the gateway are refused; a batch of another shard, the result of a request, a timeout and what the deployment itself asks are not | §3.3 |
| G6 | **Introspection is a host function like any other**: it takes a capability, of a resource of a kind of its own. A program that was not handed one learns nothing of other actors | §4 |
| G7 | **What introspection gives does not depend on what the shard keeps in memory**, and never holds the content of a message or of an actor's terms: counts, sizes and states | §4.2 |
| G8 | **A trace changes nothing.** With it on, a shard commits the same rows, charges the same reductions and refuses the same as with it off. Its records are no part of a transaction and are lost with the instance | §5 |
| G9 | **A trace holds no content**: who ran, sent, received and asked, and how much, never a term | §5.2 |
| G10 | **What a build reads and what it writes are two things.** A build reads every form up to its newest and writes the forms of the **level** its deployment is at. A new stored form or a new version of a batch is a new level, turned on after the build that reads it is everywhere | §6 |
| G11 | **A level is raised by the deployment, once, and never lowered.** No shard raises it by itself, and no build is deployed that cannot read the level its deployment is at | §6.3, §6.4 |

---

## 1. Terms used here

| Term | Meaning |
|---|---|
| **Quota** | A bound on what a namespace, or one key of it, may use: a rate, or an amount held at once (§2) |
| **Window** | The time a rate is counted over: one minute, or one day, by the clock of the counter |
| **Share** | The part of a quota one counter may give out before it asks for more (§2.3) |
| **Load** | What a shard says of the work that waits in it (§3.1) |
| **Overloaded** | A shard whose load is past the mark of its host (§3.2) |
| **Trace** | The records a shard makes of what its actors do, for an operator (§5) |
| **Build** | One release of the runtime: the module of `ravm-cf` and the host around it |
| **Level** | A number of the deployment that says which stored forms and versions of a batch its shards write (§6) |
| **Kept** | Said of a release of the runtime the deployment will not go back behind (§6.3) |

---

## 2. Quotas

Built by issue #277.

### 2.1 What a quota is of

A deployment declares quotas for its namespace and for single keys (09 §8). One that is not declared does not bound. The key with `admin` is bound by none.

| Quota | Of | Counts | Kind |
|---|---|---|---|
| `requests` | A key, and the namespace | Every request to the gateway that carries a key, is within its rights (09 §8) and is one the gateway takes (a body it can read, an entry it has), whatever a shard then answers | Rate, a minute |
| `starts` | A key, and the namespace | Starts of root actors that a shard is asked for (`start` with and without a name), whatever it answers. A placement that asks several shards is one | Rate, a minute |
| `actors` | The namespace | The actors that are alive in its shards, as they last said (specification §10.6) | Amount |
| `stored` | The namespace | The bytes its shards store, as they last said | Amount |
| `calls.http`, `calls.r2`, `calls.d1`, `calls.sandbox`, `calls.container` | The namespace | The requests of asynchronous host calls of that kind that a host is about to act on (09 §9.4, steps 3 and 4), whatever comes of them. A request that a later life is given again (09 §9.3) is counted again | Rate, a day |
| `names.sandbox`, `names.container` | The namespace | The different names of sandboxes, and of Containers, that a host is about to act on a request for. A name counts once in a window, however many requests name it | Rate, a day |

- A request is counted against its key first and then against the namespace, and refused if either is used up. One that its key refuses is not counted against the namespace; one that the namespace refuses stays counted against its key. A start is a request too, and is counted as both: as a request first, and as a start when the amounts let it through, since a start they refuse asks no shard.
- An amount is read from what the shards reported, so it is as old as a report is (specification §10.6). It is held at a start only: a namespace over `actors` or `stored` takes no new root actor, and its actors go on, spawn and store as their shards let them. What bounds a shard is the shard's (specification §7.6).
- A sandbox and a Container are made by the first request that names them (09 §4.5, §4.6), and are billed while they run and for what they keep, not by the request. So their names are counted beside their requests: `names.*` bounds how many of them a namespace has at work in a day. What a sandbox keeps after its day is not bounded here: nothing in version 1 of the host ABI deletes one, and a deployment that makes them removes them (§11).
- A quota of host calls counts requests, not what they cost: a deployment that must bound cost declares the resource narrowly (09 §2.1) and the quota of its kind.
- Immediate host calls are not counted: they reach nothing that is billed by the call.

### 2.2 Where it is held

| Quota | Held by | When |
|---|---|---|
| `requests`, `starts`, `actors`, `stored` | The gateway | Before a shard is asked, after the key is known (09 §8). A request without a key, or beyond its key, is refused before and counts for nothing |
| `calls.*`, `names.*` | The host of the shard that makes the request | After `ravm_take` gave it and before the host acts: for the class Once before `ravm_begun` (09 §9.4) |

A shard knows nothing of quotas. It is given no quota, counts none and raises nothing for one: what a program sees of a quota is a result (§2.4).

### 2.3 How exact a count is

A rate is counted by one counter of the namespace. A place that holds the quota asks the counter for every use, or holds a **share**: a number of uses it may give out without asking again. **Proposed:**

- A holder asks for a number of uses, and a share is that number at most, and at most a sixteenth of what is left of the window when it is asked for, rounded up to a whole number: so 1 at least while anything is left, and never more than what is left. Of a quota of 0, and of a window that is used up, there is none. A holder that asks for what it used of late holds little that it does not make.
- A name (`names.*`) is not shared out: the counter keeps the names of its window, at most as many as the quota, and is asked for every name a host has not asked it for in this window and this life. A name it has is counted once, whoever asks.
- A share is counted as used when it is given, and is given for at most 10 seconds and never beyond its window. Within that time its holder may give back what it did not use, which the counter then has again. A share that is not given back is spent whole: the counter cannot know what a holder that was lost had used of it, and takes the most.
- So a rate is never passed: the counter counts every use it gave out and did not get back, used or not. What that costs is uses that were held and not made, which the size of a share and its time bound: a holder that lives gives its rest back, and one that is lost loses its share at most: a sixteenth of what was left, rounded up, so a whole use when few are left.
- Who holds a share is the host's to choose with its platform, and is written where the host is described: a place that lives for one request asks for each use.
- A quota that was not declared when a place last asked bounds nothing, and stays so for that place while the counter cannot be reached: a deployment without quotas does not depend on their counter.
- A counter that cannot be reached gives no share. The gateway then refuses with `503` `no_quota` and `Retry-After: 1`, as it does without its registry; a host of a shard answers its request `{error, unavailable}` (09 §3.4), for the class Once before `ravm_begun` as for `quota` (§8). Neither lets a use through uncounted.
- An amount is held against what the shards last said, and a shard says its fill when it has changed by a step, not at intervals (specification §10.6). So an amount has no bound on how far it is passed: the actors a namespace has may spawn, and a shard whose fill is led by another of its shares may gain actors without a report. A deployment that needs a bound on actors has it in the `max_actors` of its shards and their number.

A counter loses nothing a caller was answered for: a share is stored before it is given. Its window is by its own clock, and two windows that follow each other may together let through twice the quota within one minute across their border; a quota is a bound of a window, not of any minute.

### 2.4 What a caller is answered

| Where | Answer |
|---|---|
| The gateway, a rate | `429`, with `Retry-After`: the seconds to the end of the window, at least 1 and at most 10 while shares are out, since one may come back. Body `{"error": "quota", "quota": NAME, "of": "key" or "namespace"}` |
| The gateway, an amount | `429` without `Retry-After`. Body as above: waiting does not help, an actor must end or the quota be raised |
| A host call, for `calls.*` or `names.*` | The one reply of the request (09 §3.4): `{host_reply, Ref, {error, quota}}`. The host did not make it in this life. For the class Once that is "not made": the host answers before `ravm_begun`, which `ravm_result` takes for this reason (§8). For the classes Again and Keyed an earlier life may have made it (09 §5.2), as with any of their results |

`quota` is a reason like `unavailable` (09 §3.4): a program that asks again at once is refused again until the window ends, and is charged for each call as for any.

A refusal for a quota is counted, by quota and by key, and can be read by the key with `admin`. The count is a lower bound: a place that refuses tells its counter now and then, and what it had not told when it ended is not counted. It is not written to the log of a program.

### 2.5 Declaring

- The quotas are a part of the deployment, declared with its keys and entries (09 §8), and kept in its registry. A quota is a name of §2.1, a whole number from 0 to 2⁵³, and for `requests` and `starts` the key it is of, if any. A quota of 0 refuses everything it counts.
- A change holds from the next window for a rate, and from the next start for an amount. A quota that is declared where none was holds as soon as the places that hold it know of it, and counts from then; one that is taken away bounds no more from then on. It needs no deploy and no shard is told.
- A name that is not in §2.1 is refused when it is declared.

---

## 3. Overload

Built by issue #278; what was measured, and what is not there yet, is `platform.md` §38.

### 3.1 What a shard says

`ravm_busy() → i32` gives, in the output buffer: `runnable: uleb`, `since: i64`, `requests: uleb`, `refused: uleb`, `dropped_full: uleb`, `dropped_bad: uleb`. It changes nothing and reads no row.

| Field | |
|---|---|
| `runnable` | The actors that are runnable now. One that a signal ended while it was runnable is counted until its turn would have come (specification §9.2) |
| `since` | The time, as the shard was told it (05 §3.4), since which the actor that has been runnable longest without a slice has been so; −1 when none is runnable. An actor that ended while it was runnable is none of them |
| `requests` | The requests of host calls that are unanswered (09 §6) |
| `refused` | Inputs from outside refused with `system_limit` or `mailbox_full` since the shard was opened (07 §3.7) |
| `dropped_full`, `dropped_bad` | The messages of other shards dropped since the shard was opened: at a full mailbox or budget, and because they did not decode (08 §6.3; they are the two counts of `ravm_channels`) |

Every field follows from the inputs the shard was given and the times it was told, and not from what it keeps in memory: a durable actor that waits is not runnable whether it is loaded or not, and one that is runnable is counted whether it is loaded or not. What waits in mailboxes is not said: after a recovery the shard has not read the mailboxes of the actors it has to run (06 §7), and a count of them would differ with that. So two runs of one log say the same load at every step (specification §9.7).

The counts since the opening begin at 0 in every life. A host that wants them over lives adds them up itself.

### 3.2 When a shard is overloaded

The host decides, from the load and its clock. **Proposed**, as parameters of the host and not of a shard:

| Mark | Default |
|---|---|
| `overload_wait`: the shard is overloaded when `since` is not −1 and the time is more than this after it | 2,000 ms |
| `overload_clear`: it is overloaded no more when `since` is −1, or the time is less than this after it, and the runnable actors are fewer than `overload_runnable` | 500 ms |
| `overload_runnable`: the shard is overloaded when its runnable actors have been this many or more at every slice for `overload_clear` | 16 |

The third mark came with the code, as the paragraph below left open. Actors take their slices in turn, so that of many that compute each has one soon and none waits long: with 32 requests that compute under way a request took forty times as long as alone, and the actor that had waited longest for a slice had waited 44 ms (`platform.md` §38.2). `since` shows an actor that gets no slice at all, behind one of a higher priority that computes; how many are runnable shows a shard that is given more than it does. Between the two marks of time a shard stays what it was.

A shard that is at its budget (specification §7.6) is full, not overloaded: it refuses by itself, and says so with its fill. The two are told apart to an operator and answered alike to a caller (§3.3).

What its unanswered requests are of what a host makes at once, and what its channels hold, are not marks of version 1: a request waits for a service and not for the shard, and a channel has its own limits (08 §8). They are measured with the code, and a mark is added if one shows.

### 3.3 What is refused, and what is not

While a shard is overloaded:

| | |
|---|---|
| A `start`, a `send` and a `request` through the gateway, by a name or an address (specification §10.7), whatever the key | Refused: `503`, `Retry-After: 1`, `overloaded`. It makes no row in the shard |
| An inspection through the gateway (§4.5) | Refused in the same way, but for the key with `admin`: an operator looks at a shard that is overloaded |
| A placement (`start` without a name) | The shard takes none, as from its mark of fill (specification §10.6); the gateway asks the next |
| A batch of another shard, and an answer to one (08 §10) | Taken. What bounds a sender is its channel (08 §8) |
| The result of a request, and `ravm_begun` (09 §9.3) | Taken |
| A timeout, and the alarm | Run |
| What the key with `admin` asks at the door of a shard, and `{upgrade, Release}` (09 §8) | Taken |
| What the actors of the shard do: `SPAWN`, `SEND`, a host call | As ever. Overload raises nothing in a program |

So an overloaded shard is relieved of new work from outside and of nothing else. What it was told before, it does.

A request that is refused for overload was counted against the quotas of its key and of the namespace before (§2.1), as one a shard refuses at its budget is: a quota is of what the gateway takes, and not of what a shard does.

### 3.4 How the gateway knows

- A shard's host says whether the shard is overloaded with every answer it gives the gateway, and nowhere else: not with the report of its fill, which is written when the fill changes and may be old (specification §10.6).
- The gateway holds what an answer told it for at most `overload_trust`, **1,000 ms, Proposed**, from when the answer came, and refuses without asking the shard while it holds "overloaded". After that it asks again: the next request goes to the shard, which refuses it itself if it is still overloaded.
- So a shard that was overloaded and is not any more takes requests again within `overload_trust`, with no call of its own; and one that sleeps is not woken to say that it is well.
- The shard's host refuses by the marks of §3.2 whatever the gateway knew, as a shard holds a placement against its mark of fill itself.
- A message `{upgrade, Release}` is not held against what the gateway was told: it is given to the shard, which takes it (§3.3).

### 3.5 What must hold

- Nothing that was answered as taken is lost by an overload, and nothing is taken twice.
- A refusal for overload leaves the shard as it was: the request made no row.
- A shard whose load ends is, when it is settled, a shard that was never overloaded: no state of overload is stored.

---

## 4. Introspection

Built by issue #279; what was measured is `platform.md` §39.

### 4.1 The resource and the functions

A resource of the kind `inspect` (09 §2.1) has no rights and an empty scope: a call is always inside it. Its capability lets a program ask about the actors of its own shard and about the shard.

Both functions are **immediate** (09 §3.3), and their checks are those of 09 §3.2.

| Function | Arguments | Gives |
|---|---|---|
| `inspect.actor` | `Cap`, `Pid` | A Map (§4.2) if the Pid is of this shard and its actor is alive; the atom `undefined` if it is of this shard and no such actor is alive. A Pid of another shard is `badarg`: version 1 asks nothing of another shard |
| `inspect.shard` | `Cap` | A Map (§4.3) |

An actor asks about itself with its own Pid. No function lists the actors of a shard: a program knows the Pids it was given, as ever (specification §13), and a supervisor those of its children.

### 4.2 What is said of an actor

| Key | Value |
|---|---|
| `status` | `running` for the actor that asks; `runnable` for one that is in a run queue; `waiting` for every other: one in a receive, and one that waits for a module in its turn (05 §10) |
| `priority` | `max`, `high` or `normal` |
| `durable` | `true` or `false` |
| `release` | The number of the release it was bound to at its last commit (specification §11) |
| `mailbox` | The messages that were sent to it and that no turn of its own that committed has taken: the one its turn in progress took is counted until that turn commits, as its bytes are (05 §2.3) |
| `mailbox_bytes` | Their bytes, as the limit counts them (05 §3.5) |
| `words` | The words of its terms and frames that are in use now, as its limit counts them (`actor_words`) |
| `links`, `monitors` | How many it has, with actors of any shard |
| `name` | The name it holds, an atom, or `undefined` (05 §6: an actor has one at most) |
| `requests` | Its unanswered requests (09 §6) |
| `trap_exit` | `true` or `false` |

- The values are those of the last commit of that actor, since what a turn does to its links, its name and its requests is held back until it commits (05 §2). `mailbox` and `mailbox_bytes` count what has arrived, by the commits of others since then too, and the message its own turn took until that turn commits. Two are as the actor is now: `status`, and `words`, which grow and shrink within a turn and are of an actor whose turn was cut by its slice what it holds there. Both follow from the inputs of the shard and their order, as every schedule does (specification §9.7). The actor that asks is told the same of itself: what its turn has done so far is not in the answer but for its `words`, and the message it took is counted still. A name it registered, a link it made, a request it asked and a child it spawned are there from its commit on, and the Pid of that child is `undefined` until then. So no answer needs a walk over the effects of a turn, which would have to be charged by their number.
- **Nothing depends on what is in memory.** A durable actor that waits is answered the same whether the shard holds it or reads it for the call. The shard loads it if it must, as a message to it would (06 §8), and one whose stored form cannot be read ends by that (06 §9.3) and is answered `undefined`.
- **No content.** Not a message, not a term of the actor, not the function it stands in, not a capability. An actor that is to tell its state is asked by a message, which it may answer or not.
- The result is not part of the committed state (05 §9): a turn that runs again asks again. It follows from the shard and its log of inputs alone, of which a collection its host asked for is one (`words` are fewer after it), so a replay gives the same, and a deterministic host records nothing for it, as for `clock.now`.

### 4.3 What is said of the shard

`shard` (its number), `actors` (alive), `max_actors`, `admitted` and `shard_bytes` (07 §3.5), `runnable` and `requests` (§3.1), and `release`: the greatest number that is declared. What depends on what is in memory (`in_memory`, `held`) is not given.

### 4.4 Charges and limits

`inspect.shard` is charged as an immediate call (09 §6): 4. `inspect.actor` is charged the same. The shard answers both, not the instruction alone: the actor stops in front of its call, is answered, and goes on with what is left of its slice, before the others of its queue, so a question costs it no place in the schedule and gives it no more than its slice. `runnable` of §4.3 does not count the actor that asks, which is in no queue while it runs. Reading an actor from the store for it is charged to nobody and spends nothing of a slice, as every load (06 §8.3, P11): a charge for it would differ with what is in memory. The amounts are set with the code and written into specification §9.3.

A load for introspection counts for `max_loaded` as any (07 §3.2, 06 §8): an actor that looks at many actors that wait brings them into memory one by one, as one that sends to them does, and the shard drops them again by its rule (06 §8.1), as those a message loaded: one that has waited for its time, and the one that has waited longest while more are in memory than the shard keeps there, which it looks to after every answer. One that was loaded for a question from outside (§4.5) is dropped by the same rule in the next slice of the shard, which its host runs after the question.

### 4.5 From outside

`ravm_inspect(len: i32) → i32` takes `serial: u64` and gives, for 0, the fields of §4.3, and for the serial of an actor the fields of §4.2, each in the order of its table, a count as `uleb`, an atom of a fixed set as `u8` from 0 in the order it is named (`false` 0, `true` 1), and `name` as `u8` 0 for none, or `u8` 1 and the name as `text`. It is refused with `noproc` when no such actor is alive (one whose last turn is committing is none already), and with `busy` while the shard recovers (07 §3.7). It is no input and writes nothing, with one exception, that of `ravm_spawn` with `about` (07 §3.4): an actor it had to load and that could not be read ends by that. The call then answers `noproc` and leaves a transaction open, so a host follows every `noproc` of it with `ravm_run` or `ravm_persist`, as after an input (07 §6.2).

The gateway gives it as `POST /gateway/NAME/inspect` and `POST /gateway/SHARD.SERIAL/inspect`, with an empty body, and the shard's as `POST /gateway/inspect` with `{"shard": n}`. They are held against the key (09 §8):

| Right | Allows |
|---|---|
| `inspect` | With a list of prefixes of names: the actors under those names. With `"shards": true`: the shards. With `"addresses": true`: an actor by its address |
| `admin` | All of it |

The body of an inspection of an actor is empty. The answer is a JSON object with the keys of §4.2 or §4.3, a count as a number, an atom of a fixed set as a string, and `name` as a string or `null`. An actor that is not alive, and a name that nobody holds, is `404` `no_actor`; a shard the deployment has not is `404` `no_shard`; a shard that recovers is `503` `recovering`.

A key without the right is answered `403`. An inspection counts for the quota `requests` and is refused while a shard is overloaded, but for `admin`.

---

## 5. Tracing

Built by issue #280.

### 5.1 Turning it on

`ravm_tracing(len: i32) → i32` takes `what: u8` and a `uleb` count of at most 64 and that many `serial: u64`. `what` is a set: 1 slices, 2 turns, 4 messages, 8 host calls, 16 exits; 0 turns the trace off. With no serial every actor is traced, with some those actors alone. It is refused before `ravm_open` (`bad_state`) and holds for the instance: the flag is the host's and is not stored, and a host that wants a trace says so after every opening. A second call replaces the first.

### 5.2 The records

`ravm_trace() → i32` gives the records since the last call, in the order they were made, and forgets them. Before them it gives `lost: uleb`: how many were dropped since the last call because the shard held its most (§5.3).

| Record | Layout | Made when |
|---|---|---|
| The time | `0x01`, `now: i64` | The shard is told a later time (05 §3.4), before the next record |
| A slice | `0x02`, `serial: u64`, `reductions: uleb`, `beyond: uleb` | An actor ran for a slice: what it spent of it, and what its last instruction cost beyond it |
| A turn | `0x03`, `serial: u64`, `turn: uleb`, `outcome: u8`, `reductions: uleb` | A turn ended. `outcome` is 0 committed, 1 aborted, 2 the actor ended with it. A turn that ended at a receive has committed when its effects are applied, also when a signal ends its actor before it looks for a message. An actor that ends while it looks for a message or waits for one has no record of a turn for it, since its last turn has committed, but for one whose search passed the ceiling of a turn (05 §2.7): that is the turn it would have begun, aborted |
| A message sent | `0x04`, `from: u64`, `shard: u32`, `to: u64`, `bytes: uleb` | The effect of a `SEND` is applied at the commit of its turn (05 §2.3). `shard` is that of the receiver, this one's for a local send |
| A message taken | `0x05`, `serial: u64`, `bytes: uleb` | An actor takes a message from its mailbox: `bytes` is its whole document, with the reason of an `'EXIT'` or a `'DOWN'`. A message does not say who sent it, and a trace does not add that |
| A message of another shard that arrived | `0x06`, `shard: u32`, `to: u64`, `bytes: uleb`, `how: u8` | A record of the kind `message` of a batch of that shard is applied (08 §3, §6): `how` is 0 delivered, 1 dropped. A record of a channel does not say who sent a message, so neither does this |
| A host call | `0x07`, `serial: u64`, `function: u8`, `ref: u64` | A `HOST_CALL` passed its checks: `function` as in 09 §9.3, `ref` 0 for an immediate call |
| A reply | `0x08`, `serial: u64`, `ref: u64`, `ok: u8` | The reply of a request is delivered (09 §3.4): `ok` is 1 for `{ok, _}` |
| An exit | `0x09`, `serial: u64`, `how: u8` | An actor ended, `how` as in 07 §3.6 |

- **No content** (G9): no term of a message, an argument, a result or a reason. Sizes and identities only.
- A record is made when the thing happens, for turns that abort too. So a trace says what did not commit, which `ravm_take` never does (07 H8): a host keeps the two apart, and lets a trace out to an operator alone.
- The records of the messages of two shards are joined by their order: a channel applies its records in the order they were sent (08 §6), so the n-th `0x04` of a shard S to an actor of a shard R is the n-th `0x06` of R from S to that actor. That holds for traces of both shards that cover the same messages: every sender of S and that receiver of R traced, both from before the first of them, nothing `lost` in either, and S not lost meanwhile with a record that was in memory only (08 §2.3), which was sent by its trace and never arrives. Otherwise the two are joined by their sizes and times, which is a guess. Within a shard nothing joins a message sent to one taken: signals and messages from outside enter a mailbox without a record, and a receive by a reference takes out of order.
- A tag above `0x09` is of a later version of this contract; a host that meets one it does not know drops the rest of that call's records.

### 5.3 What it costs and what it may not change

| | |
|---|---|
| `max_trace_records`: the most the shard holds between two calls of `ravm_trace` | 32,768, **Proposed** until it is measured in a Durable Object (`calibration.md` §18, natively and in Wasmtime: what a shard slice of the default size makes of records of every kind, which 4,096, as this document first had it, held a fifth to a third of). A parameter of the shard (§8). The oldest is dropped for a new one, and counted in `lost` |
| Reductions | None. A trace is charged to no actor and to no shard slice |
| The budget | What the trace holds is not part of what the shard counts (specification §7.6): it is bounded by its parameter, as the code and the atoms are by theirs |

**A shard with a trace on does what it does with it off** (G8): the same turns in the same order, the same rows at every commit, the same answers and refusals, the same load (§3.1). The simulation holds a run with every kind of record on against one with none, and the crash tests lose a shard at every write with it on. A host calls `ravm_trace` when it likes, between two exports; the call is no input and opens no transaction.

A trace is lost with its instance. What a host does with the records, and for how long it keeps them, is the host's.

---

## 6. The upgrade of the runtime

Built by issue #282 (`platform.md` §42). This section fixes the rule; the procedure of a deployment that follows it is `engineering_setup.md` §7.2.

### 6.1 Reading and writing

A build has, for each thing that crosses between builds:

| Thing | What a build reads | What it writes |
|---|---|---|
| The format of a store (06 §5.1) | Every format up to its newest; a store of a later one is refused (06 §9.2) | The formats of its level, each from the first row that needs it (08 §7.5, 09 §7.4) |
| The version of a continuation (06 §4) | Every version up to its newest | That of its level |
| The version of a batch and of its terms (08 §5.1) | Every version up to its newest; a later one is refused with `bad_version`, and sent again (08 §9) | That of its level |
| What a host says to another host of its deployment: a gateway to a shard, a shard to a shard, either to the registry | Every form up to its newest | That of its level. The forms are the host's and are numbered with the level |

### 6.2 Levels

A **level** is a whole number from 1. Level 1 is what the release `ravm-v0.8.0` writes: the formats 1 to 4 of the store, each by use, the version 1 of a continuation, and the batch `0x01` with RTF `0x01`.

| Level | Brought by | What it writes that the level before does not |
|---|---|---|
| 1 | `ravm-v0.8.0` | |
| 2, **of the rehearsal only** | No release: a build with the feature `rehearsal` of `ravm-core` | The format 5 of the store, with the first commit at the level, and the batch `0x02`; both are laid out as those before them. A build without the feature refuses both, as it refuses any later form |

- A change after M8 to anything of §6.1 that a build before it cannot read is a new level, the next number, and is written into the table of levels of this section with the release that brings it. A change that a build before it reads (a new row it passes over, a new field a reader skips by its length) is no new level.
- A build says the levels it can run at: `ravm_levels() → i32` gives `oldest: uleb` and `newest: uleb`, before `ravm_open` and after it. `oldest` is at most the `newest` of the release before it, so the two have a level in common. A deployment that is below the `oldest` of a build is raised first, under the build before (§6.3), or the deploy is refused (§6.4).
- A shard is opened at a level: the parameter `level` of its configuration (§8). One outside what the build runs at is refused (`bad_input`), and so is one below a level whose forms the store holds: a shard does not go back. Without the parameter a shard is opened at the `oldest` of its build, which is so refused for a store of a later level: a host that forgets the level finds out at once and loses nothing.
- The level is the deployment's as it is at each opening. It is not among the parameters a shard keeps from its first opening (specification §10.7): its host gives it anew every time.
- A new version of a continuation always comes with a new format of the store, in the same level. A build that cannot read the version then refuses the store whole (06 §9.2), and never takes an actor of it for one whose rows are broken (06 §9.3).
- At a level a build writes nothing of a later one, whatever it could. A feature that needs a later level is refused where it would write: an instruction raises `system_limit`, a call of the boundary is `bad_state`. What exactly is refused is said with each level.
- A store that holds a form of a level is of that level for good: its `format` does not go back (06 §5.1).

### 6.3 Raising the level of a deployment

The level of a deployment is in its registry, and is 1 until it is raised.

1. A build whose `newest` is the next level is deployed, with the deployment still at its level. Shards of it and of the build before it run together (specification §11) and write alike.
2. The deployment waits until no shard runs the build before: every shard that has said its build since the deploy says the new one, a deploy in shares has ended, and the time a platform keeps an object of the build before has passed **since the versions of the deployment last changed**: since the deploy, or since its shares ended, whichever is later, because the end of the shares is what replaces the objects that still had the build before. **15 minutes, Proposed** for Durable Objects (five were measured, specification §11). A shard that runs and has said nothing since is covered by that time and by nothing else, which is why the time is three times what was measured. A shard that sleeps runs nothing, and wakes with the build that is deployed then.
3. The deployment **keeps** the build: from here a rollback to the build before is not made. Until here it is a deploy like any, and loses nothing.
4. The level is raised in the registry, by the key with `admin`. The registry refuses a level that is not the next, and one that a shard which reported cannot run at.
5. Every shard learns of the level as it learns of a release (specification §11): it is told with every request of the gateway and every batch. It does not come to it as to a release, on the instance that runs: a shard that is opened at a lesser level ends its instance when it is settled and is opened again at the new one. **That costs the shard its memory and its volatile actors, as a deploy does** (specification §11), a second time after the deploy that brought the build; a shard that sleeps pays nothing, and wakes at the new level. A shard that runs and is neither asked by the gateway nor sent a batch is told nothing, and stays at its level until the first of those or its next opening; meanwhile it writes what every build of the deployment reads, so nothing waits for it. Nothing of a shard is rewritten for it: the new forms are written as the rows that need them are next written.

The level is said with the release of the deployment, as one number: the release, and 2³² more for each level after the first, so that at level 1 it is what a build before the levels says and reads.

A shard says its build, the level it is opened at and its `oldest` and `newest` with the report of its fill, and whenever one of them is not what it last said, whether its fill has changed or not: so a shard that is opened with a new build says so in that life.

### 6.4 What is refused

- **A deploy of a build that cannot run at the level of the deployment.** The pipeline asks the module for its levels and the registry for the level before it deploys, and stops. This is the rollback that cannot be made.
- **A level that is lowered.** There is no call for it.
- **A level that is raised while a shard of a build that cannot run at it has reported since the deploy.**

Between two shards of one deployment at different levels, during step 5, nothing is refused: both builds read the new level (step 2), and each writes at its own.

### 6.5 What must hold

- At every step, with shards ended in the middle of it, every shard reads what any other wrote, and no answer that was given is lost.
- A deployment that never raises its level can be rolled back to any build that runs at it.
- Raising a level loses what a deploy loses and no more: the memory of every shard that runs, once.
- The first level after 1 is brought by a release of M9 or later, and is rehearsed before it is kept (issue #282): the procedure is rehearsed with the level 2 of the table of §6.2, which writes nothing new but two numbers, in a deployment that is made for it and removed (`npm run upgrade`, `engineering_setup.md` §7.2). A level that a release brings takes the number 2: the level of the rehearsal is of no deployment that is kept.

---

## 7. What is stored

Nothing in a shard. A quota, a mark of overload, the flag of a trace and the level of a deployment are not rows of a store of contract 06, and this contract adds no format.

A deployment's registry holds its quotas and its level, the counter of a namespace its windows and the shares it gave, and the report of a shard its build and its level. They are the host's rows (07 §6.3) and are described where the host is (`platform.md`).

---

## 8. The boundary

What contract 07 gets for this contract, each with the issue that builds it; the number of the boundary (07 §1.2) is raised with each. The layouts are in the words of 07 §2.3.

| Export | | Section |
|---|---|---|
| `ravm_busy() → i32` | What the shard says of its load. Changes nothing. (`ravm_load` is the call that gives a shard a module, 07 §3.1) | §3.1 |
| `ravm_inspect(len: i32) → i32` | What an actor, or the shard, is | §4.5 |
| `ravm_tracing(len: i32) → i32` | Turns the trace on and off, after `ravm_open` in every life | §5.1 |
| `ravm_trace() → i32` | The records of the trace since the last call | §5.2 |
| `ravm_levels() → i32` | The levels the build runs at | §6.2 |

| Parameter of a shard (07 §3.2) | `id` | Default |
|---|---|---|
| `level` | 18 | The `oldest` of the build |
| `max_trace_records` | 19 | 32,768 |

The kind `inspect` is 9 in `ravm_resources` (09 §9.1), with `rights` 0 and `keyed` 0 and an empty scope; a list that says otherwise is `bad_input`. The functions `inspect.actor` and `inspect.shard` are 14 and 15 in the order of 09 §11. Neither needs an import: what they give is the shard's own.

**One call that is defined before changes.** `ravm_result` (09 §9.3) refuses a result for a request of the class Once that is not begun, as `bad_input`. With this contract it takes two: `{error, quota}` and `{error, unavailable}`, each of which says that the host did not make the request (§2.3, §2.4). Every other result for such a request is refused as before.

No record is added to `ravm_take`. The slices of a trace, which 07 §7 named as records of it, are records of `ravm_trace`: they are of turns that did not commit too, which `ravm_take` does not give (07 H8).

---

## 9. What the earlier documents get

| Document | Change |
|---|---|
| Contract 05 §11 | The atoms of §10 here, with the code |
| Contract 07 §3, §3.2, §7 | The exports and the parameters of §8, each with its code; §7 points here |
| Contract 08 §9, §12 | How a release learns that none of the release before is left: §6.3 here |
| Contract 09 §2.1, §4, §8, §9.3, §11, §12 | The kind `inspect` and its two functions; the right `inspect` of a key; the reason `quota`; the two results `ravm_result` takes for a request of the class Once that is not begun (§8); §12 points here |
| Specification §7.6, §10.5, §10.7, §11, §12.1, §13 | Overload beside the budget; the level as a parameter that is given at every opening; the answers `429` `quota` and `503` `no_quota`; the route `inspect`; levels in place of "the upgrade procedure (M9) says how"; what §12.1 names and is now fixed; quotas as built |

The pointers are changed with this document. What needs code to be true is changed with the code.

---

## 10. Atoms

Pre-registered in every shard with the code of this contract (05 §11):

| Group | Atoms |
|---|---|
| Functions, after those of 09 §11 | `inspect.actor`, `inspect.shard` |
| Reasons | `quota` |
| Keys | `status`, `priority`, `durable`, `release`, `mailbox`, `mailbox_bytes`, `words`, `links`, `monitors`, `name`, `requests`, `trap_exit`, `shard`, `actors`, `max_actors`, `admitted`, `shard_bytes`, `runnable` |
| Values | `running`, `runnable`, `waiting`, `max`, `high`, `normal`, `true`, `false`, `undefined` |

Some of these are pre-registered already (`status`, `priority`, `durable`, `high`, `normal` and others): the code adds those that are not, after the atoms it has. As built, after `quota`: `inspect.actor`, `inspect.shard`, `release`, `mailbox`, `mailbox_bytes`, `words`, `links`, `monitors`, `name`, `requests`, `trap_exit`, `shard`, `actors`, `max_actors`, `admitted`, `shard_bytes`, `runnable`, `running`, `waiting`, `max`.

An atom that is pre-registered is one more in every shard's table, in every life, so a store that already holds as many atoms as `max_atoms` allows has no room for one and is not opened by the build that adds it: a deployment keeps that many free before it takes such a build. Adding one moves no atom a store holds: the code checks that, as for the atoms of contract 09.

---

## 11. What this version leaves out

| | Why, or when |
|---|---|
| What a sandbox keeps once it is made, and a quota of sandboxes that exist | `names.sandbox` bounds those at work in a day (§2.1). A sandbox is deleted by its own Worker, at the word of the deployment; a host function that deletes one, and a count of those that exist, come together |
| A quota of reductions, or of the time a namespace computes | A shard's slices bound what it computes, and the platform bills an object's time, which a shard cannot read. With the first deployment that must bill by it |
| A quota of a single actor or group beyond the limits of 05 §3.5 and 09 §6 | The limits of an actor are those. A group is not a thing the runtime knows |
| Suspending a sender in place of refusing (specification §10.5) | Later, as there |
| A shard that refuses its own actors under overload | Overload refuses what was not yet taken (G5). A program bounds itself by its mailboxes and limits |
| A list of the actors of a shard, to a program or from outside | A program knows the Pids it was given (specification §13). From outside it is a read of the store, which a tool does, not the boundary |
| The content of an actor: its terms, its messages, the function it stands in | G7. A `server` is asked by a message; a tool that reads a store offline is another matter |
| Introspection of an actor of another shard | Version 1 asks nothing of another shard. It would be a request across a channel and a reply, not an immediate call |
| Content in a trace, and a trace that is stored | G9. A program writes what it wants kept with `log.write` |
| A trace that follows one request by an identity it carries across shards | The order of a channel joins two shards (§5.2). An identity in every message is a change of the batch, so a level |
| A level that is lowered, and a store that is written back to an earlier form | G11. A deployment that must go back restores its stores from before |
| A shard that was declared gone, and what its quotas and its load are then | Issue #203 |
