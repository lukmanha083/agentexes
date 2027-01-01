# Contract 05 — Execution

**Status:** Merged
**Milestone:** RAVM M0
**Refines:** `specification.md` §6, §7.4, §8.3–8.4, §10.4
**Depends on:** contracts 01 (terms), 02 (RTF), 03 (module format), 04 (instructions)

Contract 04 says what each instruction does to the operand stack. This document says what happens around the instructions: how errors travel, what a turn is and when its effects become real, how messages, exit signals, links, monitors and names behave, and how an actor ends. Operands are referred to by name; their stack order is contract 04's business.

The aim is that **every turn has exactly one defined outcome**, and that what every other actor observes of it is defined.

---

## 0. Choices made here

The specification left these open. Each is the simplest rule that gives one outcome. **They are part of this contract and binding like the rest of it**; they are listed so that a reader can see where the contract decided rather than refined. Changing one later is a change to this contract, made with the code that depends on it. Values marked **Proposed** elsewhere in this document are the only provisional parts.

| # | Choice | Section |
|---|---|---|
| C1 | **A turn ends at every receive instruction**, whether or not a message is waiting. So a turn consumes at most one message | §2.1 |
| C2 | A final turn **commits** when the actor returns from its starting function or ends with an uncaught `exit`; it **aborts** on an uncaught `error` or `throw` and on every non-catchable termination | §2.5 |
| C3 | A full mailbox is detected **at the sender's commit**, not at `SEND`. The sender's turn is aborted and the sender exits with `mailbox_full`. No instruction raises for it | §3.5 |
| C4 | A message from **another shard** that arrives at a full mailbox is **dropped**; the sender is not told | §3.5 |
| C5 | System messages (`'EXIT'`, `'DOWN'`, host replies) are never refused by a mailbox limit | §3.5 |
| C6 | `SEND` to an unregistered name raises `badarg` at the instruction. `SEND` to a Pid that names nothing is silently dropped | §3.6 |
| C7 | `SPAWN` resolves the module and function **in the spawner** and raises `undef` there. A child that cannot start is never created | §5.2 |
| C8 | `SPAWN` always creates the child in the spawner's shard. `durable` defaults to `false` | §5.1 |
| C9 | An actor sees its **own** buffered name changes in `WHEREIS`, `SEND` and `REGISTER`; nobody else does until commit | §6 |
| C10 | A name conflict that appears only at commit aborts the later turn; that actor exits with `name_conflict` | §6 |
| C11 | `DEMONITOR` does not remove a `'DOWN'` message already in the mailbox | §4.5 |
| C12 | An asynchronous host call does **not** end the turn. It returns a Reference; the request starts after the turn commits; the reply is the message `{host_reply, Ref, Result}` | §9 |
| C13 | Stored state that cannot be decoded makes that actor exit with `state_corrupt`; the shard keeps running | §8.3 |
| C14 | `EXIT_SIGNAL` with reason `normal` sent to oneself is treated like any other target (Erlang has a special case) | §4.3 |
| C15 | **One turn may send only so much**: `SEND` raises `system_limit` once the turn has sent `max_turn_messages` messages or `max_turn_message_bytes` bytes, wherever they are addressed, and once its messages would take the shard past its budget (specification §7.6). A turn holds what it sends until it commits, and the mailbox limits (C3) are checked only then | §3.5 |
| C16 | `RECEIVE_REF` may skip every message that arrived **before the shard issued the reference**, whoever made it: such a message cannot contain it. Only for a reference this shard did not issue is the whole mailbox examined | §3.3 |
| C17 | Finding and taking a message is **the beginning of the turn it starts**: it is charged to the receiver and counts for that turn's ceiling, like the rest of the turn | §3.3, §2.7 |
| C18 | A final turn that commits is checked **while the actor still exists**: what it sent to itself must fit its own mailbox like any other message, although that mailbox is then discarded | §2.5 |
| C19 | **The shard's clock is the time it was last told.** Time reaches a shard only as an incoming event, in order with messages, and never goes back. Timeouts that expire at one event fire in the order of their times, and for one time in the order of their actors' Pid serials | §3.4 |
| C20 | An exit tells the linked actors **in the order of their Pids**, and then the monitors **in the order in which their References were issued**. Signals are handled one after another, in the order in which they were sent | §4.1 |
| C21 | An exit signal that reaches the committing actor **because of** what its commit did (the exit of an actor it ended, coming back over a link) is handled after the commit like the actor's own signals | §4.8 |
| C22 | The reason of an `EXIT_SIGNAL` counts for what one turn may send (C15), like a message | §4.3 |
| C23 | `'EXIT'` and `'DOWN'` messages are never refused (C5) and **do count** for the mailbox they are in: a mailbox they have filled refuses the ordinary messages that follow | §3.5 |
| C24 | The commit-time checks **do not foresee what the turn's own exit signals do**: a receiver counts as alive, and its mailbox as it is, although an earlier `EXIT_SIGNAL` of the same turn will end it or put `'EXIT'` or `'DOWN'` messages into a mailbox | §2.4 |
| C25 | **An actor holds at most `max_monitors` monitors.** `MONITOR` raises `system_limit` beyond that. Links need no such limit: there is one between two actors | §4.5 |
| C26 | The monitor of a `SPAWN_MONITOR` is **one of the monitors its actor may hold** (C25): the instruction raises `system_limit` when the actor holds `max_monitors` | §5.2 |
| C27 | As for messages (C24), the commit-time check of a `REGISTER` **does not foresee what the turn's own exit signals do**. If an earlier `EXIT_SIGNAL` of the same turn has ended the actor to name, the name is not given and the turn commits: it is what giving the name and removing it at the exit would leave | §6 |
| C30 | **What an exit leads to is the shard's work, done in pieces.** Telling the links and monitors of an actor that has exited and handling the signals that follow is charged to nobody's turn; it is counted against the shard slice and taken up again in the next when a slice is spent. Until it is finished **no actor runs**, and a commit whose effect led to it waits with its later effects. So nothing the actors of a shard do to each other depends on where the work was cut. What comes from outside in between is taken as it comes, except that no timeout fires | §4.10 |
| C28 | `UNREGISTER` at commit removes the name **from whichever actor holds it then**, also one that got it after the instruction ran | §6 |
| C29 | **The host can end an actor**: an exit signal with the reason `kill` that comes from outside any actor. It is an input event of the shard and does what a `kill` from an actor does. Its target is gone at once, unless the shard is not settled (C30): then the signal waits behind those that are there | §4.3 |

---

## 1. Exceptions

### 1.1 What an exception is

An exception is a pair **(class, reason)**. The class is one of the atoms `error`, `exit`, `throw`. The reason is any term.

| Raised by | Class | Reason |
|---|---|---|
| An instruction that "raises `X`" (contracts 01–04) | `error` | The atom `X` |
| `RAISE class` | The operand: `error`, `exit` or `throw` | The term taken from the stack |
| `RERAISE` | The class term taken from the stack | The reason term taken from the stack |

The reasons the VM itself raises are `badarg`, `badarith`, `badfun`, `badarity`, `undef` and `system_limit`. Other conventional reasons (`badmatch`, `function_clause`, …) come only from `RAISE` in compiled code.

There is no stack-trace term in v1.

### 1.2 Finding a handler

When an exception is raised by the instruction at byte offset `p` of the function running in the current frame:

1. Search that function's handler table in table order for the first handler with `start ≤ p < end`. By contract 03 §2.7 it is the innermost.
2. **Found:** the frame's operand stack is emptied; the class is pushed, then the reason (reason on top); execution continues at the handler's `target`. The frame's local slots keep the values they had when the exception was raised.
3. **Not found:** the frame is removed. If a frame remains below it, that frame's function is now current and `p` becomes the offset of the call instruction that created the removed frame; go to step 1.
4. **No frame remains:** the exception is **uncaught** (§1.3).

A frame replaced by a tail call no longer exists, so its handlers cannot catch anything; the validator forbids tail calls inside a handler range (contract 04), so no frame with a covering handler is ever replaced.

Unwinding is charged one reduction per frame removed and can be resumed.

### 1.3 Uncaught exceptions

An uncaught exception ends the actor. Its exit reason is:

| Class | Exit reason | Final turn (§2.5) |
|---|---|---|
| `error`, reason `R` | `R` | Aborted |
| `exit`, reason `R` | `R` | Committed |
| `throw`, value `V` | `{nocatch, V}` | Aborted |

Erlang wraps an error as `{R, Stacktrace}`. RAVM has no stack traces in v1, so the reason is `R` alone. `RAISE exit` is how an actor ends itself deliberately; it is catchable, like Erlang's `exit/1`.

An actor whose starting function returns exits with reason `normal`. The returned value is discarded.

### 1.4 Terminations that handlers cannot catch

These do not raise an exception. No handler runs; the actor's current turn is aborted and the actor exits with the reason shown.

| Cause | Exit reason |
|---|---|
| The actor's arena limit is reached (terms or frames) | `heap_limit` |
| The turn exceeds `max_turn_reductions` | `turn_limit` |
| A durable actor's continuation exceeds `max_state_bytes` at commit, or does not fit the actor's memory when decoded (contract 06 §4.5) | `system_limit` |
| A commit-time check fails (§2.4) | `mailbox_full`, `outbox_full` or `name_conflict` |
| An exit signal that terminates the actor (§4.2, §4.3) | The signal's reason, or `killed` |
| The actor's stored state cannot be decoded (§8.3) | `state_corrupt` |
| The actor was volatile and its shard restarted (§4.9) | `shard_restart` |

One more reason is reserved for what observers in other shards are told, and is given by no runtime yet: `shard_gone`, for an actor of a shard that was declared gone (§4.11). It joins the pre-registered atoms (§11) when it is built.

Note that `system_limit` appears in two ways: raised by an instruction (catchable, class `error`), and as a commit-time exit (not catchable).

---

## 2. Turns

### 2.1 Definition

A **turn** is one uninterrupted piece of an actor's logical execution. It begins with exactly one of:

| Start | The turn begins with |
|---|---|
| The actor's first scheduling after its spawn committed | The starting function called with the spawn arguments |
| A receive taking a message | The message pushed, execution continuing after the receive instruction |
| A receive timing out | Nothing pushed, execution continuing at the receive's timeout target |

and ends with exactly one of:

| End | Outcome |
|---|---|
| The actor reaches a `RECEIVE` or `RECEIVE_REF` instruction | Commit (§2.3), unless a commit-time check fails |
| The actor exits | Commit or abort, by §2.5 |

**A turn ends at every receive instruction, even if a matching message is already waiting.** In that case the next turn begins at once by taking it. A turn therefore consumes at most one message, and an actor with a never-empty mailbox still commits after each message.

`YIELD`, running out of the slice budget, and waiting for a module to load (§10) do **not** end a turn. A turn may span many scheduler slices.

Each actor has a **turn number**: 0 for its first turn, increasing by 1 at each commit. It is part of the committed state.

### 2.2 Effects

During a turn, instructions that act on anything outside the actor's own frames and arena do not act. They append an **effect** to the turn's buffer.

| Effect | Buffered by |
|---|---|
| Deliver a message | `SEND` |
| Create an actor (with optional link or monitor) | `SPAWN`, `SPAWN_LINK`, `SPAWN_MONITOR` |
| Add or remove a link | `LINK`, `UNLINK` |
| Add or remove a monitor | `MONITOR`, `DEMONITOR` |
| Send an exit signal | `EXIT_SIGNAL` |
| Add or remove a name | `REGISTER`, `UNREGISTER` |
| Start an asynchronous host call | `HOST_CALL` on an asynchronous host function |

`SET_TRAP_EXIT` is not an effect on anything outside the actor, but its new value also becomes real only when the turn commits (§4.6). So it is with `REBIND` (§10.1): the turn itself runs in the release it went to, and the actor is of it from the commit.

Not effects, because they concern only the actor itself: `SELF`, `MAKE_REF`, `WHEREIS`, an immediate host call, and all computation.

Values these instructions return (a child's Pid, a monitor Reference, a host-call Reference) are available immediately, although what they name exists only if the turn commits.

In v1 the only timers are receive timeouts (§3.4). There is no separate timer effect.

### 2.3 Commit

At commit, as one step that is atomic for every actor of the shard (no actor runs between its first effect and its last; what the host can see of it between two calls is in §4.10):

1. The message the turn consumed, if any, is removed from the mailbox.
2. The commit-time checks of §2.4 are made. If one fails, the turn is aborted instead (§2.6), step 1 is undone with it, and the actor exits.
3. The actor's continuation and turn number are recorded; for a durable actor, durably.
4. The effects are applied **in the order they were buffered**.
5. Only after a durable actor's commit is durable are its cross-shard messages transmitted and its host calls started (specification §8.3).

A volatile actor's turn commits in exactly the same way, in memory only.

The step is atomic for the actors: none runs between its first effect and its last. It is not always one call of the shard. An effect that is an exit signal can lead to any amount of work, which the shard does in pieces (§4.10), and the later effects wait for it. What the host does between two calls (a lookup of a name, a message from outside) then finds the earlier effects applied and the later ones not.

Several turns may share one storage transaction. The result must be the same as if they had committed one after another in the order the shard completed them.

If the storage write itself fails, no part of the commit happened; the shard treats it as it treats an eviction (§4.9). The procedure is contract 06 §9.1; what a commit writes, and when several turns share a transaction, is contract 06 §6.

### 2.4 Commit-time checks

Checked in this order; the first failure decides the exit reason. Each effect is checked against the shard's state **as it will be when that effect is applied**: the committed state, with the consumed message removed (§2.3 step 1) and with the earlier effects of the same turn applied. So a turn that consumed a message from its own full mailbox may send itself one, and a turn may unregister a name and register it again.

| # | Check | Exit reason |
|---|---|---|
| 1 | Durable actor: the continuation's encoded size is at most `max_state_bytes`, and what decoding it gives fits the actor's memory (contract 06 §4.5) | `system_limit` |
| 2 | For each effect, in buffered order: a message to a local actor fits that actor's mailbox limits (§3.5) | `mailbox_full` |
| | a message or signal to another shard fits that shard's outbox limit | `outbox_full` |
| | a `REGISTER` still satisfies the rules of §6 | `name_conflict` |

Every other effect always succeeds at commit (a link to a dead Pid, for example, succeeds and produces a `noproc` signal; §4.4).

A `'DOWN'` that the turn's own `MONITOR` of an actor that does not exist will put into the turn's own mailbox (§4.5) is known beforehand and is counted there, for the messages the turn sends to itself after it.

One thing the checks do not take into account: what an exit signal of the same turn will do when it is applied. Which actors a signal ends, through any number of links, and which mailboxes get an `'EXIT'` or `'DOWN'` message from that, is only known by applying it, and a check must not apply anything. So for the checks every actor that is alive before the commit is alive, and its mailbox holds what it holds then and what this turn sends it. Two things follow. A turn that sends an exit signal to an actor and, after it, a message to the same actor or to one that the signal will end, is checked as if that actor still took the message: with a full mailbox there, the turn is aborted with `mailbox_full`, although the message would have been dropped. And a message that passed the check is delivered even if a signal of the same turn has meanwhile put an `'EXIT'` or `'DOWN'` message into that mailbox, which can then hold more than its limit by those messages, as it can whenever they arrive (§3.5).

### 2.5 The final turn

When an actor exits, its last turn either commits or aborts:

| The actor ends by | Final turn | Exit reason |
|---|---|---|
| Returning from its starting function | Commits | `normal` |
| An uncaught `exit` exception | Commits | The reason |
| An uncaught `error` or `throw` | Aborts | §1.3 |
| Anything in §1.4 | Aborts | §1.4 |

Rule of thumb: an actor that **chose** to stop keeps what it did in its last turn; an actor that **failed** leaves nothing behind but its exit.

If the commit-time checks fail on a final turn that would have committed, it aborts and the exit reason is the check's reason. The checks are made while the actor still exists (§4.1 step 1 comes before step 2): a message the turn sent to its own actor is checked against that actor's mailbox, with the message the turn consumed removed, and is discarded with the mailbox afterwards.

### 2.6 Abort

Aborting a turn discards its effect buffer and everything it allocated. Nothing it did is observable, with two exceptions that are harmless by construction: serial numbers it used are not issued again (§7), and reductions it consumed are spent.

An aborted turn is always the actor's last: the actor then exits (§4.1). A turn is never aborted and retried within one shard lifetime. After an eviction, a durable actor resumes from its last commit, so the turn that was in progress simply never happened and its message is still in the mailbox (§4.9).

### 2.7 The turn ceiling

`max_turn_reductions` is a per-namespace parameter. Its default is 20,000,000, which is 0.3 to 0.6 s of CPU in Wasm as measured with every kind of work, the actor instructions included, at the end of M3 (`../calibration.md` §8.5). A turn that would exceed it ends with `turn_limit` (§1.4). This is what turns an actor that loops forever without receiving into a crash.

The reductions of a turn are counted over all its slices; `YIELD` does not reset the count, because it does not end the turn (§2.1). The count is of everything the turn was charged: when the last instruction of a slice costs more than the slice has left, it is finished (specification §9.1) and its whole cost counts for the turn. So what an instruction costs counts for the turn in full, wherever a slice ends. One thing still depends on the slices: an operation that is cut and taken up again, such as the copy of a large term, is charged a little for each time it is taken up, so the same turn costs somewhat more in short slices than in long ones. A shard keeps one set of slice sizes and charges for as long as its history has to replay identically (specification §9.3), so the count of a turn is the same on every run.

| The turn's count | The turn |
|---|---|
| Reaches the ceiling, and the turn has not ended | Is aborted; the actor exits with `turn_limit`. It is given no further slice |
| Is at most the ceiling when the turn ends | Commits or aborts as it otherwise would (§2.5) |
| Is above the ceiling when the turn ends, because its last instruction went over | Is aborted with `turn_limit`: it did not end within the ceiling |

A turn is never given a slice longer than what is left of its ceiling, so it does at most one instruction's work beyond it.

---

## 3. Messages

### 3.1 Mailbox

Each actor has one mailbox: a queue of terms in arrival order. A message **arrives** when the effect that delivers it is applied, at the sender's commit (for a remote sender, when the receiving shard applies the channel batch). Before that the message does not exist for the receiver.

### 3.2 Order

For any two actors A and B, the messages and exit signals A addresses to B arrive in the order A's instructions buffered them: in instruction order within a turn, and in commit order across turns. The one exception is A itself as B: an exit signal an actor sends to itself is handled after its commit is complete (§4.8), and so after the messages the same turn sent to itself, also those buffered after the signal. Nothing is promised about the interleaving of arrivals from different senders.

A message an actor sends to itself arrives at that turn's commit and can be received in a later turn.

### 3.3 `RECEIVE` and `RECEIVE_REF`

| Instruction | Takes |
|---|---|
| `RECEIVE(timeout)` | The oldest message in the mailbox |
| `RECEIVE_REF(ref, timeout)` | The oldest message that is a Tuple of size at least 2 whose element at index 1 equals `ref`. Other messages stay in place and in order |

Reaching either instruction ends the turn (§2.1). After the commit:

1. If a message the instruction can take is in the mailbox, the next turn starts by taking it.
2. Otherwise, if `timeout` is `0`, the next turn starts at the timeout target.
3. Otherwise the actor waits. It becomes runnable when a message it can take arrives, or when its timeout expires, whichever the shard processes first.

Taking a message copies it into the actor's arena. If that exceeds the arena limit, the actor exits with `heap_limit`.

`RECEIVE_REF` semantics are "the oldest matching message". An implementation should avoid rescanning: a message containing a Reference cannot have arrived before that Reference was created, so messages that were already in the mailbox when the shard issued the reference (to `MAKE_REF`, `MONITOR`, `SPAWN_MONITOR` or `HOST_CALL`, of this actor or of another) need not be examined; and while an actor waits, only new arrivals need to be examined. A Reference of another shard, or one that names this shard without having been issued by it, gives no such knowledge: the whole mailbox is examined. Whatever is examined is charged in reductions.

Finding the message and taking it are the first things of the turn that the message starts (§2.1): they are charged to the receiver and count for that turn's ceiling (§2.7). An arrival that a waiting actor does not take is charged to it when it next runs.

### 3.4 Timeouts

`timeout` is an Integer from 0 to 2³²−1, in milliseconds, or the atom `infinity`; anything else raises `badarg` at the instruction.

A finite, non-zero timeout is measured from the commit that ended the turn, on the shard's clock. It is part of the actor's committed state, so a durable actor's timeout survives eviction. It is cancelled when the actor takes a message or exits. A timeout never fires early; how late it may fire depends on the platform (specification §9.6).

The shard's clock is not read: it is the time the shard was last told by an incoming event, and it never goes back. So the timeout of an actor that waits (§3.3 step 3) expires when the shard processes an event that tells it a time at or after the timeout's. For such an actor "whichever the shard processes first" is the order of the two events: a message the actor takes that is delivered before that event cancels the timeout, even if the actor has not run yet; one delivered after it stays in the mailbox for the actor's next receive. An actor that has not finished looking through its mailbox (§3.3 step 1) does not wait yet and has no timeout to expire: it takes a message it can take that is there when its search reaches it, also one delivered after the time of its timeout, since a timeout may be late and until it fires a message comes first.

A timeout is measured on that clock, so it is as exact as the clock is fresh: a host tells the shard the time before it gives it other events or lets it run. A shard that runs on an old time measures from the old time, and its timeouts are early by as much. Timeouts that expire at one event fire in the order of their times, and those of one time in the order of their actors' Pid serials. A timeout that has expired while its actor still searched its mailbox (§3.3 step 1) fires when the search ends without a message.

### 3.5 Mailbox limits

Per-namespace parameters. The defaults were **Proposed** until M6, which measured a mailbox at its limits in a Durable Object (`platform.md` §22) and **confirmed** those of the mailbox; those of a turn and of monitors are set with them. `max_outbox_messages` and `max_outbox_bytes` were **Proposed** until M7, which **confirmed** them with a channel at its limits, measured natively (`calibration.md` §13); they are held against channels in Durable Objects again when shards send to each other there. What they count is contract 08 §8.

| Parameter | Default |
|---|---|
| `max_mailbox_messages` | 10,000 |
| `max_mailbox_bytes` (sum of encoded sizes) | 8 MiB |
| `max_outbox_messages`, per destination shard | 10,000 |
| `max_outbox_bytes`, per destination shard (sum of encoded sizes) | 8 MiB |
| `max_turn_messages`: messages one turn sends | 100,000 |
| `max_turn_message_bytes` (sum of encoded sizes of the messages one turn sends) | 8 MiB |
| `max_monitors`: monitors one actor holds (§4.5) | 10,000 |

What happens at a limit (decision D10, made precise):

| Situation | Outcome |
|---|---|
| A `SEND` would take the messages its turn has sent beyond `max_turn_messages` or `max_turn_message_bytes`, wherever they are addressed | `SEND` raises `system_limit`. A turn holds what it sends until it commits (§2.2), so this is what bounds the memory one turn can hold in messages; the mailbox limits below are checked only at commit, and not at all for a destination that does not exist |
| A `SEND` would take what the shard holds past its budget, `shard_bytes` (specification §7.6) | `SEND` raises `system_limit`, as for the turn's own limits. What the budget counts is the same whatever the shard keeps in memory, so the same `SEND` raises it in every run |
| A turn's `SEND` to an actor **in the same shard** would exceed that actor's limits when the effect is applied (§2.4) | The sending turn is aborted; the sender exits with `mailbox_full` (§2.4). Nothing is raised at `SEND` |
| A turn's messages or exit signals to **another shard** would exceed that shard's outbox limit at commit | The sending turn is aborted; the sender exits with `outbox_full` |
| A message from another shard arrives and the receiver's mailbox is full, or the message would take the receiving shard past its budget (contract 08 §6.3) | The message is dropped and counted. The sender, whose turn committed long ago, is not told |
| An `'EXIT'` or `'DOWN'` message or a host reply arrives at a full mailbox | Delivered regardless. These are never refused. Once in the mailbox they count for its limits like any message |

The check counts the messages the same turn sent earlier to the same receiver. An actor that sends to itself is subject to the same rule.

### 3.6 Destinations that do not exist

| `SEND(dest, …)` | Outcome |
|---|---|
| `dest` is an Atom registered in the sender's shard (as the sender sees it; §6) | The name is resolved to a Pid at the instruction; the message is addressed to that Pid |
| `dest` is an Atom that is not registered | Raises `badarg` |
| `dest` is a Pid that names no live actor when the message would arrive | Dropped silently |
| `dest` is neither a Pid nor an Atom | Raises `badarg` |

Names are per shard: an Atom never addresses an actor in another shard.

---

## 4. Exit, signals, links and monitors

### 4.1 What happens when an actor exits

An actor exits exactly once, with one reason term. At that moment, as one step for every actor of the shard (no actor runs before it is complete; the shard may take several calls for it, and what the host can see in between is in §4.10):

1. Its final turn commits or aborts (§2.5).
2. The actor ceases to exist. Its mailbox is discarded, its receive timeout is cancelled, and its registered name, if any, is removed.
3. Every actor linked to it is sent an **exit signal** carrying the reason (§4.2). The links are removed.
4. Every monitor on it delivers one message `{'DOWN', Ref, Pid, Reason}` to the monitoring actor. The monitors are removed.

   Steps 3 and 4 go through the linked actors in the order of their Pids (shard, then serial) and then through the monitors in the order in which their References were issued. Each signal is handled completely, with every exit it causes and the signals of those exits put behind the ones already waiting, before the next is handled: a signal is never handled inside the handling of another. The shard does this work in pieces, between which no actor runs (§4.10).
5. Monitors it held on other actors are removed.

Replies to its outstanding host calls are dropped when they arrive.

Signals to actors in other shards travel over the shard channel and take effect when the other shard applies them. They are never lost, only delayed (specification §10.4). The channel, its records and what a link or a monitor with an actor of another shard does at each end are contract 08; whether such an actor is alive is known only in its shard, so the `noproc` of §4.4 and §4.5 comes as that shard's answer, later than within one shard (contract 08 §4). "Never lost" is of what an exit tells, which is stored whoever exits. A message or an `EXIT_SIGNAL` that a **volatile** actor sends to another shard is kept in memory only, and may be lost if its shard's memory is lost before the other shard applied it; the actor is lost with it, and those linked with it or monitoring it are told `shard_restart` (§4.9, contract 08 §2.3).

**The reason as observers see it.** An exit reason is any term, but what a link or monitor carries must be deliverable. Each observer gets the reason itself, unless:

| Case | The observer gets |
|---|---|
| The reason's encoded size exceeds `max_message_bytes` | The atom `too_large` |
| The observer is in another shard and the reason cannot be sent there (it contains a Capability; contract 02 §5.1) | The atom `invalid_reason` |
| The observer is in another shard and its decoder rejects the reason (§8.1) | The atom `invalid_reason` |

The reasons the runtime itself gives are never replaced, whatever `max_message_bytes` is: `normal`, the atoms of §1.4, `noproc`, and the substitutes of this table.

The substitution applies to the reason only. The signal or `'DOWN'` message itself is always delivered, and whether it terminates the receiver is decided on the substituted reason.

### 4.2 Receiving an exit signal over a link

The signal comes from the exited actor `From` with reason `R`.

| `R` | Receiver does not trap exits | Receiver traps exits |
|---|---|---|
| `normal` | Nothing happens | Receives `{'EXIT', From, normal}` |
| Anything else, including `kill` | Exits with reason `R` | Receives `{'EXIT', From, R}` |

Over a link, `kill` is an ordinary reason. Only `EXIT_SIGNAL` makes it untrappable (§4.3).

### 4.3 `EXIT_SIGNAL(pid, reason)`

Sends an exit signal from the calling actor `From` without `From` exiting. It is an effect: the signal is sent when the turn commits.

| `reason` | Target does not trap exits | Target traps exits |
|---|---|---|
| `normal` | Nothing happens | Receives `{'EXIT', From, normal}` |
| `kill` | Exits with reason `killed` | Exits with reason `killed` |
| Anything else, `R` | Exits with reason `R` | Receives `{'EXIT', From, R}` |

A target that does not exist: nothing happens. `pid` not a Pid: raises `badarg` at the instruction.

The target may be the caller itself; the same table applies, with no special case. When it takes effect is fixed in §4.8.

The host can send the signal `kill` to an actor of the shard from outside any actor. It is an input event like a message from outside (specification §9.7): it is sent between two shard slices, and the second row of the table applies. The turn the target is in is aborted (§4.8). On a settled shard the target is gone when the host has sent it, and those linked with it and monitoring it are told in the shard slices that follow (§4.10); on a shard that is not settled the signal waits behind the signals that are there.

`reason` is copied out of the caller at the instruction, like a message (§3.6): `system_limit` if its encoding exceeds `max_message_bytes`, `badarg` if the target is in another shard and the reason may not be sent there. It counts for what the turn may send (§3.5), like a message.

The signal takes its place among the effects of its turn: what it does to its target, and everything that follows from the target's exit, is done before the turn's next effect is applied. The exception is an exit signal for the committing actor itself, sent by it or coming back to it over a link: that one waits for the end of the commit (§4.8), so it comes after every later effect of the turn.

Because the target of `kill` exits with `killed`, not `kill`, actors linked to it see `killed` and the kill does not cascade as an untrappable signal.

### 4.4 Links

A link joins two actors symmetrically. There is at most one link between any pair.

| Instruction | At commit |
|---|---|
| `LINK(pid)`, target alive | The link exists. If it already existed, nothing changes |
| `LINK(pid)`, target does not exist | The caller is sent an exit signal from `pid` with reason `noproc`, handled by the table of §4.2 |
| `LINK(pid)`, `pid` is the caller | Nothing |
| `UNLINK(pid)` | The link is removed if it exists; otherwise nothing |

`pid` not a Pid raises `badarg` at the instruction.

### 4.5 Monitors

A monitor is one-directional and identified by its Reference. An actor may hold several monitors on the same target.

| Instruction | Result |
|---|---|
| `MONITOR(pid)` | Returns a new Reference at once. At commit: if the target is alive, the monitor exists; if not, the caller receives `{'DOWN', Ref, pid, noproc}` |
| `DEMONITOR(ref)` | At commit: the monitor is removed if `ref` is a monitor held by the caller; otherwise nothing. A `'DOWN'` message already in the mailbox stays there |

A monitor delivers exactly one `'DOWN'` message in its lifetime, or none if it is removed first.

An actor holds at most `max_monitors` monitors (§3.5). `MONITOR` raises `system_limit` when the monitors the actor holds and those its unfinished turn has made are that many. A monitor the turn has removed is not given back before the commit; one that ended because its target exited while the turn was under way is, since the actor no longer holds it. This is what bounds the `'DOWN'` messages one exit delivers: at most `max_monitors` for each actor that monitors it. An actor is linked at most once with each other actor, so links are bounded by the number of actors.

### 4.6 `trap_exit`

Each actor has a boolean flag, `false` when it is created. It is part of the committed state.

`SET_TRAP_EXIT(bool)` records a new value in the current turn. **The new value takes effect when the turn commits**, and is discarded if the turn aborts. A signal is always handled with the **committed** value: a signal applied while the actor is in the middle of a turn uses the value from the actor's last commit, not one the unfinished turn has set. Otherwise a turn that later aborts could decide what the signal's sender observes, against §2.6.

A signal the actor's own commit sends to itself (§4.8) is handled after that commit, so it sees the value that turn set.

### 4.7 Signals and running or absent actors

| The target is | A signal that terminates it | A signal that becomes a message |
|---|---|---|
| Waiting in a receive | It exits | Appended to the mailbox; it becomes runnable if the receive can take it |
| In the middle of a turn | That turn is aborted; it exits | Appended to the mailbox |
| Passive (durable, not in memory) | It exits, without running | Appended to its stored mailbox |

### 4.8 Signals an actor's own commit sends to itself

A commit can produce a signal for the committing actor: `EXIT_SIGNAL` aimed at itself, or `LINK` to a Pid that names nothing (§4.4). Such a signal is handled **after the commit is complete**, as if the actor were waiting in its receive (first row of §4.7). The turn that sent it has committed and all its effects stand; if the signal terminates the actor, the actor then exits with an empty final turn. A turn is never aborted by its own effects.

The same holds for an exit signal that reaches the committing actor because of what its commit did: the commit ended an actor that is linked with it, and that actor's exit comes back over the link. It is handled after the commit is complete, and the commit stands.

If the committing turn was the actor's final turn, the actor no longer exists when the signal is handled, and nothing happens. To every signal the actor is gone from the moment its final turn begins to commit: the reason it exits with is its own.

### 4.9 Shard restart

When a shard's memory is lost:

- A **durable** actor resumes from its last commit. A turn that was in progress never happened.
- A **volatile** actor is lost. It is treated as having exited with reason `shard_restart`: every surviving actor linked to it (durable actors of the same shard, and actors in other shards) is sent that exit signal, and every surviving monitor on it delivers `{'DOWN', Ref, Pid, shard_restart}`.

### 4.10 An exit is the shard's work, done in pieces

What an exit leads to (§4.1 steps 3 to 5) can be any amount of work. An actor may be linked with every other actor of its shard, and any number of monitors may be held on it (§4.5); those that end because they were told tell their own. None of this belongs to a turn, and no actor is charged for it. It is the shard's work.

The shard does it in pieces and counts each against its shard slice (specification §9.1, §9.3): one piece for each link and each monitor of an exited actor that is dealt with, and one for each signal that is handled. A piece is begun while the slice has reductions left and is always finished, so a slice can go over by less than one piece, as an actor slice can by its last instruction (specification §9.1). A shard slice that is spent ends there, and the next one takes the work up where it stopped. So no shard slice does more of it than its reductions allow and one piece besides, however many actors an exit reaches. A piece is not of a fixed size: the one that ends an actor gives up that actor's memory, its mailbox and the effects of the turn it was in, all of which the limits of one actor bound.

A shard with such work left is **not settled**. Until it is:

- **No actor runs.** The work goes before every run queue (specification §9.2). Among the actors an exit and everything that follows from it still happen as one step between two actor slices: the order of §4.1, the rules of §4.7 and §4.8, and what the actors of the shard put in each other's mailboxes do not depend on where the work was cut, nor on how long a shard slice is. Only what comes from outside in between can fall into the middle of it, as described below.
- **No timeout fires.** The shard is told the time as always (§3.4), but a timeout that has expired by it fires only when the shard is settled, and not at all if the work gave its actor a message it takes: the exit came first.
- **A commit waits.** Effects are applied in order (§2.3), and a signal is handled, with all that follows from it, where its effect stands among the others. So a commit whose effect led to signals applies its later effects only when that work is done, possibly several shard slices later. The turn has committed all the same: its checks were made before the first effect (§2.4) and nothing can undo it. Its actor is between two turns for that long. If the turn ended at a receive with a timeout, the timeout is measured from the time the shard knows when the commit is complete: its last effect applied, and the signals for its own actor handled (§4.8).
- **What comes from outside is taken as it comes**, against the shard as it is then (specification §9.7: the order of the calls is part of the history).
  - A message is put in its receiver's mailbox, or refused by its limits (§3.5), whether or not that actor is still to be told of an exit. If the signal then ends the actor, the message is discarded with the mailbox.
  - A mailbox that a waiting commit still sends to was checked for those messages before the commit began (§2.4), and they keep their place: what arrives from outside in between is checked against the mailbox with them in it, and is refused if it does not fit beside them. The same holds for the `'DOWN'` of a monitor on nobody that the commit still puts in its own actor's mailbox (§2.4). So what comes from outside never takes the room that was checked for a waiting commit. `'EXIT'` and `'DOWN'` messages that the work itself produces are never refused, as always (§3.5), and can put a mailbox over its limit as in §2.4.
  - So messages from outside to two actors can arrive before the one has been told of an exit and after the other has. Each actor still gets what is sent to it by one sender in the order it was sent (§3.2); between messages from outside and what an exit sends there never was an order to keep.
  - An exit signal from outside is put behind the signals that wait, and is handled in its turn (§4.3).
- **An actor that is still to be told is alive**: it has its name (§6), its mailbox takes messages, and it counts as an actor of the shard. An actor that has exited is gone, with its name, whoever is still to be told of it. An actor whose last turn commits and waits (above) is gone to every signal (§4.8), and is still there with its name for what comes from outside until its final commit is complete and it is removed: a message for it is accepted and discarded with its mailbox.

A shard that is not settled has work to do without any runnable actor, and its host calls it again as it does for one.

### 4.11 A shard that is not reached, and one that is gone

Signals to actors of other shards are never lost, only delayed (§4.1), and this section says what that means when the delay is long. It was decided with issue #169; what a record does is contract 08.

| Situation | Outcome |
|---|---|
| The other shard is not reached, for any length of time | Nothing is concluded. The records for it are kept and sent again; a link and a monitor stand; an actor that waits for an answer from there waits, or takes its receive timeout (§3.4). There is no `nodedown` and no `noconnection` (§12) |
| A `MONITOR` or a `LINK` was made, and its target exits, or is lost with its shard's memory, before the record has arrived there | The target's shard never knew of it and tells nobody at the exit. When the record arrives it finds no actor and is answered with `noproc` (contract 08 §4.2): the holder of the monitor gets one `{'DOWN', Ref, Pid, noproc}`, the linked actor one exit signal with `noproc`. One that has removed the monitor or the link before the answer arrives gets nothing (§4.4, §4.5) |
| A turn sends a message or an exit signal into a channel that is at its limit, because the other shard does not answer | The turn is aborted and the sender exits with `outbox_full` (§3.5). A `LINK`, a `MONITOR` and what an exit tells are never refused |
| The other shard was **declared gone** | Reserved, and not given by any runtime yet (issue #203). Each link with an actor of it gives the exit signal `shard_gone`, handled by the table of §4.2, and each monitor on one `{'DOWN', Ref, Pid, shard_gone}`, once. A message or an exit signal to an actor of it is dropped silently (§3.6). A `LINK` or a `MONITOR` on one is answered with `shard_gone` where an actor that does not exist is answered with `noproc` |

A shard is declared gone from outside the shards, by an operator, and for good; no shard concludes it of another, and no length of time brings it about (specification §10.4).

---

## 5. Spawn

### 5.1 Operands

`SPAWN(module, function, args, opts)`, `SPAWN_LINK(…)` and `SPAWN_MONITOR(…)`:

| Operand | Must be | Otherwise |
|---|---|---|
| `module`, `function` | Atoms | `badarg` |
| `args` | A list of 0–255 terms | `badarg` |
| `opts` | A Map containing only the keys below, with valid values | `badarg` |

| `opts` key | Values | Default |
|---|---|---|
| `durable` | `true`, `false` | `false` |
| `priority` | `normal`, `high` | `normal` |

A spawner grants a capability to the child by passing it among `args`, like any term; `opts` has no key for it (contract 09 §2.3).

The child is always created in the spawner's shard and bound to the spawner's release.

### 5.2 At the instruction

1. The operands are checked (§5.1).
2. `module` is resolved through the spawner's release, and the function `function` with arity `length(args)` is looked up (§10). If the module is not in the release, cannot be loaded, or does not export that function, the instruction raises **`undef` in the spawner**.
3. If the shard cannot admit another actor (specification §7.6), the instruction raises `system_limit`: it has as many as it admits (`max_actors`), or its budget (`shard_bytes`) has no room for the child as it is made, with its arguments. So does `SPAWN_MONITOR` when the spawner holds as many monitors as it may (§4.5): its monitor on the child is one of them.
4. A new Pid is allocated (§7); for `SPAWN_MONITOR` also a new Reference.
5. For a durable child, its first continuation is encoded, at the spawner's cost. If it is larger than `max_state_bytes`, or what decoding it gives does not fit the child's memory, the instruction raises `system_limit` (contract 06 §4.5).
6. The spawn effect is buffered. The instruction returns the Pid, or `{Pid, Ref}` for `SPAWN_MONITOR`.

Resolving in the spawner means a child that could not start is never created, and the spawner can handle the failure with an ordinary handler.

### 5.3 At commit

The child is created with an empty mailbox, `trap_exit` false, turn number 0, and — for `SPAWN_LINK` — a link to the spawner, or — for `SPAWN_MONITOR` — the spawner's monitor on it. Creation and the link or monitor are one step: there is no moment at which the child exists unlinked.

Effects the same turn buffered after the spawn (a `SEND` to the child, for example) are applied after it, so they find the child.

If the turn aborts, the child never exists and its Pid names nothing, forever.

### 5.4 The child's first turn

The child's first turn (§2.1) runs the starting function with `args` as its arguments. Messages that arrived at or after its creation are in its mailbox.

---

## 6. Names

Each shard has one registry mapping Atoms to Pids. A name maps to at most one actor, and an actor has at most one name. The atom `undefined` cannot be registered.

An actor's **view** of the registry is the committed registry with its own current turn's buffered `REGISTER` and `UNREGISTER` effects applied. Other actors see only the committed registry.

| Instruction | At the instruction, against the caller's view | At commit |
|---|---|---|
| `REGISTER(name, pid)` | Raises `badarg` if `name` is not an Atom or is `undefined`, if `pid` is not the Pid of a live actor in this shard (a child spawned earlier in this turn counts as live), if `name` is taken, or if `pid` already has a name | Re-checked against the committed registry with the turn's earlier effects applied (§2.4). It fails if, in that state, `name` is taken, `pid` already has a name, or `pid` is not a live actor of this shard — whatever changed since the instruction ran (another actor's commit or exit, or a name given from outside). Then the turn is aborted and the caller exits with `name_conflict`. One thing is not foreseen, as in §2.4: an actor that an earlier exit signal of the same turn ends before the name is given. Then the name is not given, and the turn commits |
| `UNREGISTER(name)` | Raises `badarg` if `name` is not a registered Atom | The name is removed if it is still registered, whichever actor holds it then; otherwise nothing |
| `WHEREIS(name)` | Returns the Pid, or the atom `undefined`. Raises `badarg` if `name` is not an Atom | — |

Any actor may register or unregister any local actor. A name is removed when its actor exits (§4.1); a name given in an actor's last turn is given and removed with it.

`SEND` to a name (§3.6) resolves it in the same view, so a turn can send to a name it has just given.

---

## 7. Serial numbers

Contract 01 §1.3 requires that Reference, Pid and Capability serials never repeat within a shard, across restarts and evictions. This is how.

- Each shard has three counters, one per type, starting at 1.
- For each counter the shard stores a durable **reserved bound** `H`: every serial below `H` may have been issued.
- Serials are issued only from a **block** `[H₀, H₀ + B)` whose bound `H = H₀ + B` is already durable. `B` is an implementation constant (suggested 4,096).
- When a block runs low, the shard reserves the next one by writing the new bound. An actor that needs a serial when no reserved serial is left is suspended, without ending its turn, until the reservation is durable.
- On activation after any loss of memory, each counter restarts at the stored `H`. The unissued remainder of the previous block is skipped.
- A serial used in a turn that aborts is not issued again.

At most `B` serials per counter are wasted per restart; the 64-bit space makes that irrelevant. Serial 0 is never issued.

How the bounds are stored and when a reservation is committed is contract 06 §6.3.

The reservation must be durable *before* issue, not merely before the using turn commits, because a volatile actor's messages can leave the shard without any durable write of their own.

---

## 8. Rejected input

Contract 02 §6.3 leaves to the caller what to do when a decoder rejects something.

### 8.1 A message from another shard

If the receiving shard's decoder rejects an **ordinary message** from the channel, with any error of contract 02 §8 (including `atom_limit`), that message is dropped, counted and logged. The channel's sequence number still advances, so one bad message cannot block the channel. The sender is not told.

**Exit signals and `'DOWN'` notifications are not dropped** by a receiver (what a volatile sender's lost memory takes with it is contract 08 §2.3). The channel carries them as records of their own, whose fixed fields (kind, source Pid, target Pid, monitor Reference) are separate from the reason term (the channel format is contract 08 §3, which meets this requirement). If the reason is rejected by the decoder, the signal is delivered with the reason replaced by `invalid_reason` (§4.1). A record whose fixed fields are malformed is a channel-level fault, handled as corruption of the channel, not as a bad message (contract 08 §6.4).

### 8.2 A request from outside

The gateway answers the caller with an error. No actor observes anything.

### 8.3 Stored state

If a durable actor's continuation, or a message in its stored mailbox, cannot be decoded when the actor is loaded, the actor does not run. It exits with reason `state_corrupt`; links and monitors are notified as for any exit (§4.1). Its stored state and mailbox are kept for diagnosis (contract 06 §9.3). The shard is unaffected, and its other actors only as by any exit (§4.1).

If the continuation decodes but its module cannot be loaded, the actor exits with reason `undef`; if it decodes but no longer fits the actor's memory, with `system_limit`. Which finding gives which reason is contract 06 §9.3.

Corruption of the shard's own metadata is a shard-level failure, outside this contract: contract 06 §9.2. Where the rows of an actor that was set aside are kept is contract 06 §9.3, which also adds one case: a continuation that no longer fits an actor's memory makes the actor exit with `system_limit`.

---

## 9. Host calls

The host ABI — which functions exist, their arguments, and how capabilities authorise them — is contract 09. This section fixes only how host calls fit into turns.

| Kind | `HOST_CALL` returns | When the host acts |
|---|---|---|
| **Immediate** | The result, in the same turn | During the instruction. It must not act on anything outside the shard; the one thing it may leave there is a line of the operator's log, which no program reads (contract 09 §4.1) |
| **Asynchronous** | A new Reference | After the turn commits |

An asynchronous call does **not** end the turn (this refines specification §6.4). The request is an effect. It is identified by the **idempotency key** (the actor's Pid, the turn number, the call's index among the turn's asynchronous calls, counted from 0), which the host passes to the outside service so that a request re-issued after a restart is recognised.

For every committed asynchronous request, exactly one message arrives in the caller's mailbox, if the caller still exists:

```
{host_reply, Ref, Result}
```

where `Result` is `{ok, Value}` or `{error, Reason}`. The Reference is at index 1, so the reply is taken with `RECEIVE_REF`. A result that cannot be delivered as a term within `max_message_bytes` is replaced by `{error, too_large}`.

The outside action may be attempted more than once (after an eviction); the reply is delivered once.

An immediate call's result is not part of the committed state. (A deterministic test host records such results as inputs, so that a run can be replayed; that is a property of the host, not of this contract.) A turn that is lost before commit runs again and may see a different value (a later clock reading, for example); this is unobservable because nothing from the lost turn escaped, but the lines it wrote to the operator's log, which the turn that runs again writes again and no program reads (contract 09 §4.1).

---

## 10. Resolving modules

Three instructions may need a module that the shard has not loaded: `CALL_EXT` / `TAIL_CALL_EXT` (by name, through the actor's release), `SPAWN*` (likewise), and `CALL_CLOSURE` / `TAIL_CALL_CLOSURE` (by the hash stored in the closure).

| Situation | Outcome |
|---|---|
| The module is loaded | The instruction proceeds |
| The module of a closure is not held, and the shard's host gives modules (contract 07 §3.10) | The actor is suspended **without ending its turn** while the host is asked for the module of that identity. When the host holds it, the instruction runs again and proceeds or raises as below; when the host says it has none, it raises `undef` |
| The name is not in the actor's release; or the module of a closure is not held and the host gives none, or has none of its identity | Raises `undef` |
| The module is loaded but has no exported function of that name and arity (`CALL_EXT`, `SPAWN*`) | Raises `undef` |
| A closure's function index is not less than its module's function count, or it has more captured terms than the function has parameters | Raises `badfun` |
| A closure is called with a number of arguments that, added to its captured terms, differs from the function's arity | Raises `badarity` |

External calls made by a closure's code are resolved through the release of the actor that is running it.

A release has what it names and the standard library, and nothing of another release: a name that the actor's release does not have is `undef` though another release of the shard has a module of it. So is every name for an actor whose release the shard was not declared (contract 07 §3.1). `CALL_CLOSURE` needs no release: the module of a closure is the one of its hash, in whatever release it is.

**An actor that waits for a module** (the second row) is one that calls a closure: a name is found through a release, and a release names only modules the shard holds, so no call by a name waits. A closure comes from wherever a term does: from an actor of a release this shard has not come to yet, by a message of another shard, or from one of a release that was taken away here, with its module forgotten (contract 07 §3.10). The actor that waits is in its turn: nothing of the turn is committed, it is in no run queue and spends nothing, the message the turn took is taken, and an exit signal ends it as it ends any actor. The turn's ceiling of reductions counts what it ran, not how long it waited. The shard tells its host the identity once, whoever waits for it (`Record::Wanted`); a shard that is lost meanwhile runs the turn of a durable actor again in its next life, from its last commit, and asks again. A module the host has not is remembered as absent, for some 1,024 identities, and a later call of a closure of it is `undef` without a question, until a module of that identity is held.

### 10.1 Going to another release

`REBIND(release)` binds the actor that runs it to the release of that number and pushes the number of the release it was bound to. From the instruction on, in the same turn, its `CALL_EXT` and its spawns are resolved through the new release, and a child it spawns is bound to it; the frames it has and the closures it holds are what they were (a closure names its module by hash), so what changes is what a name means. This is the upgrade of specification §11: an actor's program says where its boundary is, by running the instruction there.

| Operand | Outcome |
|---|---|
| The number of a release the shard was declared, or 0, not below the release the actor was bound to at its last commit | The actor is bound to it |
| A number below that release | Raises `badarg` |
| A number of no release of the shard, or a term that is no such number | Raises `badarg` |

- **Not below the last commit.** An actor goes forward, and within one turn back to where the turn began: so a turn can go to a release, find that it cannot go on there, and go back (a `code_change` that fails; one that took a message first has ended that turn, and has no way back), and nothing that asks an actor to go to an older release takes it there. The way back for a deployment is a release of a greater number that has the old modules.
- **It is the actor's at the commit.** The binding is part of the actor's state: it is the turn's while the turn runs, and a turn that does not commit leaves the actor bound as it was, for a durable actor in its row (contract 06 §5.3) and its next life.
- **`REBIND` of the release the actor is of** binds it to that, and pushes it: an actor can ask which release it is of. It raises `badarg` like any other for an actor whose release the shard was not declared in this life (§10).

The instruction does not load anything and waits for nothing: a release is declared to the shard by its host, with its modules held (contract 07 §3.1), before an actor is asked to go there.

---

## 11. Pre-registered atoms

Contract 01 §1.2 pre-registers some atoms in every shard and refers here for the rest. The complete set for v1 is:

| Group | Atoms |
|---|---|
| Values | `true`, `false`, `ok`, `error`, `undefined`, `infinity`, `timeout` |
| Classes | `error`, `exit`, `throw` |
| Raised reasons | `badarg`, `badarith`, `badfun`, `badarity`, `badmatch`, `undef`, `system_limit` |
| Exit reasons | `normal`, `kill`, `killed`, `noproc`, `nocatch`, `heap_limit`, `turn_limit`, `mailbox_full`, `outbox_full`, `name_conflict`, `state_corrupt`, `shard_restart` |
| Message tags | `EXIT`, `DOWN`, `host_reply`, `too_large`, `invalid_reason` |
| Spawn options | `durable`, `priority`, `high` |

They count against `max_atoms` like any other atom. The host ABI adds the names of its functions and the atoms of its results, with its code (contract 09 §11), and contract 10 the reason `quota` and the functions, keys and values of introspection, after those (contract 10 §10).

---

## 12. Differences from Erlang

| Erlang | RAVM |
|---|---|
| A send is delivered immediately | Delivered when the sender's turn commits |
| A process can receive many messages without any commit point | Every receive ends a turn and commits |
| A crash leaves the messages already sent | An uncaught `error` or `throw` discards the turn's effects; only the exit is seen |
| Error exit reason is `{Reason, Stacktrace}` | `Reason` alone; no stack traces in v1 |
| Unbounded mailbox | Bounded; overflow fails the local sender's turn, or drops a remote message |
| Selective receive on any pattern | `RECEIVE_REF` only |
| `spawn` of a missing function: the child dies with `undef` | The spawner gets `undef`; no child is created |
| `demonitor(Ref, [flush])` | No flush option |
| `exit(self(), normal)` has a special case | No special case |
| `nodedown`, `noconnection` | Do not exist; a lost volatile actor exits with `shard_restart`. A shard that is not reached is waited for, and one that an operator declared gone tells `shard_gone` (§4.11) |
| Names and processes can be registered across nodes (`global`) | Names are per shard |
| Port and NIF calls act immediately | Asynchronous host calls act after commit and reply by message |
