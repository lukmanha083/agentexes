# RAVM — Planted Faults: what the tests miss

**Date:** 23 December 2026 · **Code:** `main` after `ravm-v0.5.0`, during M6 · **Status:** run over the three crates of issue #141, and every fault that survives read

A planted fault is one change to the code that a test should notice (`engineering_setup.md` §6.5 says how the run is made and what it examines). This document records the last run: how many faults were planted, how many a test caught, and every fault that survived with what was done about it. It is written again when the run is made again.

## 1. Method

- **Tool:** `cargo-mutants` 27.1.0, with `.cargo/mutants.toml` and the profile `mutants`.
- **Machine:** AMD Ryzen 7 PRO 5850U, 16 threads, 30 GB of memory, Linux 7.2, Rust 1.99.1.
- **Limit:** each run in a group of its own, 8 GB for `ravm-format` and 16 GB for `ravm-core`, without swap (`engineering_setup.md` §6.5).
- **Timeout:** set by the tool from the tests of the unchanged code for the first run of a crate: 20 seconds for `ravm-format`, 93 for `ravm-core`. The last runs of `ravm-core` and of `ravm-cf` had 300 seconds and two to four jobs (§2.1 says why).
- **Duration:** `ravm-format` 25 minutes for all 535. `ravm-core` five hours for the first run with five jobs; the faults it left were run again three times as tests were added (`--iterate`), the last two with 300 seconds each: 79 minutes for 110 faults, then 31 minutes for the 93 at the places that still survived. `ravm-cf` 10 minutes for the last run of the 34 faults its first run left; what the first took was not kept. No run of `ravm-core` with the last settings was made over all 1,307 at once.
- A fault is held against the tests of its own crate.

## 2. Counts

| Crate | Files | Planted | Caught | Did not compile | Timeout | Survive |
|---|---|---|---|---|---|---|
| `ravm-format` | `instr.rs`, `module.rs`, `rtf.rs`, `term.rs`, `validate.rs`, `wire.rs` | 535 | 451 | 76 | 4 | 4 |
| `ravm-core` | `shard.rs`, `store.rs`, `pending.rs` | 1,307 | 1,048 | 198 | 27 | 34 |
| `ravm-cf` | `runtime.rs`, `host.rs` | 163 | 145 | 13 | 2 | 3 |

**Survive** is what no test of the crate notices after the tests of this document were added. Each of them is in the section of its crate with the reason it is left: none is unread.

### 2.1 What the first run of `ravm-core` said, and what a timeout is worth

The first run over `ravm-core` took five hours and gave 884 caught, 125 surviving, 100 timeouts and 198 that did not compile. Two things about it were learned the hard way:

- **A timeout on a loaded machine is not a fault that was noticed.** Five jobs at once and other work beside them made tests slow enough to pass the 93 seconds. When the faults that had timed out were tried again with more time, 50 of them ended with every test passing: they were survivors, and 23 more were caught in time. A timeout counts as noticed only with a limit of several times what the tests take, and when the fault is of a kind that makes something stand still (§4.4, §5.3).
- **A fault in a check is caught only by a test of the check.** `Shard::check` and `Shard::check_stored` are what the tests, the simulation and the fuzzing hold a shard against. A fault that makes one of them accept more passes every test, because no function of the shard brings a shard to a state they refuse. Before this run nothing held `Shard::check` against a shard that is wrong: replacing its body by `Ok(())` survived. Now a unit test breaks a shard by hand in 26 ways and expects each to be found (§4.1).

## 3. `ravm-format`

### 3.1 Tests that were added

The first run left faults that a test could see. Each of these now fails under them:

| Test | In | What it holds that nothing held before |
|---|---|---|
| `stack_effects` (one more line) | `instr.rs` | A map of three pairs takes six terms, not five |
| `every_label_of_a_switch_is_visited` | `instr.rs` | `for_each_label` gives the label of every case and the default, for both switches |
| `a_switch_has_between_one_case_and_the_limit` | `instr.rs` | No case and 65,536 cases are `BadCount` when built, and 65,536 when decoded (no case decoded was held already); one and 65,535 are accepted |
| `counts` (more lines) | `module.rs` | A count that the payload cannot hold is refused before an entry is read; a table of 65,535 entries decodes |
| `a_switch_has_between_one_case_and_the_limit` (two more lines) | `instr.rs` | Which error a switch without its bytes gets: the count is held against two bytes for each entry before one is read, and an entry that is read is judged for itself |
| `constants_past_the_limit_end_the_encoding_where_they_pass_it` | `module.rs` | The encoding ends at the constant that passes the limit, and not at one that reaches it: which error a module gets whose next constant is forbidden |
| A line of the test of `from_parts` | `module.rs` | A `max_stack` of 65,535 is accepted |
| `the_default_limits_are_those_of_the_contract` | `rtf.rs` | 1 MiB for a message, 8 MiB for a state |
| `a_tuple_has_at_most_65_535_elements` | `rtf.rs` | 65,535 elements decode, 65,536 are `OutOfRange` |
| `deep_maps_and_closures_are_dropped_without_the_native_stack` | `term.rs` | A map and a closure 200,000 deep are dropped without recursion, as lists and tuples were |
| `floats_and_closures_compare_by_what_they_hold` | `term.rs` | The order of two floats, and of two closures by function, then by what they captured |
| The test of tail calls under a handler (more lines) | `validate.rs` | A tail call is judged by the handler ranges over its own offset, with instructions of three bytes before it |

### 3.2 Faults that survive, and why each is harmless

Each of these gives the same result as the code it changes, for every input. Two more looked so and were not: a size that is checked early and again later gives the same refusal, but an input with a second thing wrong gets another error when the early check moves. Those have tests now (§3.1), and a fault is argued harmless only when no input tells it from the code.

| Where | Fault | Why nobody can see it |
|---|---|---|
| `term.rs`, `Term::has_children` | Always `true` | It only spares `Drop` an empty work stack for a term without children. With `true` the stack is made and found empty |
| `term.rs`, `integer_against_float`: `has_fraction && b < 0.0` | `<` to `<=` | A float with a fraction is not zero |
| `wire.rs`, `Reader::uleb`: `room < 7` | `<` to `<=` | With seven bits of room a group of seven bits has nothing above them, so the second half of the condition is false. And `room` is never 7: it is 32, 25, 18, 11 or 4, or 64 down to 1 in steps of seven |
| `wire.rs`, `uleb`: `group \| 0x80` | `\|` to `^` | `group` is at most `0x7F`, so setting the top bit and flipping it are the same |

### 3.3 Timeouts

Three faults make `compare` in `term.rs` stand still (`*next += 1` to `*next *= 1`, in each of its three frames): a comparison of two tuples, lists or maps never ends, and every test that compares one runs into the timeout. They are noticed.

Faults of `Reader::u8` that give a constant, or that do not go forward, make a decoder read without end and ask for memory without end. Under the limit of the run the kernel ends the test and the fault counts as caught, or the test is still reading when its 20 seconds are over and it is the fourth timeout of the table (`Reader::u8` giving 0, in the last run); without the limit it takes the machine's memory (`engineering_setup.md` §6.5).

## 4. `ravm-core`

### 4.1 Tests that were added

The first run left 125 faults that no test noticed, and 50 of its 100 timeouts were faults that no test noticed either (§2.1). Most of them were read as missing tests. What was added, by the file it is in:

| In | What it holds that nothing held before |
|---|---|
| `src/shard.rs` (unit tests) | `check_finds_what_does_not_agree`: a shard of two actors is broken by hand in 26 ways, one field at a time, and `Shard::check` finds each (not every case singles out one clause: an actor that was roused and is in memory is refused for its queue as well). `check_stored_finds_what_the_rows_do_not_bear_out`: the same for `Shard::check_stored` and the fields it holds against the rows: the count of stored atoms, an actor at its start that is not due, and a wait until another time than its rows say |
| `tests/memory.rs` (new) | Specification §7.6 to a figure: a message counts with its size, a durable actor that is clean does not pin memory, a message and an actor from outside are admitted to the byte and refused one byte later, and actors are dropped past seven eighths of the budget |
| `tests/store.rs` | Pieces of a continuation of any other size fail `check_stored`; a row that is not what the shard holds is found (a bound, the clock, the format, the shard, the incarnation, a piece); counters at their greatest values open; no serial is issued past the bound where none can be reserved; a block is reserved at the 2,049th spawn and not before; a mailbox is held against what a turn sends whether its actor is in memory or not; no range is deleted in which no row can be; an actor from outside is stored within what a turn may spend; a read that fails stops the shard, it stays stopped, and nobody is ended on it; `persist` is false while the time is not written; `Shard::id`; a value has 1,049,600 bytes at most |
| `tests/recovery.rs` | A message is one that arrived as its row says, one thing wrong for each case (it replaces `a_message_stamped_before_its_key_is_corrupt`, which passed for other reasons than its name said: its atom was not the shard's and its arrival was not counted); a relation row that is none of the contract's, and pieces that are not whole or not in order, are corrupt whatever the continuation is; an actor that is gone when its slice comes is waited for no longer; a durable actor has its priority in the next life; a lost actor that was only linked tells its peer; an actor that is set aside leaves no `due` row and gives its place back, also where the shard found more actors than it has room for; an actor whose module the release does not have ends with `undef`; a `due` row that has come, of an actor the recovery loaded and that is not due then, goes |
| `tests/passive.rs` | As many actors as the shard keeps in memory stay there; only those that knew an actor that cannot be read are told; an actor that is not in memory has the name its rows give it, and a name that another has in memory is not given by the rows; the row of a timeout that its actor waits for no longer is no timer; `check_stored` holds the rows of an actor that is not in memory against each other (a `due` row at another time, a name its rows do not give, a `volatile` row under its serial, a timeout at a time that was looked at); an actor that was asked to collect is not dropped before it has |
| `tests/messages.rs` | A search costs a reduction for sixteen messages and one each time it is taken up, to the reduction; where a search for a reference begins; a message from outside adds all its atoms or none, also inside a list, a map and a closure; a mailbox takes a message that fills it to the byte; a mailbox is full only for an actor of this shard that is there, and the Pid of another shard reaches nobody here, by a message or by `kill`; a turn that has spent exactly its ceiling when it waits has ended in time; an actor whose search ends after its timeout goes on in the slice that ended it, as one that does not wait at all |
| `tests/signals.rs` | A message from outside fits beside what a commit under way still puts into the mailbox, and no more; each monitor an exit undoes is a piece of its own; records that stand before a last turn are given while it commits; a child that a commit has still to make is counted with it; a reason is too large by what it encodes to |
| `tests/continuation.rs` | A durable turn under any ceiling below its cost ends as `turn_limit`, whatever it would have come to (a state over its limit among them), and is stopped within one piece of work of the ceiling: every ceiling, three slicings, five states. The turn that spends exactly its ceiling commits under six slicings |
| `tests/shard.rs`, `tests/pending.rs` | The least ceiling of a turn is what it spends; empty ranges are not given below, and a `prev` that begins among deleted rows costs one search |

### 4.2 Faults that survive, and why each is left

34 faults. None of them is a test that was forgotten: each is of one of four kinds.

**No input tells the fault from the code.**

| Where | Fault | Why nobody can see it |
|---|---|---|
| `pending.rs`, `Held::cleared_before`: `from < bound` | `<` to `<=` | It then takes a range that begins at the bound, and the search goes on from that range's beginning, which is the bound it had |
| `pending.rs`, `Held::clear`: `*first < from` | `<` to `<=` | It copies a beginning that is equal |
| `pending.rs`, `Held::clear`: the place of the new range | `<` to `<=` | A range that begins where the new one does was made one with it a line earlier: there is none |
| `shard.rs`, `Relations::read`: the name, `if relations.name.is_none()` | Always | The row of a name has one key for each actor, and a table has one row for a key |
| `shard.rs`, `Storage::commit`: `store.is_none() \|\| stopped` | `\|\|` to `&&` | Without a store every write goes nowhere and nothing reads what the commit keeps; on a stopped shard every write is refused where it is made, and the commit returns after it |
| `shard.rs`, `Actor::first_candidate`: `serial < issued` | `<` to `<=` | A message that carries a reference of this shard which the shard has not made is stamped after that reference when it arrives (`Shard::arrive`), so the search that skips by stamps never skips it |
| `shard.rs`, `Shard::passivate`: `store.is_none() \|\| stopped` | `\|\|` to `&&` | Without a store no actor is durable, and the conditions below ask that it is. A stopped shard runs nothing more, and its writes are refused where they are made |
| `shard.rs`, `Shard::passivate`: the guards `!self.recovering` and `self.recovering` of the two phases | Always | During a recovery it is asked only of the actors in `parked`, and after it only of those in `idle`: an actor of the one is not in the phase of the other, so the phase alone says which arm is taken. This was read in `Shard::relieve`, not shown by a test |
| `shard.rs`, `Shard::slice`: `!is_settled() \|\| stopped` after an actor was loaded | `\|\|` to `&&` | When either holds the actor was not loaded, and the next line passes one that is not in memory |
| `shard.rs`, `Shard::slice`: `Outcome::Receive if turn > ceiling` | Never | The instruction charges one reduction of a slice that had one, and a slice is never longer than what is left of the ceiling: a turn that reaches its receive is not over it. The rule for it is kept beside the others |
| `shard.rs`, `Shard::slice`: the arm that keeps a defect's exit | Deleted | A defect ends the instruction that finds it, which has charged one reduction: its turn is not over the ceiling, and the arm below gives the same exit |
| `shard.rs`, `Shard::link` and `Shard::monitor`: `!matches!(phase, Ending)` | Always, and `==` to `!=` | One actor is ending at a time, the one whose last turn commits; a link with itself is none, and a monitor on itself tells nobody, since it is gone |
| `shard.rs`, `Shard::relate`: `telling.pid.serial == serial` | Always | It is asked of an actor that was loaded just before, or of the one whose exit is being told |

**The fault changes how much one call does, and not what is done.** The simulation and the crash tests hold runs that drop actors at every chance against runs that drop none (property P11), so what is dropped when cannot change a result; these bounds only spread the work.

| Where | Fault |
|---|---|
| `Shard::relieve`: `dropped < DROPPED`, `actors.len() > max_loaded`, `refused.len() < tried` | `<` to `<=`, `>` to `>=` |
| `Shard::relieve`: `dropped += …` (twice) | `+=` to `*=`: the count stays at nothing, and the loop ends when no actor is left to try |
| `Shard::settle`: `actors.len() > max_loaded` | `>` to `>=`: `relieve` is called once more and finds nothing to do |
| `Shard::recover`: dead peers kept in what a lost actor tells | `\|\|` to `&&` (twice): a link or a monitor with an actor that is gone is dropped here and not when it is told, and it is told to nobody either way. For a peer on another shard it would differ, and there is none before M7 |
| `Shard::summon`, `Shard::next_timer`: `fired + 1` | `+` to `*`: the rows at the time that was last looked at are looked at again. They are of actors in memory or in a run queue, which both loops pass |

**The code is a guard that no test reaches, and it was not shown that none can.**

| Where | Fault | What is known |
|---|---|---|
| `Shard::slice`: the probe at the ceiling, `budget.overdrawn() == 0` and `1 - probe.left()` | `==` to `!=`, `-` to `+` | A continuation's work that stops for its budget with only free work left would cost its actor a turn that ended in time; the probe is for that. Five states, three slicings and every ceiling (§4.1) never stop so: the last piece of work was always one that charges. With the probe wrong the other way (`&&` to `\|\|`, `==` to `!=` of the ceiling, `-` to `/`) the scan fails |
| `Shard::slice`: `_ if turn > ceiling` for a turn that ended | Never | A return, a raise and a wait charge one reduction, so they do not pass the ceiling. An instruction that charges more and then finds no room could; none was found |
| `Shard::spawn_durable`: `if budget.overdrawn() == 0` | Always | It refuses a continuation whose last charge passed what a turn may spend. From outside the cost of storing a new actor is measured only by this call, so a test would hold the call against itself; the same rule for a turn is held by the scan |

**The clause of a check finds what another clause finds too.** The unit tests break the shard so that the clause should speak, and with the fault planted the damage is still found.

| Where | Fault | Found by |
|---|---|---|
| `Shard::check_stored`: more atoms counted as stored than the table has | `\|\|` to `&&` | The atoms that count as stored are read by their names, and one more than the table has cannot be read |
| `Shard::check_stored`: an actor at its start with no timeout that is not due at 0 | `\|\|` to `&&` | Its continuation is written again from the actor and held against its rows, and one of no turn does not encode. (The damage was a count of turns of 0) |
| `Shard::check_stored`: a wait that differs from `stored.until` or from `stored.due` | `\|\|` to `&&` | Both are held against the rows, and a wait differs from one of them only when they differ from each other |

### 4.3 What the run found beside missing tests

- **A test that passed for other reasons than its name said** (`a_message_stamped_before_its_key_is_corrupt`, §4.1).
- **`Shard::check` was held against no broken shard** (§2.1).
- **Nothing held `Shard::memory` to a figure**: every fault in what a message or an actor counts survived. `tests/memory.rs` is new for it.
- **A turn is stopped within one piece of work of its ceiling, and a piece can be 98 reductions**: the writing of a continuation is charged at once (`calibration.md` §11). The scan holds that bound now.
- **Two reasons that were written were wrong, and the reviews found both.** Seven faults in the conditions of `Shard::passivate` (`&&` to `\|\|`) were first left with the reason that every condition holds for an actor that waits. One does not: an actor that was asked to collect waits and may not be dropped. Two faults at `Until::At(time) if time > self.now` in `Shard::slice` were left with the reason that the timeout fires before another actor runs. It does not: an actor whose search ends after its time goes on in the same slice, and under the fault it is queued behind the others and told later. Tests now hold both (`an_actor_that_is_to_collect_is_not_dropped_before_it_has`, `a_search_that_ends_after_its_timeout_goes_on_in_the_same_slice`), and the nine are caught. A reason for leaving a fault is a claim about the code, and is worth a second reader and, where it can be had, a test.
- No fault that survived was a defect of the shard: the code was right where the tests did not look.

### 4.4 Timeouts

27 faults, each run with 300 seconds for tests that take 40 alone, three jobs side by side. They were not each traced to the loop that does not end; they are of three kinds, and each kind is a loop whose way forward the fault takes away:

| Where | Faults | What stands still |
|---|---|---|
| `pending.rs`: `before` (3), `Held::cleared`, `Pending::delete` | 5 | A search over the open transaction that passes deleted ranges and comes back to where it was |
| `Storage::next`, `MemoryStore::prev`, `rows::split`, `Shard::read_due` giving a constant | 4 | A walk over a table that is given the same row again, or a row that never is the last |
| `Shard::is_runnable`, `is_settled`, `is_recovering`, `recover` (2), `settle` (6), `step` (2), `slice` (2), `advance`, `summon` (2) | 18 | A shard that never comes to rest: it says there is more to do, or does a piece of an exit or of a recovery for nothing, and whoever runs it until it is idle runs it for ever |

One fault that timed out in the runs before was caught with 300 seconds (`Shard::pick` giving a constant).

## 5. `ravm-cf`

A fault of `runtime.rs` or `host.rs` is held against `tests/runtime.rs`, which runs the runtime natively over a host whose store is in memory. The tests of `ravm-wasmtime`, which run the same calls through the module, are another crate's and do not count here.

### 5.1 Tests that were added

The first run left 32 faults that no test noticed. With these, 29 of them are caught:

| Test | What it holds that nothing held before |
|---|---|
| `the_numbers_of_the_boundary_are_those_of_the_contract` | `NONE` is −1, `FAILED` is −2, and each of the fourteen refusals has the number contract 07 gives it |
| `a_reason_that_cannot_leave_the_shard_leaves_as_undefined` | An exit reason with a closure in it, bare or inside a tuple, a list or a map, is given to the host as `undefined` |
| `an_actor_from_outside_has_the_priority_it_is_given_and_255_arguments_at_most` | The three priorities of `ravm_spawn` and the refusal of a number that is none; 255 arguments are taken and 256 refused |
| Lines of the tests that were there | The text of a store that does not conform is the check's own; `ravm_next_timer` is −1 when the read fails |

### 5.2 Faults that survive, and why each is left

| Where | Fault | Why it is left |
|---|---|---|
| `host.rs`, `HostStore::row`: `found < 0` | `<` to `<=`, `<` to `==` | Both differ from the code only for the answer 0, which is a row with an empty key and an empty value. A key has at least one byte (contract 06 §2.1), so no store gives it; a negative answer is refused by the length it gives as well. The code takes the answer 0 as a row and the faults refuse it: neither is pinned, and which is right is a question for the contract (§6) |
| `runtime.rs`, `Runtime::check_store`: `Err(what) if what.is_empty()` | Never | `ravm_core::conformance::store` gives no empty text: each of its failures is a sentence or begins with the name of the operation. The arm keeps an empty answer from meaning that the store conforms |

### 5.3 Timeouts

Two faults of `Runtime::run` make it say that there is more to do when there is not (`Ok(1)` for every answer, and `==` to `!=`): a host that runs a shard until it rests never stops, and so every test that does. They are noticed.

## 6. Left open

- **The answer 0 of a host's `next` or `prev`** (§5.2): `HostStore::row` takes it as a row with an empty key, which contract 06 §2.1 does not allow. Refusing it is a change to the runtime behind the boundary and was not made here.
- **The reasons of §4.2 are read from the code.** Two of them were wrong (§4.3). The others were not each shown by a test, and a fault among them may be one a test can catch.
- **The probe at the ceiling of a durable turn** (§4.2) is reached by no test. A state whose continuation stops for its budget with only free work left would show whether it is needed.
