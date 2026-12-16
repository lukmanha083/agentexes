# Semantic suite

RASM programs with their expected results, run by `tests/semantic.rs`.

Every exported function of arity 0 is one case. The comment on its `func`
line says what it must do:

| Comment | The function must |
|---|---|
| `; = TERM` | return `TERM` |
| `; ! CLASS TERM` | end with an uncaught exception of that class (`error`, `exit`, `throw`) and reason |
| `; ! heap_limit` | run out of memory (the suite gives a process 4,096 words) |
| `; ! signal TERM` | be ended by an exit signal with that reason (actors only) |
| `; ! mailbox_full` | end because a message of its turn does not fit a mailbox (actors only) |

Each case is run in one piece, one reduction at a time, seven at a time, and
with a collection before every slice; all must agree. All modules are loaded
into one release, so a case may call into another file.

The cases of `actors.rasm` are actors: each runs in a shard of its own, where
it can spawn others, and time passes when nothing else can happen. An actor
that returns leaves no value, so these cases end with `RAISE`. A function
they spawn takes an argument, so that it is not a case itself. Each is run in
whole slices, one reduction at a time, seven at a time, and with every actor
collecting before every shard slice; all must agree.

The suite must contain every instruction of contract 04 except `HOST_CALL`
(there is no host to call until M8), every error an instruction raises, and
an actor ended by a signal and by a full mailbox; a test checks that. The
ends that need a second actor at the right moment or millions of reductions
(`name_conflict`, `turn_limit`) are in `tests/names.rs` and `tests/shard.rs`.
