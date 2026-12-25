# Semantic suite

RASM programs with their expected results, run by `tests/semantic.rs`.

Every exported function of arity 0 is one case; and in `actors.rasm` an
exported function of arity 1 whose comment says what it must do, which is
given the Pid of an actor of another shard that nothing is carried to. The comment on its `func`
line says what it must do:

| Comment | The function must |
|---|---|
| `; = TERM` | return `TERM` |
| `; ! CLASS TERM` | end with an uncaught exception of that class (`error`, `exit`, `throw`) and reason |
| `; ! heap_limit` | run out of memory (the suite gives a process 4,096 words) |
| `; ! signal TERM` | be ended by an exit signal with that reason (actors only) |
| `; ! mailbox_full` | end because a message of its turn does not fit a mailbox (actors only) |
| `; ! outbox_full` | end because a message of its turn does not fit the channel to another shard (actors only) |

Each case is run in one piece, one reduction at a time, seven at a time, and
with a collection before every slice; all must agree. All modules are loaded
into one release, so a case may call into another file.

The cases of `actors.rasm` are actors: each runs in a shard of its own, where
it can spawn others, and time passes when nothing else can happen. An actor
that returns leaves no value, so these cases end with `RAISE`. A function
they spawn takes an argument, so that it is not a case itself. Each is run in
whole slices, one reduction at a time, seven at a time, and with every actor
collecting before every shard slice; all must agree.

The cases of `hosts.rasm` are actors too, of a shard that has the resources
`clock`, `random` and `log`, a bucket, a database and a service (`bucket`,
`base`, `web`), and a host whose random bytes follow from a seed
(`ravm_core::host::Seeded`). One of arity 1 is started with those
granted (contract 09 §2.6), and with a name the shard does not declare,
which is left out: its argument is the map from their names to their
capabilities. One of arity 0 is granted nothing. Nothing answers a request
of an asynchronous function there, so a case holds what the instruction
does, and one that waits for its reply is told `timeout`; replies are held
by `tests/requests.rs`.

The suite must contain every instruction of contract 04, every error an
instruction raises (`denied` of a host call among them), and
an actor ended by a signal, by a full mailbox and by a full channel to
another shard; a test checks that. The cases that take a Pid of another
shard are not among those a host of the boundary runs
(`crates/ravm-wasmtime/tests/common/conformance.rs`): no call of the
boundary gives an actor such a Pid. Nor are
those of `hosts.rasm`, until the boundary has the calls that give a shard
its resources (issue #211). The
ends that need a second actor at the right moment or millions of reductions
(`name_conflict`, `turn_limit`) are in `tests/names.rs` and `tests/shard.rs`.
