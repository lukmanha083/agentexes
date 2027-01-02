# Contract 06 — Persistence

**Status:** Merged. Its values were confirmed by the measurements of M6a (specification §18)
**Milestone:** RAVM M5
**Refines:** `specification.md` §8, §9.6, §15 (the exit criteria of M5)
**Depends on:** contracts 01 (terms), 02 (RTF), 03 (module format), 04 (instructions), 05 (execution)

Contract 05 says what a turn's commit does to the actors of a shard. This document says what of it is written down, in which bytes, and what a shard is when it is built again from what was written: after its memory was lost, or for one actor that was dropped from memory because it was idle.

The aim is that **the store holds, after every transaction, exactly one shard: the one that every turn committed so far has left**, and that **whether an actor is in memory is never observable**.

Contract 05 leaves three procedures to this one: a storage write that fails (05 §2.3; here §9.1), the reservation of serials (05 §7; here §6.3), and metadata that cannot be read (05 §8.3; here §9.2).

---

## 0. Choices made here

The specification left these open. They are binding like the rest of the contract and are listed so that a reader can see where it decided. The values that were **Proposed** until the measurements of M6a were confirmed by them (specification §18), and each says so where it stands: the largest value of a row (§2.1), `max_state_bytes` (§4.5) and the block of serials (§6.3).

| # | Choice | Section |
|---|---|---|
| P1 | **The store is an ordered key-value store with named tables**: a key and a value are byte strings, keys of a table are ordered byte by byte. Every layout is defined here, in the core, once; an adapter only gets, puts, deletes and finds the next key. The same bytes are stored natively, under Wasmtime and in a Durable Object | §2, §5 |
| P2 | **A transaction ends only where the shard is settled** (05 §4.10). An exit and all that follows from it are in one transaction, or in none | §6.1 |
| P3 | **After a durable actor's commit its memory is what decoding its continuation gives.** The result is the same whether the actor stays in memory or is loaded later; what the turn is charged for it is in §4.5 | §4.4 |
| P4 | A term that the continuation reaches twice is **written twice**, and is twice in memory after the commit. RTF has no sharing (contract 02 §6.1) | §4.4 |
| P5 | The continuation is **encoded at the end of the turn, and the memory built again from it, at the actor's cost**: both count for the turn's ceiling and may be cut. A durable child's first continuation is encoded at `SPAWN`, at the spawner's cost | §4.5 |
| P6 | **Atoms are stored by their text**, everywhere. No numbering of atoms outlives a shard's memory. The *set* of atoms the shard knows is stored, because it decides what an outside request may contain and when the table is full | §5.2 |
| P7 | A volatile actor writes nothing of its own. What is stored of it is **only its links and monitors with durable actors**, so that those can be told when it is lost | §5.6 |
| P8 | **Recovery ends every lost volatile actor as an exit with the reason `shard_restart`**, one after another in the order of their Pids, each told as any exit is (05 §4.1). It is the shard's work, done in pieces, and no actor runs before it is finished | §7.2 |
| P9 | After a recovery the actors that have something to do join their run queues **in a fixed order**: those whose time has come, in the order of their times, then those with a stored message, in the order of their Pids. The order in which they stood before is not stored | §7.3 |
| P10 | What a turn in progress had done is lost with the memory, **also what it had been charged**: after a recovery every actor stands at its last commit, its search for a message not begun | §7.3 |
| P11 | **When an actor is dropped from memory and loaded again is not fixed here.** It cannot be observed, so it is the host's policy; the one exception is the moment at which rows that cannot be read are found (§9.3). What is fixed is who may be dropped and what must be written first. Loading and dropping spend no reductions of any slice | §8 |
| P14 | **A timeout's time is not in the continuation.** It is known only when the commit is complete (05 §4.10), after the continuation has been measured and written; it is in the `actor` row and in `due` | §4.2, §5.3 |
| P15 | **Serials are reserved ahead**, in a transaction that is committed anyway, so that one is there for an input that needs it while the shard is not settled | §6.3 |
| P12 | A stored actor that cannot be read is **set aside**: its row moves to the table `quarantine` and its mailbox behind it, its state stays where it is, and to every actor it has exited with `state_corrupt` | §9.3 |
| P13 | The store states one **format version**. A build reads the versions it names and refuses a store of any other, without writing to it | §5.1, §9.2 |
| P16 | **The operations of the store are those any ordered engine can give cheaply**: writes that read nothing, point reads, seeks, one atomic commit. Nothing in the core depends on how the engine keeps its rows, so a B-tree (SQLite) and a log-structured merge tree are both adapters | §2.5 |
| P17 | **Programs have tables of two tiers, as actors have**: a **memory table** is kept in the shard's memory only, outside every actor's memory, and is empty after the shard's memory was lost; a **stored table** is a table of the store whose name begins with `db_`. Both are ordered, have no owner, and are written with the turn. They are what RAVM has in place of ETS, and with them it needs neither DETS nor Mnesia. A storage engine written in RAVM (a log-structured merge tree, and on it a wide-column database, a queue, a stream) is built on them. M5 fixes what they can rely on, not how a program reaches them | §2.6 |
| P18 | **An actor's stored state ends with the actor.** What a supervisor starts in its place begins from its start function, as on BEAM. Stored state is for the loss of the shard's memory, not for the failure of an actor | §3.1 |

---

## 1. Terms used here

| Term | Meaning |
|---|---|
| **Store** | What keeps a shard's rows: §2 |
| **Row** | A key and its value in a table of the store |
| **Transaction** | The writes between two commits of the store: all of them are kept, or none (§2) |
| **Stored state** | The rows of a shard after a transaction |
| **Loaded** | Of an actor: in the shard's memory. An actor that is not loaded is **passive** (05 §4.7) |
| **Activation** | The beginning of a shard's life in memory, from an empty store or from stored state |
| **Incarnation** | The number of activations of the shard, counted from 1 |
| **Lost** | Of a volatile actor: it was alive when the shard's memory was lost |

"Durable" of an actor is the spawn option (05 §5.1). "Durable" of a write means that no failure of the process, the machine or the host loses it (§2.3).

---

## 2. The store

### 2.1 Operations

A store holds **tables**. A table is there when it has a row: it is not declared, and an empty table and one that never was are the same. A table's name is 1 to 32 bytes of `a`–`z`, `0`–`9` and `_`; the core's tables are those of §5 (others: §2.6). A table maps keys to values; both are byte strings, a key of 1 to 512 bytes, a value of 0 to 1,049,600 bytes: 1 MiB and 1,024 bytes (the chunk of specification §8.3, with room for what a row puts in front of a message of 1 MiB, §5.5. **Confirmed** by M6a: a row of a Durable Object takes 8 MiB, and the limit stays where it is, since a row costs the same whatever it holds and every adapter then takes the same rows; specification §18, facts 1 and 11). A host must not set `max_message_bytes` above 1 MiB while this is the limit. Keys of a table are ordered as byte strings: byte by byte, a proper prefix before what it is a prefix of.

| Operation | Gives |
|---|---|
| `get(table, key)` | The value under `key`, or nothing |
| `put(table, key, value)` | — . The row is there afterwards, with this value |
| `delete(table, key)` | — . The row is not there afterwards; deleting what is not there is no error |
| `delete_range(table, from, to)` | — . No row with `from ≤ key < to` is there afterwards. `to` may be left out: then no row with `from ≤ key` is |
| `next(table, from)` | The row with the least key that is `≥ from`, or nothing |
| `prev(table, before)` | The row with the greatest key that is `< before`, or nothing. `before` may be left out: then the last row of the table |
| `commit()` | — . Ends the transaction (§2.2) |

A write gives back nothing: not what it replaced or removed, and not whether a row was there (§2.5).

Every operation can fail (§9.1). None of them yields to another event of the host: between the call and its return nothing else reads or writes the store.

One shard has one store, and nothing but that shard writes to it.

### 2.2 Transactions

- The writes since the last `commit` (or since the store was opened) are the **open transaction**.
- A read sees the writes of the open transaction.
- `commit` makes the open transaction durable as a whole. If the shard's memory is lost, the store holds every transaction whose `commit` returned, **all or nothing of the one whose `commit` was under way, and nothing of an open one**.
- There is no operation that undoes an open transaction. The only way to drop it is to drop the shard's memory and open the store again (§9.1).

### 2.3 What "durable" must mean

After `commit` returns, one of these holds, and the adapter says which:

1. the transaction is durable; or
2. nothing that the host lets out after this point (a message to another shard, an answer to a request, a call of a host function, an alarm that was set) can be seen outside before the transaction is durable, and a failure before that loses the shard's memory too.

The second is what a Durable Object's output gate gives (specification §8.3), and its adapter says the second. M6a found that the gate holds a call to another object as it holds a response, and that an object that ends before its writes are durable takes the calls that were held with it (specification §18, fact 5). That a request to elsewhere (`fetch`) is held in the same way is documented and was not measured. Whether an alarm that is set is held was not measured either, and nothing rests on it: an alarm says only that the shard is to run, and carries no time and no row. The adapter sets it in the event of the commit, and sets it again from `due` at every activation (specification §8.4), so one that outlives a transaction that was lost wakes a shard that finds nothing due, and one that was lost with its transaction is set again by the recovery that follows.

### 2.4 Adapters

| Adapter | Since | A table is |
|---|---|---|
| In memory | M5 | An ordered map. For tests, the simulation and Wasm |
| SQLite file | M5 | `CREATE TABLE "t_<name>" (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID`, made in the transaction that first writes to it; one SQL transaction for each transaction of §2.2, begun by its first write. The prefix keeps the names of §2.1 apart from those an engine has for itself (`sqlite_…`; in a Durable Object `_cf_…`) |
| Durable Object | M6 | The same tables in the object's SQLite. The open transaction is not one of the database: its writes are kept in memory, in the order of their keys, reads go through them, and `commit` gives them to the database in one event that does not wait between them (`transactionSync`) |

A transaction stays open over several shard slices (P2), between which a Durable Object admits other events: its adapter must keep the open transaction together across them. M6a found that the platform has no transaction that does (specification §18, fact 11): SQL may not begin or end one, a transaction of the platform that waits admits no other event, and without one whatever an event wrote is committed as soon as the event waits. So the adapter keeps the open transaction in memory, with a store over its store that is part of the core (`ravm_core::pending`) and passes the conformance checks like any other:

- Between two commits the store below is only read. A read sees the open transaction first: a row it put or deleted, a range it deleted, and the store below for the rest.
- `commit` gives the open transaction to the store below and commits it, and the host does this in one event that does not wait. Of each table the ranges that were deleted are given first, then the rows that were deleted by their keys, then the rows that were put, each in the order of their keys.
- What is given is what the transaction comes to, not every write of it: a row that was put several times is put once, and of a row that was put and deleted the put is not given. The delete is, since a row of that key may have been there before the transaction and must not be there after it (§2.1).
- A search does not pay again for what was deleted in front of the row it finds (§2.5). The rows of the store below that it must pass because the transaction deleted them cost a search of the store below each, once: they are then held as one deleted range, which later searches step over, and which is given to the store below as a range. A row that was put and deleted within the transaction is not below and costs none.
- An operation of the store below that fails is the last thing the store does: every operation after it fails (§9.1).

What §2.2 asks then holds: the loss of the shard's memory loses the open transaction and nothing else, and a commit is whole or not there if the store below keeps what it is given in one event whole. The open transaction is in the memory of the host until its commit, beside what the shard holds.

The three hold the same bytes for the same shard. A set of conformance checks of §2.1 and §2.2 is written once and run against each (`ravm_core::conformance`): it is part of the core so that an adapter runs it where it runs, a Durable Object's in Wasm. What §2.3 asks cannot be checked from inside: each adapter says which of the two holds.

**The SQLite file** (`ravm-host`). Commits are durable when `commit` returns, the first case of §2.3: the file and its journal are synced at every commit, and the directory when a journal goes (`synchronous = EXTRA`). The native host always opens its store so. Whoever opens a store may ask for no syncing at all (`synchronous = OFF`): then neither case of §2.3 holds, a commit that returned may be lost with the machine and the file may be left corrupt, which is for tests and for what can be built again. The file is locked from the moment it is opened (`locking_mode = EXCLUSIVE`, and a transaction that writes nothing to take the lock): it is the store of one shard, and a second opening fails. Its journal is the rollback journal beside it (`journal_mode = DELETE`). A store whose engine has failed once fails every operation after that (§9.1): the engine may have dropped the open transaction, and a later write would stand outside any. A file is marked as a store in the transaction of its first write: its `application_id` is `0x5241564D` (`RAVM`), and its `user_version` is the version of this layout, 1. A database that is not so marked and has anything in it, a table or a view or an index, is not opened, nor one of another version; one that is not opened is left as it was, its journal mode too. That version says how tables are kept in the file; what the rows hold has its own, the `format` row of §5.1.

**The native host** (`ravm-host`, the program of the same name) runs one shard over such a file and has one table of its own in it, `host`, which the core leaves alone like any table it does not know (§2.6). Its row `started`, with an empty value, says that the function the host was told to start with has been spawned; it is written in the transaction of that spawn, so the function is started once, whatever is lost before a commit. The host writes out what happened in the shard only when the transaction it happened in is committed.

### 2.5 What the core asks of an engine, and what it does not

The adapters of §2.4 all sit on a B-tree. The operations are chosen so that an engine of another kind fits under them as well, a log-structured merge tree (LSM) in particular (P16). What follows binds the core as much as the engine: a later change to the core must not ask for more.

| The core | So an engine |
|---|---|
| Writes without reading: `put`, `delete` and `delete_range` give nothing back | May take a write as an appended record (a memtable entry, a tombstone, a range tombstone) |
| Reads one key (`get`) or seeks (`next`). It never counts rows and never asks for a table's size. It does not go backward itself: `prev` is there for the tables of programs (§2.6) | Needs a point read and an iterator in both directions, nothing else |
| Reads its own open transaction (§2.2) | Keeps the open transaction where reads find it: a write batch that can be searched, or the engine's own transaction |
| Ends a transaction with one `commit`, and never undoes one | Needs one atomic, durable batch write: a record of a write-ahead log |
| Is the only writer, and does one operation at a time (§2.1) | Needs no locks, no snapshots and no detection of conflicts |
| Compares keys as byte strings only | Needs no comparator of its own. With one key space instead of tables, the row `(table, key)` is stored under the table's name, a byte `0x00`, and `key`: names hold no `0x00`, so the order within every table is kept |

What the core's use looks like, for whoever builds or tunes an engine:

- **New keys mostly ascend.** Serials and arrivals only grow (§5), so new rows of `actor`, `state`, `mailbox` and `relation` come after the old ones of their table or of their actor.
- **`mailbox` and `due` are queues**: rows are deleted roughly in the order they were written, and the next read seeks to where the deleted ones were. **An engine must keep the cost of `next` bounded however many rows were deleted in front of the row it finds.** A B-tree does; an LSM engine must compact ranges that are dense with deletions, or this is where it becomes slow.
- **`state` is written whole at every turn** of its actor (§4.4), in values of up to 1 MiB. An LSM engine that keeps large values apart from its keys suits this; one that does not rewrites them at every level.
- **Whole-table reads are rare**: `atom` at activation (§7.1); during a recovery `volatile`, the rows of `due` whose time has come and the first row of each mailbox (§7.2, §7.3); `relation` when an actor whose rows cannot be read exits (§9.3). Everything else is a read of one actor's rows, or of one row.

An engine may do work of its own at any time (compaction, a checkpoint, flushing) as long as no result of an operation shows it and §2.2 holds.

A later version of this contract may add operations (a cursor that goes on from where it stands, a read as of an earlier commit). None changes a stored byte, and M5 needs none.

### 2.6 The tables of programs

Programs have tables of their own, in two tiers like the tiers of actors (P17):

| Tier | Kept | After the shard's memory was lost | Costs |
|---|---|---|---|
| **Memory table** | In the shard's memory, outside every actor's memory. Nothing of it is in the store | It is empty | No write to the store; the shard's memory, which is small (specification §3) |
| **Stored table** | In the store, under a name that begins with `db_`. A host may keep rows of it in memory as well, which cannot be observed | All of it is there | A write to the store with the turn's commit |

A memory table is the in-memory database of a shard: reads and writes at the speed of memory, for what may be lost or can be built again. It is not in an actor's memory for three reasons: terms there are never changed (contract 01), so a table held as a term is copied where it is changed and walked whole by every collection; a durable actor's memory is written whole at every turn (§4.4); and an actor's memory ends with the actor, where a table must not. A program that wants memory speed and durability reads a memory table and writes both, or relies on the host's keeping stored rows in memory.

They are what a storage engine written in RAVM is built on: a log-structured merge tree with its log, its sorted segments and its manifest, and on that a wide-column database, a queue, a stream. How a program reaches them (instructions or host calls, what they are charged, how much one turn may write, who may use which table) is a later contract, after the host interface (contract 09 §12 leaves them out of M8). What is fixed here is what such a table is, so that the store of M5 does not change when they come:

- **It has the operations and limits of §2.1**, whichever its tier. A stored table is a table of the shard's store; the core neither reads nor writes it, and a build that finds a table it does not know leaves it alone. `format` (§5.1) does not cover it: what is kept in it carries a version of its own.
- **It belongs to the shard, not to an actor.** No actor's exit deletes a row of it. A recovery leaves all of a stored table and nothing of a memory table (§7.4); otherwise a row is gone only when a program deletes it.
- **A write is an effect of the turn that makes it** (05 §2.2), in both tiers: buffered, applied at the turn's commit in buffered order, and dropped if the turn aborts. A write to a stored table is in that commit's transaction (§6.1). So a stored table and the actor state that speaks of it cannot disagree after a failure, and several writes of one turn are all there or none is.
- **A read gives the committed state of the shard at that moment, with the turn's own writes over it.** A turn that is cut and taken up again may find, at a later read, what another actor committed in between, as it may find a message that arrived in between.
- **It belongs to one shard.** Data that spans shards is a matter of M7 and later.

**Against BEAM.** An ETS table is in memory, belongs to a process and is deleted when its owner exits; what must be on disc needs DETS, and transactions need Mnesia. Here a memory table is ETS without the owner, and a stored table is the same table kept in the store and written in the transaction of a turn. Neither DETS nor Mnesia has a counterpart.

**On Cloudflare a shard's memory is lost often**: a Durable Object that has been idle is evicted, not only one that failed (specification §3). A memory table is empty after that. What must be there after a quiet minute belongs in a stored table.

**What a log-structured engine finds here.** Not binding; it shows that nothing is missing.

| Part of the engine | On these tables |
|---|---|
| Log | Rows under sequence numbers that grow. A record is durable when the turn that wrote it has committed |
| Memtable | A memory table, built again from the log after the shard's memory was lost |
| Segment | Rows `(segment, block)`, a block of at most 1 MiB, written once and never changed. Read by `get`, or by `next` and `prev` |
| Manifest | The rows that say which segments are live. A flush or a compaction writes its segments over as many turns as it needs and makes them live, and the old ones dead, in **one** turn: that step is atomic |
| Old segments | `delete_range` |

What such an engine must mind: the writes of one turn are part of one transaction, which the store must take (§6.1); a value is at most 1 MiB (§2.1); and one shard's store is as large as the platform lets one Durable Object be (specification §3). Data beyond that is spread over shards, or its segments are kept outside the store.

---

## 3. What is stored of a shard

| Of | Stored | Not stored |
|---|---|---|
| The shard | Its index, the incarnation, the format version, the time it was last told, the bounds of its serials, the count of stored messages, the number of its durable actors, the atoms it knows | Its run queues, signals on their way, a commit under way, its configuration |
| A durable actor | Its continuation (§4), priority, `trap_exit`, turn number, the receive it stands in front of and until when, its mailbox, its links, the monitors it holds and those on it, its name | Its turn in progress: the effect buffer, terms the turn made, where a search of the mailbox has come |
| A volatile actor | Its links and monitors with durable actors (P7) | Everything else |
| The registry of names | The names of durable actors | The names of volatile actors |

The configuration (05, specification §7.6) belongs to the host and is given at every activation. Stored state is not checked against a limit that was lowered since it was written, with two exceptions: a continuation that no longer fits an actor's memory (§9.3), and more stored atoms than `max_atoms` (§9.2).

**The invariant.** At every `commit`, the stored state is the committed state of the shard (05 §2.3) at that point, restricted to the first two columns above. No row reflects a turn that has not committed, and no committed turn of a durable actor is missing from the rows.

### 3.1 What outlives what

Two things can be lost, and they are kept apart (P18):

| What fails | A durable actor's state | On BEAM |
|---|---|---|
| **The actor**: it exits, for whatever reason (05 §4.1) | Is deleted with it (§6.2). An actor that a supervisor starts in its place has a new Pid and begins at its start function, with what the supervisor gives it | The same: a restarted child runs its `init` again, and the heap and the mailbox of the one before are gone |
| **The shard's memory**: an eviction, a failure of the host, a failure of the store (§9.1) | Is all there: the actor goes on from its last commit (§7.3) | Everything is lost with the node, but what a program wrote to disc itself (DETS, Mnesia) |

So stored state is never what a restart by a supervisor brings back. This is deliberate: an actor that failed may have failed because of its state, and starting again from that state would fail again. A restart begins from a state that is known to work.

State that must outlive an actor is therefore kept somewhere else, as on BEAM, where it is kept in a table whose owner is another process (ETS with an heir) or on disc:

- in **another durable actor** that holds it and is not the one that fails; or
- later, in a **table of programs** (§2.6), which no actor's exit deletes.

The first is all M5 gives.

---

## 4. The continuation

### 4.1 Where an actor can be stored

A turn ends where the actor ends and at every receive (05 §2.1). So a stored actor is in one of three places:

| Place | The actor |
|---|---|
| **Start** | Was spawned and has not begun its first turn |
| **Receive** | Has committed a turn that ended at `RECEIVE` |
| **Receive for a reference** | Has committed a turn that ended at `RECEIVE_REF` |

There is no stored form of an actor inside a turn.

### 4.2 Layout

Primitives are those of contract 02 §2 (`u8`, minimal `uleb`, `bytes(n)`). A term is encoded as in contract 02 §3, without a version byte, in the **Storage** context (02 §5).

```
continuation = version:u8                  0x01 for this contract
               rtf:u8                      the RTF version of its terms: 0x01
               turn:uleb(64)               turns committed (05 §2.1)
               place
               modules:uleb(32)            M, at least 1
               M × bytes(32)               module hashes (contract 03)
               frames:uleb(32)             F, at least 1
               F × frame                   oldest first

place        = 0x00                                  start
             | 0x01                                  receive
             | 0x02 shard:uleb(32) serial:uleb(64)   receive for this reference

frame        = module:uleb(32)             index into the hashes above
               function:uleb(32)           index into that module's functions
               position:uleb(32)           byte offset of an instruction in its code
               height:uleb(32)             terms on its operand stack
               slots × term                slot 0 first; slots = arity + locals
               height × term               bottom of the stack first
```

- `position` of the **newest** frame is the receive instruction the actor stands in front of, with that instruction's operands taken off the stack already; at the start it is 0. `position` of every **other** frame is the call instruction that entered the frame after it, with the call's operands taken off.
- Until when the actor waits is not here but in its `actor` row (§5.3, P14): the continuation is measured and written before the commit's effects are applied, and a timeout is measured from the time the shard knows when the commit is complete (05 §4.10).
- Handlers are not stored: which handler covers a position is in the module (contract 04).

### 4.3 What makes it unique, and what a decoder rejects

A decoder is strict: for every input `b` it accepts, `encode(decode(b)) = b`, and the interpreter can run what it built without a check failing that validated code relies on. It does not check that the frames are a chain of calls the code could have made. It rejects, as the error named, whatever breaks one of these rules:

| Rule | Error |
|---|---|
| `version` and `rtf` are versions the build reads | `bad_version` |
| Outside the terms: every `uleb` is minimal and in its range, and the input does not end early. Nothing follows the last frame | `malformed` |
| The hashes are distinct, each is used by a frame, and they are in the order in which the frames first use them | `malformed` |
| At the start: `turn` is 0, there is one frame, its `position` is 0 and its `height` is 0. At a receive: `turn` is at least 1 | `malformed` |
| Every term is accepted by the RTF decoder in the Storage context (an input that ends inside a term is its `truncated`), and holds no atom the shard's table does not (§5.2): that one is `unknown_atom` | The RTF error (contract 02 §8) |
| Every module is in the shard's release | `no_module` |
| `function` names a function of its module | `bad_frame` |
| `position` is the offset of an instruction: in the newest frame `RECEIVE` for place `0x01` and `RECEIVE_REF` for `0x02`; in every other frame a call that is not a tail call | `bad_frame` |
| `height` is the height the validator found before that instruction (contract 04 §3) less the instruction's operands | `bad_frame` |
| The frames and their terms fit the actor's memory (`actor_words`) | `no_room` |

The length is not checked against `max_state_bytes` here: that limit is checked where a continuation is written (§4.5), never where one is read, so that lowering it does not turn stored actors away. What a decoder may be given is bounded by the memory it must fit.

What the shard does with each error is in §9.3. A decoder never panics, and its work is bounded by a constant multiple of the input's length and charged like the RTF decoder's (contract 02 §7).

A slot or stack term is not checked against what the code expects of it: instructions check their operands as they run (contract 04).

### 4.4 The memory after a commit

When a turn of a durable actor commits, the actor's memory becomes **what decoding the continuation just written gives**: its frames, and for each slot and stack entry the term as the RTF decoder builds it. Nothing else of the turn is left: no term that is no longer reachable, and no sharing between two places that reach the same term (P4).

So everything that decides what the actor does and what it is charged from then on is a function of its stored rows. An implementation may reach that memory by a collection and never look at the bytes again; it must be the same memory, and the turn is charged as if the bytes had been decoded (§4.5). Decoding the same bytes later, to load the actor, is charged to nobody (§8.3). A collection that was asked for from outside and has not begun is done by this.

This is what a durable actor costs besides its writes: every turn walks all the actor has. Writing only what changed is a later step (specification §8.3).

### 4.5 When it is encoded, and its limits

| Step | Rule |
|---|---|
| End of a turn at a receive | The continuation is encoded, and the actor's memory built from it (§4.4), as the last work of the turn: charged to the actor like an RTF encoding and an RTF decoding, and a constant besides for what the shard writes of it (specification §9.3), counted for the turn's ceiling (05 §2.7), and cut and taken up again like any instruction that walks a term. Until it is done the turn has not ended: the actor is runnable and in its turn, and what arrives for it waits in its mailbox |
| Its length is over `max_state_bytes`, or its decoded form does not fit `actor_words` | Commit-time check 1 of 05 §2.4 fails: the turn is aborted and the actor exits with `system_limit`. The encoder stops as soon as the limit is passed. The second case is real: a term reached twice is counted twice (P4) |
| `SPAWN` with `durable` true | The child's continuation at the start is encoded at the instruction, after the arguments are copied, at the spawner's cost, and the child's memory becomes what decoding it gives (§4.4). If it is over `max_state_bytes`, or its decoded form does not fit `actor_words`, the instruction raises `system_limit` in the spawner (05 §5.2): no child is made that could not be loaded |
| A final turn | Nothing is encoded: the actor's rows are deleted (§6.2) |

`max_state_bytes` is the limit of contract 02 §6.2 (8 MiB, confirmed by M6a) and measures the whole continuation of §4.2, not one term.

A volatile actor is never encoded, and none of this section changes what it does or is charged.

---

## 5. The tables

Integers **in keys** are big-endian and of fixed width, so that the order of the keys is the order of the numbers: `u32be`, `u64be`. This is the one exception to the convention of the contracts' README. Integers **in values** are `uleb`, minimal. A Pid or a Reference in a value is `shard:uleb(32) serial:uleb(64)`.

| Table | Key | Value |
|---|---|---|
| `meta` | A name (§5.1) | See §5.1 |
| `atom` | The atom's text: 1–255 bytes of UTF-8 | Empty |
| `actor` | `serial:u64be` | `priority:u8 flags:u8 until wait [release]` (§5.3) |
| `state` | `serial:u64be chunk:u32be` | A piece of the continuation (§5.4) |
| `mailbox` | `serial:u64be arrival:u64be` | `stamp:uleb(64) key document` (§5.5) |
| `relation` | `serial:u64be kind:u8 …` | See §5.6 |
| `volatile` | The same as `relation` | The same |
| `name` | The name's text | `serial:uleb(64)` of the actor that holds it |
| `due` | `time:u64be serial:u64be` | Empty |
| `quarantine` | `serial:u64be` | `incarnation:uleb(64) length:u8`, an error name of that many bytes of UTF-8, then the bytes the `actor` row had, at most 1,048,576 (§9.3) |
| | `serial:u64be arrival:u64be` | A message the actor had not taken when it was set aside: the key and the value of its `mailbox` row (§9.3) |

`serial` is always the serial of a Pid of this shard.

The names `outbox`, `inbox`, `host_call` and `module` are kept for M7 and M8 (specification §8.6) and are not defined here. `outbox` and `inbox` are defined by contract 08 §7, with one more kind of row in `relation` and the format 2 of a store that holds any of them. `host_call`, and a table `capability` beside it, are defined by contract 09 §7, with the format 3. A build of M5 or M6 neither reads nor writes them. `module` is not a table of the shard: a module comes from its host at every activation, loaded or held (contract 07 §3.1), and what a host keeps of them is the host's (contract 07 §6.3). The release of an actor is in its row (§5.3), with the format 4.

### 5.1 `meta`

The key is the name in ASCII.

| Key | Value | Written |
|---|---|---|
| `format` | `uleb(32)`: 1 for this contract | When the store is first used |
| `shard` | `uleb(32)`: the shard's index | When the store is first used |
| `incarnation` | `uleb(64)` | At every activation (§7.1) |
| `pids`, `references`, `capabilities` | `uleb(64)`: the reserved bound of that counter (05 §7) | When a block is reserved (§6.3) |
| `clock` | `now:uleb(64) arrivals:uleb(64) actors:uleb(64)`: the time the shard was last told, how many messages it has ever stored, and how many durable actors are alive | In every transaction in which one of them changed |

### 5.2 `atom`

One row for every atom the shard's table holds (contract 02 §6.2), written in the transaction in which the atom was added. The pre-registered atoms (05 §11) and those of the release's modules are among them: an activation writes the rows of those that are not stored yet.

At activation the table is built from the build's pre-registered atoms, the modules of the release as the host loaded them, and then the stored rows in key order. Which number an atom gets is not stored and may differ from one activation to the next: nothing depends on it (contract 01 §3.4).

### 5.3 `actor`

A row exists exactly for every durable actor that is alive.

- `priority`: `0x00` max, `0x01` high, `0x02` normal.
- `flags`: bit 0 is `trap_exit` as the actor's last commit left it (05 §4.6). Bit 1 says that the row ends with `release`. The other bits are 0.
- `until`: `0x00`, the actor waits for ever or is at its start; or `0x01 time:uleb(64)`, it waits until the shard's time is this (05 §3.4). The time is that of the completed commit plus the timeout; for a timeout of 0, that time itself.
- `wait = incarnation:uleb(64) carried:uleb(64) unpaid:uleb(64)`: the **wait record**, written when the actor is dropped from memory and kept current while it is passive (§8.2, §8.3). `carried` is what the turn in progress has spent on searching the mailbox (05 §3.3, C17), `unpaid` how many messages arrived since and were looked at and left. A record whose `incarnation` is not the shard's is read as two zeros. A new actor's record is three zeros.

- `release = uleb(32)`, not 0: the release the actor is bound to (specification §11; contract 07 §3.1). It is there, and bit 1 of `flags` is set, exactly for an actor of a release other than the base release: the row of an actor of the base release is what it was before releases. A row whose bit 1 is set and that has no release, or the release 0, is not a row (§9.3).

The row is written when the actor is spawned, when a commit changes `trap_exit` or `until`, and when the wait record is. An actor whose every receive waits for ever writes it once. An actor keeps its release until a turn of its own gives it another (`REBIND`, contract 05 §10.1): the row is written again at the commit of that turn, with the release the turn ended on, and not at all by a turn that went to a release and back. A turn that is lost leaves the row, so the next life has the actor in the release of its last commit, with the message that asked it to go still in its mailbox.

A store that holds a row with a release has the format **4** (§5.1), written in the first transaction that writes such a row. A build of this contract reads 1 to 4; a build before releases refuses 4. A shard gets the format 4 with the first durable actor of a release that was declared, and never by a deploy alone: a deployment that declares no release to its shards can be rolled back (specification §11). The releases themselves are no rows of the shard: its host gives them at every activation (contract 07 §3.1).

### 5.4 `state`

The continuation of §4.2, cut into pieces under `chunk` 0, 1, 2 and so on: every piece but the last is of exactly 1,048,576 bytes, and the last of 1 to 1,048,576. Rows of an actor beyond the last piece do not exist: a commit that writes fewer pieces than the one before deletes the rest.

### 5.5 `mailbox`

One row for every message in a durable actor's mailbox, in the order of `arrival`.

- `arrival` is the count of messages the shard had stored before this one (`clock`, §5.1): it grows by one for each row written and is never used twice.
- `stamp` is the serial the shard's next Reference would have got when the message arrived, raised as 05 §3.3 (C16) needs: what lets a search skip the messages that cannot contain a reference.
- `key` is `0x00`, or `0x01 shard:uleb(32) serial:uleb(64)`: the Reference that is element 1 of the message, if it is a tuple with one there (05 §3.3).
- `document` is the message's RTF document, whole, version byte included: also for `'EXIT'` and `'DOWN'`, whose reason is written out in each row.

The message a turn in progress has taken stays in its row until that turn commits (§6.2).

### 5.6 `relation` and `volatile`

`relation` holds the rows of durable actors, `volatile` those of volatile actors; the layouts are the same. The key begins with the serial of the actor the row belongs to.

| `kind` | Rest of the key | Value | Means |
|---|---|---|---|
| `0x01` | `shard:u32be serial:u64be` of the other actor | Empty | A link with that actor (05 §4.4) |
| `0x02` | `serial:u64be` of the Reference | The Pid of the target | A monitor the actor holds (05 §4.5) |
| `0x03` | `shard:u32be serial:u64be` of the Reference | The Pid of the holder | A monitor on the actor |
| `0x04` | Nothing | The name's text | The actor's name (05 §6). Not in `volatile` |

- A **durable** actor has a row for every link and monitor it has, whoever the other actor is.
- A **volatile** actor has a row only for a link or monitor whose other actor is a durable actor of this shard. (Those with actors of other shards come with M7: contract 08 §7.3.)
- So a relation between two durable actors is two rows of `relation`; between a durable and a volatile actor, one row of each table; between two volatile actors, none.
- `name` and the rows of kind `0x04` say the same thing in both directions, and are written and deleted together.

### 5.7 `due`

A row `(time, serial)` exists exactly when the stored actor `serial` will have something to do at `time` without a message arriving:

| The actor | Row |
|---|---|
| At the start | `(0, serial)` |
| At a receive, `until` a time | `(that time, serial)` |
| At a receive, for ever | None |

It is written and deleted with the `state` and `actor` rows it follows from. `next(due, "")` is the earliest: what a host turns into an alarm (specification §9.6).

---

## 6. Commit

### 6.1 Transactions and turns

- A transaction may end, by `commit`, **only when the shard is settled** (05 §4.10): no commit of a turn is under way, no signal waits, and nobody is still to be told of an exit. It may hold the writes of any number of turns (05 §2.3).
- The shard ends the open transaction **before anything leaves it**: before a message to another shard is transmitted, a host call is started, a request from outside is answered, or the host is told that an input was taken. What must leave is held until then (specification §8.3).
- An input from outside (a message, a time, a kill, a spawn, a name; 05 C19, C29, §6) that the shard takes while it is not settled is in the same transaction as what was under way.
- A transaction has no bound of its own: one exit that many durable actors are told of is one transaction, with a row for each of them. What a store takes in one transaction is measured in M6a; a transaction it refuses is a failure of §9.1.
- A transaction that changed nothing need not be committed.

### 6.2 The writes of one turn

What the commit of a turn of actor `A` writes, in this order. "Durable" and "volatile" are of the actor the write concerns.

| # | Step of 05 §2.3 | Writes |
|---|---|---|
| 1 | The consumed message is removed | `A` durable: `delete` its `mailbox` row |
| 2 | The continuation is recorded | `A` durable: `put` the `state` pieces and delete surplus ones; `delete` its `due` row if it has one |
| 3 | Each effect, in buffered order: | |
| | a message to a durable actor of this shard | `put` a `mailbox` row |
| | a spawn of a durable child | `put` its `actor` row, its `state` pieces, and `due` `(0, child)`; for `SPAWN_LINK` and `SPAWN_MONITOR` the rows of the link or monitor |
| | a link, an unlink, a monitor, a demonitor | `put` or `delete` the rows of §5.6 on both sides |
| | a name given or taken away, the actor durable | `put` or `delete` the `name` row and the row of kind `0x04` |
| | `trap_exit` changed, `A` durable | `put` `A`'s `actor` row |
| | an exit signal | Nothing by itself; what it leads to is below |
| 4 | The commit is complete (05 §4.10) and `A` is alive | `A` durable: if `until` differs from the stored one, `put` its `actor` row; if it is a time, `put` the `due` row |
| 5 | Once in the transaction | `put` `clock` if the time, the count of messages or the number of durable actors changed; a `put` in `atom` for each atom added |

What follows from an exit, whoever exits and for whatever reason (05 §4.1), in the same transaction:

| Event | Writes |
|---|---|
| A durable actor exits | `delete` its `actor` row; `delete_range` its `state`, `mailbox` and `relation` rows; `delete` its `name` and `due` rows |
| A volatile actor exits | `delete_range` its `volatile` rows |
| Either | For each link and monitor it had, `delete` the row on the other side |
| An `'EXIT'` or `'DOWN'` becomes a message for a durable actor | `put` a `mailbox` row |

Inputs from outside:

| Input | Writes |
|---|---|
| A message for a durable actor | `put` a `mailbox` row |
| A spawn of a durable actor | As the spawn of a durable child above. Its continuation is encoded when the host asks, and the spawn is refused with `system_limit` on the conditions of §4.5. It is made when the shard is settled, and its rows are committed before its Pid is given (issue #95) |
| A name given to a durable actor | `put` the `name` row and the row of kind `0x04` |
| A time | `clock`, once in the transaction |
| A kill | What the exit writes |

A turn that aborts writes only what its actor's exit does. Nothing of its effect buffer reaches the store.

### 6.3 Serials

Each of the three counters of 05 §7 has its bound in `meta`. The block size is 4,096 (confirmed by M6a: a block costs one row written, and a commit that is waited for takes 2 to 3 ms, so a block is paid once for 4,096 serials; `platform.md` §5.2, §5.4).

- A serial is issued only below a bound whose transaction has been committed (§2.3).
- A new store has the bound 1 for each counter: nothing is reserved. Every activation takes each counter's stored bound as the first serial it issues and writes that bound plus one block (§7.1), so what an earlier life may have issued is never issued again.
- **Ahead** (P15): whenever a transaction is committed and fewer than half a block of a counter is left, the next bound is written in it. A counter that low is itself a reason to commit when the shard is settled, also where nothing else was written: so the next block is reserved before the last is used up.
- When an actor needs a serial and none is reserved, the shard writes the next bound and commits. Actors run only while the shard is settled (05 C30), so the open transaction can be ended there (§6.1). With a store whose `commit` returns, the suspension of 05 §7 is never seen by an actor.
- A spawn from outside that needs a Pid when none is reserved **and the shard is not settled** is refused with `system_limit`: the transaction cannot be ended there (P2). It takes more than half a block of spawns from outside during one exit to get there.

The count of stored messages (`clock`) needs no reservation: an `arrival` never leaves the shard, and its row and the count are in one transaction.

### 6.4 The commit steps

The exit criterion of M5 speaks of "every commit step". The steps are:

| # | Step | A failure here leaves the store |
|---|---|---|
| 1 | Before any operation of §2.1, and after it | With no part of the open transaction |
| 2 | Inside `commit` | With all of the transaction, or none |
| 3 | After `commit`, before what was held leaves | With the transaction; nothing was seen outside |
| 4 | While what was held leaves | With the transaction; some of it was seen outside (M7 and M8 make that safe to repeat; for what goes to another shard, contract 08 §2) |
| 5 | Any of 1 to 3 during a recovery (§7) | In a state from which recovery begins again |

Steps 1, 2 and 5 are what the simulation loses a shard at (`engineering_setup.md` §6.3): at every operation that writes, at `commit` before it is made and as it returns, and at the same of an activation and a recovery. It does not let a read fail. Step 3 is the state after a commit, which a loss at the first write after it leaves. Step 4 has nothing to lose yet: nothing leaves a shard before M7.

---

## 7. Recovery

### 7.1 Activation

1. Read `format`. A store in which no table of §5 has a row is **new**: `format`, `shard`, the bounds and `clock` are written, and `incarnation` as 0. Otherwise check `format` and `shard` (§9.2).
2. Raise `incarnation` by one and write it. So the first activation is incarnation 1.
3. Build the atom table (§5.2), writing the rows that are missing. Take each counter from its bound and write the bound plus one block (§6.3). Take the time, the count of messages and the number of durable actors from `clock`; in a new store all three are 0.
4. Commit.

Activation does no work that grows with the number of actors or of rows, apart from reading the atoms, of which there are at most `max_atoms`. No actor is loaded, and no row of an actor is read for what it holds: of each table only whether it has a row is asked. How many durable actors there are is the number in `clock`; a store with no row in `actor` has none, whatever that number says.

The shard's time is the stored one until it is told a later one (05 C19). A host tells it the time before any other input.

### 7.2 Lost volatile actors

After activation, and before any actor runs, every lost actor that a durable actor is linked with or monitors, or that monitors one, is ended. They are the actors with rows in `volatile` (P7), and they are taken in the order of their serials, which is the order of the rows. For each:

1. Its `volatile` rows are read and deleted.
2. It exits with the reason `shard_restart`, as an actor whose last turn aborted (05 §4.1, §4.9): the durable actors linked with it are sent the exit signal, in the order of their Pids; the durable actors that monitor it are sent `{'DOWN', Ref, Pid, shard_restart}`, in the order of their References; the monitors it held are removed from their targets. The rows on the other side are deleted as each is told.
3. What the signals lead to is done as for any exit (05 §4.10): an actor that does not trap exits ends, and tells its own.

This is the shard's work, done in pieces and counted against the shard slice like 05 §4.10. Between two lost actors the shard is settled and may commit; a failure then leaves the rest for the next activation, which goes on in the same order.

A lost actor with no link and no monitor to a durable actor had nothing a durable actor could observe, and is gone without a trace. A name it held is free: it was never stored.

**Only the durable actors that a lost actor's rows name are loaded for this**, to be told: what is read does not grow with the actors that have nothing to do with a lost one. One that was loaded for this may be dropped from memory again before the recovery is finished, as §8 lets any actor that waits: the notice it was sent is in its mailbox rows, and the end of the recovery finds it there (§7.3). Nor is any loaded before its turn to be told comes: whether a durable actor has the link or the monitor is asked of its rows. So a recovery need not hold all it tells at once, not those that one lost actor's exit tells either. A durable actor is told only of what its own rows say as well (§5.6): a `volatile` row that names an actor whose rows have no such link or monitor is deleted and tells that actor nothing. An actor that has ended since, as the first lost actor's exit may have ended it, is not there to be told. The lost actor exits all the same, whether anybody is left to be told or not. The other way round is not looked for: the rows of both sides are written in one transaction (§6.2), and a link or a monitor of a durable actor with a lost one that has no `volatile` row is not found by a recovery. When the last lost actor has exited, the table `volatile` is empty; a row of it that is no actor's, or is under the serial of a stored actor, is deleted and nobody exits for it.

### 7.3 The actors after a recovery

When §7.2 is finished, **every durable actor stands where its last commit left it** (§4.1): at its start, or in front of its receive with its stored mailbox, its search not begun, with nothing spent and nothing unpaid (P10). The effects of every committed turn are there; nothing of an uncommitted one is.

The actors that have something to do join their run queues in this order (P9):

1. those with a row in `due` whose time is at or before the shard's time, in the order of the rows;
2. then those with at least one row in `mailbox` that are not among the first, in the order of their serials.

Every other actor waits, and is not read at all: a recovery loads no actor that has nothing to do. A later `due` row fires when the shard is told its time, as 05 §3.4 says.

Who they are is read from the tables: the rows of `due` up to the shard's time, and for the second group the first row of each actor in `mailbox`, found by seeking from one actor's rows to the next. The messages of an actor that was set aside are not among them: they went to `quarantine` with it (§9.3). Of each, its `actor` row is read for its priority, and nothing else: **an actor that joins its queue is loaded when its slice comes**, or when something else needs it before (a message, a signal), and is then what it was when the recovery finished, its search not begun. So the actors that have something to do need not be in memory together.

Finding them is work that grows with their number and with nothing else. It is done in one step when the last lost actor has exited, before any actor runs; it is charged to nobody (§8.3).

**Inputs during a recovery.** Until both steps are finished, an input from outside is only stored: a message becomes a `mailbox` row, a time is taken, a kill ends its actor. Nothing wakes, no timeout fires and nothing counts as unpaid. An actor that an input is for is loaded for it, and has no place in a run queue until the recovery is finished. The two groups are formed from the rows as they are then.

### 7.4 What a recovery is equivalent to

The state after a recovery is the state of the shard at its last committed transaction in which:

- every actor that was in a turn has not begun it;
- every actor that waited in front of its receive has not yet searched its mailbox, and so has not yet timed out either: one whose time is told before it is given a slice may still take a message that arrives first, which 05 §3.4 allows of any timeout;
- every volatile actor has been ended with `shard_restart`;
- no input has arrived that was taken after that transaction;
- every memory table of programs is empty (§2.6).

Each is something that can happen without a failure: an actor waiting for its slice, an actor ended from outside (as by 05 C29, with another reason), an input that comes later, a program that deleted its rows. This is the sense in which **recovery always yields a state reachable without the crash**. What a failure can change besides is the order in which actors run next (P9) and what the lost turns had been charged (P10); it cannot change what any committed turn did.

Two recoveries from the same stored state, given the same inputs, give the same run: recovery is as deterministic as the shard (specification §9.7).

---

## 8. Passivation

### 8.1 Who may be dropped from memory

An actor may be dropped when all of these hold:

- it is durable;
- it waits: it stands in front of a receive, has searched its mailbox, and found nothing it takes (so it is in no run queue and in no turn);
- nothing is pending for it that the rows do not hold (a collection asked for from outside, for one).

The shard need not be settled. A signal or a message that is on its way to an actor loads it again when it arrives (§8.3), and what dropping writes (§8.2) is in the transaction that is open. So those that one exit tells need not be in memory together: one that was told and still waits may be dropped before the next is loaded.

Its mailbox need not be empty: an actor in front of `RECEIVE_REF` may hold messages it does not take.

A passive actor is an actor of the shard like any other: it counts for `max_actors` (05 §5.2), which is why the number of durable actors is stored (§5.1).

When the host does so, and how many actors it keeps loaded, is its policy (P11): after a while, when too many are in memory, or when what they hold nears the shard's budget (specification §7.6, §8.5). A volatile actor is never dropped: it has no stored state.

What the shard holds against its budget when it admits an actor or a message leaves out every durable actor that is as its continuation has it, in memory or not (specification §7.6). So whether one is dropped changes nothing that is refused, and the policy stays one that cannot be observed. Loading an actor is never refused: what it is loaded for was accepted before.

### 8.2 What dropping writes

The actor's rows are current by the invariant of §3. Only the wait record (§5.3) is not: it is written, in the open transaction, if `carried` or `unpaid` is not zero or the stored record is of this incarnation and differs. The actor may leave memory once that is written; the transaction need not be committed first, because a failure before it loses the memory as well.

### 8.3 A passive actor

To everything a passive actor is as if it were loaded (05 §4.7):

| Event | Result |
|---|---|
| A message arrives | It is stored in the mailbox. If the actor's receive takes it, the actor becomes runnable at that moment, in the place of its run queue it would have got loaded. If not, `unpaid` grows by one |
| Its `due` time comes | It becomes runnable, in the order of 05 C19 among loaded and passive actors alike |
| A signal that ends it | It exits without running: its rows are deleted and its links and monitors are told, from the rows of §5.6 |
| A signal that becomes a message | As a message |
| Its name is looked up, it is linked, monitored, sent to | As for a loaded actor |
| The mailbox limits of 05 §3.5 | Counted over its stored rows |

**The shard keeps nothing of an actor that is not in memory.** That there is one is its `actor` row; when it is due is its `due` row; its name is in `name`, and in its own row of kind `0x04` (§5.6). So what a shard holds in memory does not grow with the actors that wait, and an activation need not learn of them (§7.1). An implementation may load an actor, wholly or in part, to do any of this. Loading and dropping are charged to no actor **and spend nothing of a shard slice or an actor slice** (P11): a slice that was shorter for them would cut an instruction elsewhere, and so change what is charged and who runs next. How much of them a host does in one event is bounded by its own policy.

**Dropping and loading is invisible.** A run in which actors are dropped at any points that §8.1 allows has the same commits, in the same order, with the same charges, as the run in which none is dropped.

---

## 9. Failures

### 9.1 An operation of the store fails

Any operation of §2.1 may fail, a read as well as a write. Then:

1. The shard stops. It runs no actor and takes no input; what it held to leave (§6.1) is dropped.
2. Its memory is dropped, and with it the open transaction (§2.2).
3. The host activates the shard again from the store, as after an eviction (05 §4.9, here §7).

No part of a turn whose transaction did not commit has happened (05 §2.3). The shard never goes on in memory past a failed operation.

A failure that comes again at the same place after an activation (a store that is full, a transaction it does not take) is not one the shard can get past: the host stops activating it, and it needs an operator, as in §9.2.

### 9.2 The shard's own rows cannot be read

| Found at activation | Result |
|---|---|
| `format` is not a version the build reads | The shard is not activated. Nothing is written |
| `format` is of a level after the one the shard is opened at (contract 10 §6.2) | The same: a store does not go back below a level it was committed at |
| `shard` is not the index the host gave | The same |
| A row of `meta` is missing, `format` among them, in a store that is not new (§7.1), or one does not decode; a key of `atom` is not an atom's text; there are more atoms than `max_atoms` | The same |

The host is given an error that says which. A shard in this state needs an operator; no actor observes anything.

### 9.3 An actor's rows cannot be read

Found when the actor is loaded, or when one of its messages is taken. This is the one place where the moment of loading can be observed (P11): the actor exits when its rows are first read, which a host may do before anything needs the actor. A recovery does not look for such actors: one that has nothing to do is not read by it (§7.3), and is found when something is for it, in whichever life that is.

| Found | The actor exits with |
|---|---|
| Its `actor` row does not decode; a `state` piece is missing, of the wrong length, or the continuation is rejected as `bad_version`, `malformed`, `bad_frame` or by the RTF decoder | `state_corrupt` (05 §8.3) |
| The continuation is rejected as `no_module` | `undef` (05 §8.3) |
| The continuation is rejected as `no_room` | `system_limit` |
| A `mailbox` row does not decode, or its document is rejected by the RTF decoder | `state_corrupt` |
| A row of §5.6 does not decode | `state_corrupt` |
| A `mailbox` row is beyond the arrivals the shard has counted (`clock`, §5.1; §5.5), a message with a key of this shard is not stamped after it, or the continuation's count of turns is the largest there is | `state_corrupt` |
| Its row of kind 4 gives it a name that is no atom of the table, that another actor has, or that the table `name` does not give it | `state_corrupt` |

In each case the actor exits as one whose turn aborted: its links and monitors are told (05 §4.1), and its `relation`, `name` and `due` rows are deleted. Who is told is read from the rows of the other actors, since its own cannot be relied on: this is the one read of the whole table `relation`, and it is made only here. Its `actor` row is moved to `quarantine`, behind the incarnation and the name of the error, cut to 1,048,576 bytes if it is longer; its `mailbox` rows are moved to `quarantine` too, each under the key it had, which begins with the actor's serial and so stands behind the actor's row there; and its `state` rows are left as they are. All of it is kept for diagnosis (P12). The messages are moved so that the table `mailbox` holds those of actors that are there and no others: a recovery looks through it for the actors that have a message (§7.3), and what it reads must not grow with the actors that were set aside. A `state` row whose serial has no `actor` row belongs to an actor that was set aside, and is ignored; serials are never used again, so it can never be taken for another's.

The shard is not affected, and its other actors only as by any exit: an actor linked with this one that does not trap exits ends as well (05 §4.1).

**Rows that are nobody's.** No recovery looks through the store, so rows that no actor has are found where they are read, and no actor exits for them:

| Rows | Deleted |
|---|---|
| Every row of `actor`, `state`, `mailbox` and `relation` under a serial the shard has not issued (§6.3) | At activation, so that nothing is kept under a serial for the actor that gets it |
| A row of `volatile` that is no actor's, or is under the serial of a stored actor | By the recovery (§7.2) |
| A row of `due` of an actor that is not there, or that is not stored as due then | When its time is looked at and its actor is known not to be due then: there is none, or it is in memory. A recovery does not read an actor to learn it, and leaves a second row of an actor that is not in memory |

What is found only when an actor is loaded makes that actor exit, by the table above: a second monitor under one Reference, a name the registry gives another. What is not found at all, because nothing reads the two rows together: a link or a monitor between two stored actors that only one of them has, and one with a serial that has no actor; a row of `name` whose holder is not there; a stored actor that waits until a time and has no `due` row; a row of `actor` whose key is no serial. None of these is written by a shard, whose transactions are whole (§6): they are what a store that lost or changed rows would hold. Finding them takes a read of the whole store, which is a tool's work and not the runtime's; there is none yet.

### 9.4 A turn that takes the shard down

An actor that fails is contained: it exits and its state is deleted (§3.1). A fault of the virtual machine or of the host inside a turn (a trap, the memory limit of the isolate) is not: the shard's memory is lost, the recovery puts the actor back at its last commit with the same message in front of it (§7.3), and because the shard is deterministic the same turn runs and fails again.

This contract does not end that loop. BEAM's answer to a failure that repeats is the supervisor's restart intensity, after which it gives up and passes the failure upward; the same must hold one level up here, between the host and the shard. What is there for it: `incarnation` counts the activations (§5.1), a kill ends an actor without running it (05 C29), and §9.1 lets a host stop activating a shard. Which actor ran when the memory was lost is not stored, since storing it would cost a write for every turn. What a host does is decided with the Durable Object adapter (M6).

---

## 10. What M5 does not define

| Left to | What |
|---|---|
| M6 | The Durable Object adapter; alarms from `due`; what an eviction looks like to the host; what a host does when activations fail one after another (§9.4) |
| M7 | `outbox` and `inbox`; relations with actors of other shards, and telling them of a lost volatile actor (specification §8.4 step 4). Written as contract 08 §7 |
| M8 | `host_call` and `module`; capabilities and their serials beyond the reserved bound; reading a continuation of an older release (specification §11). `host_call` and the table `capability` are written as contract 09 §7; the release of an actor as §5.3, and the modules as what a host gives (contract 07 §3.1) |
| Later | Writing only what changed of a continuation; state beyond `max_state_bytes` in R2 (specification §8.3); an engine other than SQLite under the store (§2.5); how programs reach their tables, and the engines written on them (§2.6) |
