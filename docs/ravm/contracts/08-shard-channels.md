# Contract 08 — Shard channels

**Status:** Proposed
**Milestone:** RAVM M7
**Refines:** `specification.md` §8.3, §8.4, §10.2, §10.4, §10.5, §11, §12.5
**Depends on:** contracts 01 (terms), 02 (RTF), 05 (execution), 06 (persistence), 07 (the host boundary)

Until M7 a shard is alone: a message or a signal for an actor of another shard is encoded and dropped, and a link or a monitor with one is kept and tells nothing. This document says what crosses between two shards of a namespace, in which bytes, what each of them stores for it, and what a host carries.

The aim is that **what the actors of two shards observe of each other is what contract 05 says of two actors of one shard**, with two differences that are stated: a message is delivered later, and whether the other actor is alive is known only where it lives. A batch that is lost, comes twice or comes late changes nothing of it.

Contract 05 leaves the format of the channel to this one (05 §8.1) and its requirements stand; contract 06 keeps the tables `outbox` and `inbox` for it (06 §5); contract 07 names the calls as coming (07 §7).

---

## 0. Choices made here

The specification left these open. They are binding like the rest of the contract and are listed so that a reader can see where it decided. Values marked **Proposed** stand until M7 has measured several shards in Durable Objects.

| # | Choice | Section |
|---|---|---|
| X1 | **A record has a position: the incarnation of its sender and a number.** The number is counted from 1 in every incarnation, over all channels of the shard. Positions of a channel only grow, they need not follow one another, and nothing of a channel is reserved ahead or kept while it holds no record | §2.1 |
| X2 | **The receiver stores one position for each sender**, the mark, and nothing else. It applies a record only above the mark and moves the mark with it, in the same transaction | §2.2, §6 |
| X3 | **A batch begins with the oldest record its sender holds for the channel and leaves none out.** So a batch never has a gap that the receiver would have to find, and one that comes late or twice is passed over by the mark alone | §5.2 |
| X4 | **One batch of a channel is under way at a time**: the next is sent when the one before is answered or given up. Several records go in one batch; several batches do not go beside each other | §11.1 |
| X5 | **Only the messages and the exit signals of a volatile actor's turn are kept in memory only.** Every other record is stored: all of a durable actor's turn, every link, unlink, monitor and demonitor, and everything an exit tells, whoever exits | §2.3 |
| X6 | **What is kept in memory only is the end of its channel.** When a record that is stored is added behind such records, they are stored with it. So what a channel loses with the memory of its sender is a tail: nothing that was sent after a lost record arrives, but what the shard's next life sends | §2.3 |
| X7 | **A link between two shards is unlinked with an answer.** An actor that unlinks passes over every `link` of the other side until its `unlink` is answered. Without it two actors that link and unlink each other at the same time could end with a link that one of them has and the other has not, which tells nobody | §4.2 |
| X8 | **A batch is applied record by record, as the shard's work in pieces, before any actor runs.** The mark moves with each record, so a batch need not be one transaction. The answer is given when its last record is applied and committed | §6 |
| X9 | **The shard takes one batch at a time**, from whichever sender. One that is given while another is not yet applied is refused and changes nothing; the host holds it | §6.1 |
| X10 | **A batch is at most 4 MiB**, and holds at least one record. **v1** | §5.3 |
| X11 | **A channel holds at most `max_outbox_messages` records and `max_outbox_bytes` of their terms** (10,000 and 8 MiB, confirmed natively, and held against Durable Objects again when shards send to each other there). Only the messages and exit signals that a turn sends are held against it; what the shard itself must tell is never refused, and counts | §8 |
| X12 | **The store has format 2 once it holds a row that this contract adds**, and not before: a shard that has sent nothing to another shard, and was sent nothing, has the rows of contract 06 and no other | §7.5 |
| X13 | **A batch states its version.** A shard refuses a batch of a version it does not read and keeps its mark; the sender keeps the records and sends them again. Nothing is lost between two releases, and nothing is passed over that was not understood | §9 |
| X14 | **A batch whose fixed parts are wrong is refused whole** and nothing of it is applied; it is reported and given again, and a channel that is refused so every time needs an operator. A message whose term does not decode is dropped and the channel goes on (05 §8.1) | §6.4 |
| X15 | **No count of a channel is stored.** After its memory was lost a shard reads the stored records of a channel to learn what it holds, which it does to send them again. So nothing that must be known without reading them rests on a count: stored records are not held against the shard's budget | §7.4, §8 |

---

## 1. Terms used here

| Term | Meaning |
|---|---|
| **Channel** | The records one shard has for another, in their order. There is one for each ordered pair of shards that have something for each other, and none from a shard to itself |
| **Sender**, **receiver** | Of a channel: the shard that makes its records, and the shard that applies them |
| **Peer** | Of a shard: the shard at the other end of a channel, by its index |
| **Record** | One thing a shard has for another: a message, a signal, or a change to a link or a monitor (§3) |
| **Position** | Of a record: the pair of §2.1, by which a channel is ordered |
| **Held** | Of a record: the sender has it, stored or in memory, because no answer has yet covered it |
| **Mark** | Of a channel, at its receiver: the position of the last record it applied |
| **Batch** | Records of one channel as they cross, in one call of the host (§5) |
| **Answer** | What the receiver gives for a batch: its mark |

"Stored" is of a row of the store (06 §1). "Durable" and "volatile" are of an actor (05 §5.1).

---

## 2. The channel

### 2.1 Positions

A shard counts the records it makes: the first of an incarnation (06 §1) has the number 1, the next 2, whichever channel each is for. The **position** of a record is `(incarnation, number)`: the incarnation of the shard when it made the record, and that number. Positions are ordered by the incarnation first and then by the number.

- The positions of the records of one channel grow in the order in which the records were made. They need not follow one another.
- A position is never used twice: a number is used once in its incarnation, and an incarnation is written, and its transaction committed, before the shard does anything in it (06 §7.1). So nothing is reserved for positions, and a shard keeps nothing of a channel that holds no record.
- A record is made when the effect it comes from is applied: at the commit of a turn, in the order of its effects (05 §2.3), or in the piece of the shard's work that tells of an exit (05 §4.10). So the order of a channel is the order of 05 §3.2 for every pair of actors at its two ends.

### 2.2 What each end keeps

| End | Keeps |
|---|---|
| Sender | The records it holds, each with its position. Stored ones in `outbox` (§7.1) |
| Receiver | The mark: one row of `inbox` for each sender (§7.2). A sender it was never sent anything by has the mark `(0, 0)`, below every position, and no row |

The steps of a channel (specification §10.2):

| Step | Sender | Receiver |
|---|---|---|
| 1 | Commits the turn, with the records it made | |
| 2 | Gives the host a batch, which the host carries | |
| 3 | | Applies each record above its mark and moves the mark to it, in the transaction of what the record does |
| 4 | | When the last record is applied and the transaction committed: answers with its mark |
| 5 | Drops every record at or below the mark of the answer | |

Nothing of step 2 is given for a transaction that is not committed, and nothing of step 4 either (06 §6.1).

### 2.3 Stored, and in memory only

A record is **kept in memory only** if it is a message or an exit signal (§3, kinds `0x01` and `0x02`) that a turn of a volatile actor sent. Every other record is **stored**: its row is written in the transaction of the commit or of the exit it comes from (§7.4).

When a stored record is added to a channel that holds records in memory only, those are stored in the same transaction, under their positions (X6). So the records a channel holds are always stored ones, and behind them those in memory only.

What follows:

- **A stored record is applied exactly once.** It is held until an answer covers it, sent again after every loss of the sender's memory, and passed over by the mark when it comes twice.
- **A record in memory only is applied at most once**, and is lost only with the memory of its sender, which the actor that sent it does not outlive (05 §4.9).
- **What is lost is a tail.** If a record of a channel is lost, so is every later record of that incarnation of the sender. An exit, a `'DOWN'` or a message of a durable actor that arrives was therefore not sent behind a message that did not.
- **What tells of a lost actor is not lost.** A volatile actor that was lost exits with `shard_restart`, and the records for the actors of other shards that it was linked with or monitored by are made by the recovery, and stored (§7.4). They have the new incarnation, and so stand behind everything the lost life sent.

This is the guarantee of two actors on two BEAM nodes, with one thing stronger: a signal is never lost to a connection, only late (specification §10.4).

---

## 3. The records

In the layouts, as in contract 07 §2.3: `uleb` is minimal, `bytes` is a `uleb` length and that many bytes. `from` is the serial of an actor of the sender, `to` the serial of an actor of the receiver, each a `uleb(64)` that is not 0. A `document` and a `reason` are `bytes` that hold one RTF document, version byte included (contract 02 §3.1), encoded for the **Channel** context (02 §5).

| `kind` | Record | Fields | Made by |
|---|---|---|---|
| `0x01` | **message** | `to`, `document` | `SEND` to a Pid of the receiver |
| `0x02` | **signal** | `from`, `to`, `reason` | `EXIT_SIGNAL` at a Pid of the receiver (05 §4.3) |
| `0x03` | **exit** | `from`, `to`, `reason` | The exit of `from`, which was linked with `to` (05 §4.1 step 3); and the answer to a `link` whose target is not there, with the reason `noproc` |
| `0x04` | **down** | `ref`, `from`, `to`, `reason` | The exit of `from`, which `to` monitored (05 §4.1 step 4); and the answer to a `monitor` whose target is not there, with the reason `noproc` |
| `0x05` | **link** | `from`, `to` | `LINK` (05 §4.4) |
| `0x06` | **unlink** | `from`, `to` | `UNLINK` |
| `0x07` | **unlinked** | `from`, `to` | The answer to an `unlink` (§4.2) |
| `0x08` | **monitor** | `ref`, `from`, `to` | `MONITOR` (05 §4.5) |
| `0x09` | **demonitor** | `ref`, `from`, `to` | `DEMONITOR`; and the exit of `from`, which held a monitor on `to` (05 §4.1 step 5) |

`ref` is the serial of a Reference, a `uleb(64)` that is not 0. A monitor's Reference is made in the shard of the actor that holds it (05 §4.5): so in `down` it is a Reference of the receiver, and in `monitor` and `demonitor` one of the sender.

The fixed fields of every record stand apart from its term, as 05 §8.1 asks: a signal or a `'DOWN'` whose reason does not decode is still delivered (§6.3).

A record names no shard: the Pid of `from` has the index of the batch's sender, that of `to` the index of its receiver (§5.1).

### 3.1 What is encoded when

A message and the reason of an `EXIT_SIGNAL` are encoded at the instruction, in the sender, under the rules for leaving the shard (02 §5.1, 05 §4.3): a term with a Capability is `badarg`, one over `max_message_bytes` is `system_limit`. The record holds those bytes.

The reason of an `exit` or a `down` is the reason as observers of another shard see it (05 §4.1): the reason itself; the atom `too_large` if it is over `max_message_bytes`; the atom `invalid_reason` if it holds a Capability.

---

## 4. What a shard does for an actor of another shard

### 4.1 At the commit of a turn

For an effect of actor `A` that names the Pid `P` of another shard, when the effect is applied (05 §2.3 step 4):

| Effect | In `A`'s shard | Record |
|---|---|---|
| `SEND` | Nothing | `message` |
| `EXIT_SIGNAL` | Nothing | `signal` |
| `LINK(P)` | If `A` has no link with `P`: it has one from now on (06 §5.6). If it has one: nothing | `link`, if the link is new |
| `UNLINK(P)` | If `A` has a link with `P`: it is removed, and `A` has one more unlink that `P` has not answered (§4.2). If it has none: nothing | `unlink`, if a link was removed |
| `MONITOR(P)` | `A` holds the monitor | `monitor` |
| `DEMONITOR(Ref)`, a monitor on `P` | It is removed | `demonitor` |

Whether `P` is alive is not known in `A`'s shard, and for the checks and the effects of the commit it counts as alive. What 05 §4.4 and §4.5 say of a target that does not exist is done by the answer of `P`'s shard: an `exit` or a `down` with the reason `noproc`, which comes later than it would within one shard.

When `A` exits, as part of what its exit tells (05 §4.1 steps 3 to 5), in the order of that section among the actors of one shard:

| `A` had | Record |
|---|---|
| A link with `P` | `exit`, with `A`'s reason as §3.1 |
| A monitor on it that `P` holds | `down`, the same |
| A monitor it held on `P` | `demonitor` |

Its unlinks that were not answered are forgotten with it.

### 4.2 What a record does at its receiver

`From` is the Pid of `from` in the sender, `T` the actor `to` of the receiver. An actor that is not in memory is loaded for a record as for anything else (06 §8.3).

| Record | `T` is alive | `T` is not |
|---|---|---|
| `message` | It arrives in `T`'s mailbox (05 §3.1), unless it is dropped (§6.3) | Dropped silently (05 §3.6) |
| `signal` | The table of 05 §4.3, from `From` | Nothing |
| `exit` | If `T` has a link with `From`: the link is removed and the signal is handled by the table of 05 §4.2. If it has none: nothing | Nothing |
| `down` | If `T` holds the monitor `ref`, and it is one on `From`: it is removed and `{'DOWN', Ref, From, Reason}` is delivered. If not: nothing | Nothing |
| `link` | If `T` has an unlink that `From` has not answered: nothing. Otherwise `T` has a link with `From` from now on | An `exit` from `T` to `From` with the reason `noproc` is made |
| `unlink` | A link of `T` with `From` is removed if there is one. An `unlinked` from `T` to `From` is made | An `unlinked` is made |
| `unlinked` | `T` has one unlink fewer that `From` has not answered, if it had one | Nothing |
| `monitor` | `From` holds a monitor on `T` under the Reference `ref` of the sender | A `down` for `ref` from `T` to `From` with the reason `noproc` is made |
| `demonitor` | The monitor `ref` of `From` on `T` is removed if it is there | Nothing |

A record that the receiver makes in answer is a record of the channel in the other direction, stored, in the transaction of the record it answers.

**Why an unlink is answered (X7).** A link is two rows in two shards, and each side changes its own row at its own commit. If `A` unlinks `P` while `P` links `A`, the two records cross: `P`'s `link` would give `A` the link again and `A`'s `unlink` would take it from `P`, and `A` would hold a link whose other end tells it nothing. So from its `UNLINK` until the `unlinked` that answers it, `A` passes over every `link` of `P`: such a `link` was sent before `P`'s shard applied the `unlink`, which then removed `P`'s side, and both sides end without the link. A `link` that comes after the `unlinked` was sent after it, and stands. An actor may unlink the same actor again before the first is answered, so what it keeps is how many of its unlinks are not answered (the rows of the kind `0x05` in `relation`, §7.3; not the record `link`, which has the same number).

An `exit` is not passed over in that time: it is told to `T` only if `T` has the link, which it has again only by a `LINK` of its own after the unlink. Such an `exit` may be one that was sent before the other shard applied the unlink: `A` links `P`, `P` exits, and `A` unlinks and links again before `P`'s `exit` has come. `A` is then told `P`'s own reason and not `noproc`, and the `noproc` that answers its second `LINK` finds no link and does nothing. `A` is told once, and what it is told is true of some order of the events that neither shard can tell from the one that happened: `P` exited while it had the link, and neither `A`'s unlink nor its second `LINK` had reached `P`'s shard. An `exit` is not tied to the `LINK` it belongs to; that would take a number for every link, in both rows and in every record of a link, to tell two reasons apart that are both the exit of the same actor.

One thing follows that one shard does not have: an actor that links an actor of another shard which is not there, and unlinks it before the answer has come, is not told `noproc`. Its unlink came first.

A monitor needs no such answer. Only its holder makes and removes it, and what its target sends is a `down`, which the holder takes only for a monitor it still holds.

### 4.3 What a signal from another shard is to the receiver

An `exit`, a `signal` and a `down` are handled as 05 §4.7 says for an actor that waits, is in a turn or is not in memory, with the committed `trap_exit` (05 §4.6). What they lead to is the shard's work, as for any exit (05 §4.10).

---

## 5. The batch

### 5.1 Layout

```
batch   = version:u8              0x01 for this contract
          rtf:u8                  the RTF version of its terms: 0x01
          from:uleb(32)           the index of the sender
          to:uleb(32)             the index of the receiver
          records:uleb(32)        R, at least 1
          R × record

record  = incarnation:uleb(64)    its position (§2.1); neither part is 0
          number:uleb(64)
          kind:u8
          fields                  as §3 gives them for the kind, in that order
```

Nothing follows the last record.

### 5.2 Which records it holds

A batch holds records of one channel that the sender holds, **from the oldest on, in the order of their positions, none left out** up to its last (X3). They are records of committed transactions only (06 §6.1).

So between the mark of the receiver and the first record of any batch there is no record that still exists: every record before the first was covered by an answer, and is at or below the mark, or was lost with the sender's memory (§2.3). The receiver therefore looks for no gap. A batch that comes again, and one that comes after a later one, hold records at or below the mark, which are passed over (§6.2).

The positions of a batch need not follow one another, and its records may be of several incarnations of the sender.

### 5.3 Its size

A batch is at most **4,194,304 bytes** (4 MiB, **v1**), and holds as many records as the sender chooses within that, at least one. A record is at most a term of `max_message_bytes`, which is at most 1 MiB (06 §2.1), and at most 54 bytes before it: so every record fits a batch.

One call from a Durable Object to another carries 32 MiB (specification §18, fact 7). A batch is far below that so that the receiver, which holds it in memory until it is applied, and the transaction that applies it stay small beside the memory of a shard (specification §7.6).

---

## 6. Applying a batch

### 6.1 Taking it

A shard is given a batch by its host (§10). It takes the batch, or refuses it and is as it was:

| Refused as | When |
|---|---|
| `bad_version` | `version` or `rtf` is not one the build reads (§9) |
| `bad_batch` | Anything else of §5 does not hold: the input ends early or goes on, a `uleb` is not minimal or out of its range, `from` and `to` are the same or `to` is not this shard, there is no record, a position has a 0 or is not above the one before it, a `kind` is not one of §3, a serial is 0, the batch is over 4 MiB |
| `busy` | Another batch, of any sender, is not yet applied (X9); or the shard recovers (06 §7.2, §7.3) |

All of this is found before anything of the batch is applied: the fixed parts of every record are read when the batch is taken. Terms are decoded when their records are applied.

### 6.2 Record by record

A batch that was taken is the shard's work, done in pieces like what an exit leads to (05 §4.10): one piece for a record, counted against the shard slice, with the decoding of its term charged there as an RTF decoding is (02 §7). No actor is charged for it.

- The work begins when no commit is under way and no signal waits, behind what was there.
- **Until the batch is applied no actor runs.** The records are taken in the order of the batch.
- A record at or below the mark is passed over.
- A record above the mark is applied (§4.2, §6.3), **and the mark becomes its position, in the same transaction** (§7.4).
- A record that is a signal is handled with all that follows from it before the next record is applied, as an exit signal among the effects of a turn is (05 §4.3). So a message that was sent after a signal arrives after what the signal did.
- Between two records, when nothing else waits, the shard is settled and its transaction may end there (06 §6.1). A batch is not one transaction.

What comes from outside while a batch is being applied is taken as it comes (05 §4.10).

### 6.3 What is dropped, and what is never dropped

| Found when a record is applied | Result |
|---|---|
| The `document` of a `message` is rejected by the RTF decoder (02 §8), `too_large` and `atom_limit` among the errors | The message is dropped and counted (05 §8.1). The mark moves |
| The receiver's mailbox is full (05 §3.5, C4) | The message is dropped and counted. The mark moves |
| The message would take the receiving shard past its budget (specification §7.6) | The same. The message was held against the budget of its sender's shard, not of this one, and a batch is not refused for it: what stands behind the message must not wait |
| The `reason` of a `signal`, an `exit` or a `down` is rejected by the decoder | The record is applied with the atom `invalid_reason` in its place (05 §4.1, §8.1) |

A `signal`, an `exit` and a `down` are never refused by a limit (05 C5), and count for the mailbox they become a message in (05 C23).

An atom of a term that the receiver's table does not hold is added to it, and its row is written in the transaction (06 §5.2).

The shard counts what it dropped, apart for the two reasons, from the beginning of its instance; the counts are not stored. The host reads them (§10.1) and writes them out: that is the log of 05 §8.1.

### 6.4 A batch that is refused

`busy` and `bad_version` say that the batch may be given again later, unchanged.

`bad_batch` says that the bytes are not a batch: they were changed on their way, or the sender wrote what no build of §5 writes. Nothing of the batch is applied and the mark stays. The receiver's host reports it and answers the sender's host with the refusal, which reports it too and goes on as after a call that failed (§11.1): a batch that is asked for anew cures the first cause. The second comes again with every try. The sender keeps its records, its channel fills to its limit (§8), and the channel needs an operator, as a shard whose own rows cannot be read does (06 §9.2). Nothing is kept of a refusal, in the store or by a host beyond its memory. No actor of either shard observes anything but what a full channel does.

### 6.5 The answer

For every batch it took, the shard gives its host one **answer**: the mark of the channel, when the last record of the batch is applied and the transaction that holds the mark has ended (07 §3.6; here §10.2). A batch that brought nothing new is answered too, with the mark there is, once no transaction that moved it is open.

An answer may be lost. The sender then gives the same records again and is answered again.

---

## 7. What is stored

Keys and values follow the rules of 06 §5: integers in keys are big-endian and of fixed width, integers in values `uleb`.

### 7.1 `outbox`

| Table | Key | Value |
|---|---|---|
| `outbox` | `peer:u32be incarnation:u64be number:u64be` | `kind:u8 fields`: the record of §5.1 without its position |

A row exists exactly for every stored record that the shard holds (§2.3). The rows of one peer are its channel in order. A value is at most 1 MiB and 34 bytes, within what a row takes (06 §2.1).

### 7.2 `inbox`

| Table | Key | Value |
|---|---|---|
| `inbox` | `peer:u32be` | `incarnation:uleb(64) number:uleb(64)`: the mark |

One row for each shard that this shard has applied a record of. It is never deleted.

### 7.3 Links and monitors with actors of other shards

The rows of 06 §5.6 hold an actor of another shard as they hold one of this shard: their keys have the index of its shard. What changes:

- A **volatile** actor has a row in `volatile` for every link and every monitor whose other actor is of another shard, of the kinds `0x01`, `0x02` and `0x03`. They are what a recovery tells the other shards from (§7.4).
- A monitor that an actor of another shard holds on a volatile actor is therefore a stored row, of the kind `0x03`, in `volatile` (specification §10.4).
- One more kind, in `relation` only:

| `kind` | Rest of the key | Value | Means |
|---|---|---|---|
| `0x05` | `shard:u32be serial:u64be` of the other actor | `count:uleb(32)`, at least 1 | How many unlinks of the actor that other actor has not answered (§4.2) |

A volatile actor's count is kept in memory only: it ends with the actor.

### 7.4 What a commit writes

Beside the writes of 06 §6.2, in the same transactions:

| Event | Writes |
|---|---|
| A stored record is made (§2.3) | `put` its `outbox` row; and a `put` for each record of that channel that was in memory only |
| An effect of §4.1, or a record of §4.2, changes a link, a monitor or a count of unlinks | `put` or `delete` the row of 06 §5.6 or of §7.3, of this shard's actor only |
| A record is applied (§6.2) | What the record does, by 06 §6.2; `put` the `inbox` row of its sender, once in the transaction |
| An answer covers records (§2.2 step 5) | `delete_range` in `outbox`, from the first row of the peer to the row of the mark, that one included |
| An actor exits | As 06 §6.2; its rows of the kind `0x05` go with its `relation` rows |

Where these stand among the steps of 06 §6.2: the row of a record is put where the effect it comes from is applied, in step 3, in buffered order, and for what an exit tells where the other side's row is deleted. The records that were in memory only are put before the row that has them stored, in the order of their positions. The `inbox` row is put once in the transaction, in step 5, with the mark as the transaction leaves it; so is `format` in the one transaction that makes it 2 (§7.5).

A record in memory only writes nothing, and a turn of a volatile actor that sends to another shard writes no row.

Deleting what an answer covered may be lost with the transaction it is in. The records are then sent again and passed over, and the next answer deletes them.

**Recovery.** What 06 §7 says stands, with this:

- **Activation** (06 §7.1) reads nothing of a channel.
- **A lost volatile actor** (06 §7.2) is found by its rows in `volatile`, those of §7.3 among them. For each of its rows that names an actor of another shard the record of §4.1 is made, with the reason `shard_restart`, and stored, in the transaction that deletes the row. Whether the other actor still has the link or the monitor is found where it lives (§4.2).
- **The channels that hold records** are found from `outbox` by seeking from one peer's rows to the next, when the lost actors have exited. Their records are held again, with what the recovery added. Nothing in memory only is left: the records of every channel are stored ones.
- **A batch that was being applied** is gone with the memory. The mark is where the last committed transaction left it, and the sender gives the records again.
- The shard keeps no count of what a channel holds (X15): it learns the records and their sizes by reading the rows of that channel, at the latest when it is asked for its batch or when a turn's commit must be held against its limits (§8). Reading them is charged to nobody. Nothing else needs them: admission does not count stored records (§8).

So after a recovery a channel is as it was at the last committed transaction, less the records that were in memory only; and 06 §7.4 holds with one line more: every actor of another shard has been told of every volatile actor that was lost.

**An actor that is set aside** (06 §9.3) has rows that cannot be relied on, and who is told is read from the rows of the others. The rows of actors of other shards cannot be read. So of its own rows of 06 §5.6 that name an actor of another shard, each one that decodes is told as §4.1 says for an exit, with the reason the actor exits with; one that does not decode tells nobody, and the other actor keeps a link or a monitor that tells it nothing. This is among the things only a tool that reads whole stores would find.

### 7.5 The format of the store

A store that holds a row this contract adds (a row of `outbox` or of `inbox`, a row of the kind `0x05`, or a row of `volatile` that names an actor of another shard) has the format **2** (06 §5.1). The row `format` is written as 2 in the first transaction that writes such a row, and never goes back. A build of this contract reads the formats 1 and 2; a build of M6 reads 1 and refuses 2 (06 §9.2), as it must: it would take a row of the kind `0x05` for one that does not decode, and would leave `outbox` unsent.

So a shard that never has to do with another shard stays a store that the release before reads, and a deploy that is rolled back finds it (specification §11).

Specification §11 asks that a release stores nothing new until it is kept. Here that is the deployment's to keep, and it can: a row of this contract is written only for an actor of another shard, and an actor learns the Pid of one only by a start on another shard or a name found there, never from a request from outside (02 §5). Neither is part of this contract (§12): with it alone no actor has such a Pid, and no store gets format 2 before one of them is built and a program uses it. A namespace whose programs do not stays at format 1 under the new release, for as long as it likes. Once a shard has format 2 the release before cannot be gone back to for that shard, and would not serve it: it drops what is sent between shards. What is added after M8 is turned on by the level of the deployment (contract 10 §6).

---

## 8. Limits

Per-namespace parameters, as those of 05 §3.5. Both were **Proposed** until M7 and are **confirmed** by what the runtime does with a channel at each of them (`calibration.md` §13): 10,000 records are applied within one shard slice, 8 MiB leave in three batches, and a full channel is a sixth of a shard's budget, as a full mailbox is. That was measured natively. In a Durable Object a channel was driven to its limit of records, and 10,000 messages were carried from one shard to another in 0.9 s (`platform.md` §27): the limits stand.

| Parameter | Default |
|---|---|
| `max_outbox_messages`: records one channel holds | 10,000 |
| `max_outbox_bytes`: the sum of the encoded sizes (02 §6.1) of the terms of the records one channel holds | 8 MiB |

A channel's count is of every record it holds, stored and in memory only, whatever its kind.

| Situation | Outcome |
|---|---|
| A turn's `SEND` or `EXIT_SIGNAL` to another shard would take that channel past a limit when the effect is applied (05 §2.4) | The turn is aborted; the sender exits with `outbox_full`. Nothing is raised at the instruction. The check is made before any effect of the turn is applied (05 §2.4), against the channel as it stands then, and counts the messages and exit signals the same turn sent earlier to the same shard. The records the same turn makes otherwise (a link, a monitor) are not counted by it: they are never refused, and the channel holds more than its limits by them in any case (next line) |
| A record that is not a `message` or a `signal` of a turn: one of a link or a monitor, and every one an exit or an answer makes | Never refused. It counts for the channel, which can hold more than its limits by such records, as a mailbox can by `'EXIT'` and `'DOWN'` (05 C23) |
| A `message` arrives at a full mailbox, or at a shard whose budget it would pass | Dropped and counted (§6.3) |

**The budget.** Of what a channel holds, the records in memory only count for the budget of the shard (specification §7.6), by the bytes of their terms as the limit counts them, and are part of what admission holds against it. A record that gets its row with a later one (§2.3) counts no longer. A shard without a store counts as one with a store does: by whether a record would have a row. The stored records are not, as a durable actor that is as its continuation has it is not (06 §8.1): whether the shard has read them cannot be observed, and admission must be the same before and after (X15). What a turn has sent is held against the budget until its commit, wherever it is addressed (05 C15).

A channel empties as its receiver answers. One whose receiver does not answer fills, and the actors that send into it exit with `outbox_full`: that is how a shard that cannot be reached is felt by those that send to it.

### 8.1 A channel whose receiver does not answer

Decided with issue #169 (specification §10.4, 05 §4.11).

- **Nothing is dropped and nothing is concluded.** The records stay in their order, stored or in memory as §2.3 says, and the batch is given again for as long as the receiver does not answer. When it answers, however late, each record is applied once (§6).
- **The limits stay as they are**, for messages and exit signals only. A sender that goes on sending into the channel exits with `outbox_full`; it is not suspended, and its messages are not dropped. Signals and messages are not held apart beyond that: a link, a monitor and what an exit tells are never refused, and they count for the channel all the same. So the limit bounds what messages and exit signals add, and not the channel: an actor that makes a monitor and removes it again in every turn, for as long as the receiver does not answer, adds two records each time, and nothing refuses them. That a shard holds records for another, and since when the other was not reached, is seen from outside (specification §10.4); how many it holds is not yet (issue #203).
- **A record that was made while nothing was carried is applied as any other.** A `monitor` or a `link` whose target has ended meanwhile, or was lost with the receiver's memory, finds no actor and is answered `noproc` (§4.2). The receiver told nobody at that exit, since it had no row of the relation (§7.3).
- **A receiver that was declared gone** (not built; issue #203): its channel is dropped, with the rows of its outbox; the relations with its actors are ended with the reason `shard_gone`; and a batch of it is refused from then on. No shard decides this of another.

---

## 9. Two releases at once

After every deploy, shards of two releases of the runtime send to each other for some minutes, and for as long as a deploy in shares stands (specification §11).

- A batch states the version of its layout and the RTF version of its terms (§5.1).
- A build names the versions it reads and the one it sends. A build of this contract reads and sends `0x01`, with RTF `0x01`.
- A batch of a version the receiver does not read is refused with `bad_version` (§6.1). The mark stays, the sender keeps its records and sends them again; they are applied when the receiver has a release that reads them. Nothing is passed over because it was not understood.
- **A release sends nothing the release before it cannot read until no shard of that release is left** (specification §11). So a release that brings a new version reads it at once and sends the old one, and a later deploy turns the sending on. How a release is told that none is left is contract 10 §6.3: a new version is a new level of the deployment, which is raised when no shard runs a build that cannot read it.
- A new kind of record, a new field, and a limit that is raised (§5.3) are each a new version: a build refuses a `kind` it does not know as `bad_batch` in a version it reads, and that must not come about between two releases.
- What a shard stores for a channel has the version of the store (§7.5), not that of the batch: a row of `outbox` is written into whichever version of batch the build sends.

---

## 10. The calls of the boundary

These are added to contract 07 and raise the number of the boundary (07 §1.2): from 4 to 5 with the two parameters of §10.3 and the exit `outbox_full`, which came first, and to **6** with the exports here and the record of `ravm_take`. No layout of a call of 07 changes: `ravm_take` gives one more record, `ravm_open` takes two more parameters, and `ravm_run` has one more kind of work. They follow its rules: bytes cross through the two buffers (07 §2), a negative result is an error (07 §3.7), and every export here before `ravm_open` has succeeded is refused (`bad_state`). `peer` is the index of a shard.

### 10.1 What a shard has for others

| Export | Input | Output | |
|---|---|---|---|
| `ravm_channels() → i32` | | `dropped: uleb`, `rejected: uleb`, then to the end of the output, in ascending order: `peer: u32` | The messages of other shards that were dropped at a full mailbox or budget, and those dropped because they did not decode, since the instance began (§6.3). Then each channel that holds a record of a committed transaction. How many it holds is not given: the shard need not have read them (X15). It changes nothing |
| `ravm_batch(peer: i32) → i32` | | A batch (§5), or nothing: the result 0 | The batch of that channel, from its oldest record on, of committed transactions only. It changes nothing: until an answer is given or a transaction ends, the same call gives the same batch |
| `ravm_acked(len: i32) → i32` | `peer: u32`, `incarnation: uleb`, `number: uleb` | | An answer of that peer: the shard drops every record of the channel at or below this position (§2.2 step 5). A position below every record it holds changes nothing. A position the shard cannot have made (an incarnation above its own, or its own with a number above the last it used) and its own index as `peer` are `bad_input` |

While the shard recovers (06 §7.2, §7.3) `ravm_channels` names no channel and `ravm_batch` gives nothing: the channels are found when the recovery is finished (§7.4). `ravm_acked` is taken as at any time.

An answer is an input of the shard like any other (05 §4.10, specification §9.7): it is part of the open transaction, and what a channel holds, which a turn's commit is held against (§8), depends on when it was given.

### 10.2 What others have for a shard

| Export | Input | Output | |
|---|---|---|---|
| `ravm_deliver(len: i32) → i32` | A batch (§5) | | Takes the batch, to be applied by the `ravm_run` that follow (§6.2), or refuses it (§6.1) |

The answer of §6.5 is a record of `ravm_take` (07 §3.6):

| Record | Layout |
|---|---|
| A batch was applied | `0x03`, `peer: u32`, `incarnation: uleb`, `number: uleb`: the sender, and the mark |

It is given for committed transactions only, like every record of `ravm_take`, and one is given for every batch that was taken.

A shard with a batch that is not yet applied has work: `ravm_run` returns 1.

### 10.3 Errors and parameters

| | Name | Meaning |
|---|---|---|
| −10 | `busy` | `ravm_deliver`: another batch is not yet applied, or the shard recovers. The batch may be given again |
| −11 | `bad_batch` | `ravm_deliver`: the batch is not the layout of §5 (§6.1, §6.4) |
| −12 | `bad_version` | `ravm_deliver`: the batch is of a version the build does not read (§9) |

After each of them the shard is as it was before the call.

Two parameters are added to those of 07 §3.2:

| `id` | Parameter |
|---|---|
| 16 | `max_outbox_messages` |
| 17 | `max_outbox_bytes` |

---

## 11. What a host does

Beside what contract 07 §6 asks.

### 11.1 Carrying a channel

1. **After a commit and after every activation** the host asks which channels hold records (`ravm_channels`), and for each that has no call under way asks for its batch (`ravm_batch`) and sends it to the shard of that peer.
2. **One call of a channel at a time** (X4). The next batch is asked for when the call is answered or given up.
3. **The answer is given to the shard** (`ravm_acked`), and the shard is run or its transaction ended (`ravm_persist`) as after any input. An answer is taken only from the shard it is the answer of: one that names another peer than the shard it came from is not given to the module, since it would drop records that were never applied.
4. **A call that fails, or is not answered in the host's time, is made again**, with a batch that is asked for anew, for as long as the channel holds records. How long the host waits between two tries is its policy; that it tries again must not depend on another event coming: a Durable Object arms its alarm (specification §9.5).
5. **A refusal** is `busy` or `bad_version`: the same, later. Or `bad_batch`: the host reports it, and goes on as after a call that failed (§6.4).
6. **Everything of one channel goes through one stub**, kept for as long as it holds (specification §10.2, §12.5). The order of a channel does not rest on it.

Nothing is waited for before a batch is sent: it holds records of committed transactions only, and an engine that holds back what leaves an object until its writes are durable holds the call (06 §2.3).

### 11.2 Taking a batch

1. **Only from a shard of its own namespace.** The host knows who calls it; the module does not. A batch whose `from` is not the shard that called is not given to the module. A Durable Object is not told which object called it: there only objects of the namespace can call, and the host holds `from` against the shards the namespace has (`platform.md` §23).
2. **The time first** (`ravm_advance`), as in every event (07 §6.2).
3. **`ravm_deliver`, then `ravm_run`** until `ravm_take` gives the answer for that sender, which the host gives the caller, as the answer of the call or in a call of its own. It gives no answer before that.
4. **On `busy`** it holds the batch and gives it again when the one before is applied, or tells the caller to come again.
5. **A refusal is given to the caller** as what it is.

A batch is at most 4 MiB, so a call that carries one is within what one object may send another (specification §12.5).

---

## 12. What this version leaves out

| | Comes with |
|---|---|
| A shard that was declared gone: decided in §8.1, and not built | Issue #203 |
| An actor started on another shard from inside a group, moving the actors of a slot | Specification §10.6; issues #168, #201. A name is never found across shards (specification §10.3) |
| Capabilities in a message to another shard (02 §5) | Not in version 1 (contract 09 §2.5) |
| Several batches of one channel under way at once; a batch that is compressed | Later, each as a new version (§9) |
| How a release learns that no shard of the release before is left | Contract 10 §6 (M9) |
