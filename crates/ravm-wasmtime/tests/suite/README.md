# The cases across shards

`across.rasm` is the suite of what an actor is told of an actor of
another shard and does to it (contract 08 §4, contract 05 §4), in the
manner of the semantic suite (`crates/ravm-core/tests/suite/`).

Every exported function of arity 1 whose `func` line has a comment is
one case. It runs in a shard of its own and is given the Pid of its
**partner**, an actor of another shard: `NAME__partner/0` if the file
has one, and `partner/0` otherwise, which ends with the message that
comes. The comment says how the case must end, as in the semantic suite:

| Comment | The case must |
|---|---|
| `; ! exit <term>` | end by `RAISE exit` with that term |
| `; ! signal <term>` | be ended by an exit signal with that reason |

and before it, optionally, what the partner is:

| Word | The partner |
|---|---|
| `gone` | has ended when the case begins (`gone/0`) |
| `lost` | is lost with the memory of its shard, once both shards have come to rest |

A host of the boundary has no Pid to give (contract 07 §3.4): the case
is spawned as a stand-in that waits for the Pid, which a shard of the
test sends it in a batch. The two shards are run until both rest, with
every batch and answer between them carried. A shard is told the time
when it has nothing else to do, which is before anything it sent has
been carried: a case that waits for a time learns nothing of the other
shard by it, and waits for a message instead.

`tests/common/conformance.rs` runs the cases by the runtime without
Wasm and by the module in Wasmtime and holds every answer of every call
against each other (`tests/wasm.rs`), and writes the tape that `npm run
conformance` replays in two Durable Objects for each case.

A case reduces what it was told to a term without a Pid or a Reference,
which no line can name: `{'DOWN', true, true, Reason}` says that the
Reference is the monitor's and the Pid the partner's.
