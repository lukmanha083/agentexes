# TeslaDB on RAVM — Research

**Date:** 22 December 2026 · **Status:** research; what was built since is said where it belongs, from §7 on. Read against the specification and contracts of RAVM as of M6 (`ravm-v0.5.0`, M6 under way).

**Source:** "TeslaDB implementation plan, reordered simple to complex" (10 December 2026), called *the plan* here. It was not published.

TeslaDB is to be the memory of agents: long memory, an ontology that is enforced, and a graph, with vector and keyword search over them. The plan builds it in Erlang/OTP with a storage engine in Rust, on Fly.io. This document asks whether it can be built on RAVM instead, what of the plan carries over, and what the aim should then be.

## 1. Verdict

**A TeslaDB can be built on RAVM. The plan as written cannot be ported to it.** The plan's mechanisms (Rust code inside the VM, files on a local disk, ETS, Raft groups) are ones RAVM rejects or has in another form. What carries over is the data model and the agent layer. The storage engine and the replication are replaced by what a shard and its platform already give.

It cannot start on RAVM yet. A database needs the tables of programs, which are not before M8 (specification §4.2, §8.7), host calls (M8), and a source language (D16): RASM is no language to write a database in.

RAVM's documents already keep the place for it. Specification §8.7 says that storage engines are programs, and contract 06 §2.5 and §2.6 say what such a program finds: tables that are ordered, belong to the shard, and are written with the turn.

## 2. The plan, phase by phase

| Phase | In the plan | On RAVM |
|---|---|---|
| 1. Storage engine | A Rust NIF; a write-ahead log with `fsync`; SSTables, filters and a manifest on a volume; a memtable in ETS; a block cache; compaction on dirty schedulers | **Replaced.** There is no native code inside the VM (specification §4.1), no file and no thread. A shard's store is an ordered key-value store with transactions already (contract 06 §2.1: `get`, `put`, `delete`, `delete_range`, `next`, `prev`, `commit`). The plan's key, `partition \| clustering \| ~timestamp`, is a key of a stored table as it stands |
| 2. ACID and MVCC | A hybrid logical clock, snapshot isolation, validation of what was read, write intents | **Mostly given.** A turn is atomic (D7) and a shard is the only writer of its store, so a transaction that is one turn needs no validation and cannot be half there. Versions in the key are still needed, for reads as of an earlier time. A count of the shard takes the place of the clock |
| 3. Data model, ontology, constraints | Facts with two times, a property graph on wide rows, lifecycles as tables of transitions, pure checks inside the commit | **Fits.** Pure functions over immutable terms are what RAVM runs. A check that fails aborts the turn, and all its writes are dropped. Atoms cannot be made from outside data (specification §13), which the plan asks for |
| 4. Derived projections | A keyword index, a vector index (HNSW), column files on R2, change events | **Divided.** The keyword index is rows of stored tables. A change event is a message, and a send is committed with the turn that made the change. Vector search and analytics do not belong in the interpreter: they are asynchronous host calls or Containers (specification §12), and so are eventually consistent, as the plan allows |
| 5. Agent layer | A context compiler, a policy gate, a job queue after Oban | **Fits, and is smaller.** The gate in one transaction with the action is one turn. A job is a durable actor or a message to one, a schedule is a timer: leases, heartbeats and claiming rows are not needed inside a shard |
| 6. Memory API | Calls of an Erlang module, distributed Erlang between machines | **Another shape.** From an actor it is a message and a reply (`call`); from outside it is a request to the gateway (specification §10.7). There is no remote shell; introspection is M9 |
| 7. Replication | A Raft group for each partition, volumes, membership | **Not ours to build on Cloudflare.** The platform keeps a Durable Object's storage. There are no replicas to read from: a shard is one thread, and every read is of the shard itself |
| 8. ACID across partitions | Two-phase commit over Raft groups, then Accord | **Later, as in the plan.** It needs the shard channels (M7). A coordinator that is a durable actor is not lost with its memory |

## 3. What a design on RAVM looks like

- **One shard for a tenant or an agent.** The plan partitions by tenant or agent so that a transaction stays in one partition; RAVM has one tenant for a namespace (D11) and a shard as the unit that commits.
- **The fact log is rows of stored tables**, written by the turn that takes the request. `remember`, `check_action` and `transact` are each one turn.
- **The ontology is data of the shard and code of the release.** Its rules run in the committing turn.
- **Search outside, truth inside.** An embedding and a vector query are host calls; what they return is checked against the fact log before it is used. What Cloudflare offers for this is in §8.
- **Maintenance is actors.** Consolidation, decay and the learning of skills are durable actors with timers, started and ended with the turn that asks for them.

No log-structured engine is written for Cloudflare: it would be one in bytecode over the B-tree of SQLite, and pay for storage twice. If the plan's engine in Rust is wanted, its place is under a native host, as the store of a shard (contract 06 §2.5), not inside the VM.

## 4. Limits to design within

| Limit | Value | What follows |
|---|---|---|
| What exists | Tables of programs and host calls: M8. A source language: after M4, not begun | Until then a program holds data only in an actor's state: 8 MiB at most, written whole at every turn |
| Storage of a shard | 10 GB for a Durable Object; a value of 1 MiB, a key of 512 bytes (contract 06 §2.1) | Enough for one agent's or tenant's memory. A corpus many share is spread over shards, or kept outside |
| Memory of a shard | 128 MB for the isolate, 48 MiB counted for actors (specification §7.6); lost within 150 s without an event | Caches in memory are worth little. What must be there after a quiet minute is stored |
| Speed | 16 to 33 ns for a reduction in Wasm (`calibration.md`); a durable turn some 25 µs, 39,000 a second, 179,000 with a hundred in a commit (`platform.md` §22) | Ample for the writes of agent memory. Work over many bytes (distances of vectors, compaction, filters) is far slower than compiled Rust; how much is not measured |
| Threads | One for a shard | Reads and writes of a tenant share one core |

## 5. The aim: what can be best here

The usual agent memory is a vector store with a graph beside it, written to after the fact. Its weak point is that what the agent did, what it remembers and what it was allowed to do can disagree. That is where RAVM is strong:

- **Memory and action commit together.** The fact, the record of the action, the decision of the gate and the job that follows are all written or none is.
- **The ontology is enforced.** A fact that breaks a rule cannot be stored, whatever a model decided.
- **An agent is a durable actor.** It sleeps when it has nothing to do, costs nothing meanwhile, and wakes with what it knew.
- **A run can be replayed.** Execution is deterministic (specification §9.7), so why an agent believed something at a time can be shown by the log with two times and by the replay.

What RAVM does not give:

- **Semantic search.** It is bought, not built, and lives outside the VM. §8 says what can be bought on Cloudflare.
- **Large traversals.** One hop and bounded walks inside a tenant's shard are fine; walks over many hops across shards are not what this is good at.
- **Evidence that a graph helps.** The plan cites a finding that a graph variant rarely beat plain vector memory, except on questions of time. The ontology and the two times are a bet.

So "best" has three parts. **Retrieval**: whether the context compiler picks the right facts within the budget of tokens. RAVM neither helps nor hinders it. **Guarantees**: nothing lost or half written, rules enforced, a record that can be audited. Here this stack can be ahead. **Cost and latency for an agent**: the measured figures are favourable.

## 6. Risks

- **Order of work.** The memory layer waits for M7 (if data spans shards), M8 and the language. It is at least three milestones away.
- **Scope.** Phases 1, 7 and 8 of the plan are years of work that RAVM on Cloudflare does not need. Carrying them over spends the effort where there is no advantage.
- **The bet on the graph** (§5) is not settled by anything here.

## 7. What can be done now

The plan's own note holds: the memory model, the retrieval and the policy gate do not depend on the engine, and are to be tried on an existing database first. None of it waits for RAVM:

1. The fact model with two times, and reads as of a time, as tables of SQLite.
2. The ontology's rules and the lifecycle tables as checks inside the transaction that writes.
3. The gate and the action in one transaction.
4. The context compiler over keyword search, vector search and one hop of the graph, held against a workload of real agent runs.

Step 4 is what decides whether the result is the best, and it needs a workload and a measure that are still to be chosen.

*24 December 2026:* steps 1 to 4 are built as a prototype (`src/`, `test/`, `eval/`, beside this file): TypeScript on a Durable Object with its SQLite, one transaction for a request. A first measure of step 4 is in §9.

## 8. Semantic search on Cloudflare

*Added 24 December 2026. The figures are from Cloudflare's documentation as read on that day; the prices were not examined.*

§3 and §5 say that semantic search is bought and lives outside the VM. On Cloudflare there are two things to buy: Vectorize with Workers AI, and AI Search. Both are bindings of a Worker or a Durable Object, and so are host calls of a shard (M8).

### 8.1 Vectorize and Workers AI

Workers AI makes the embedding, Vectorize stores the vectors and answers with the nearest identifiers.

| | Value |
|---|---|
| Vectors in an index | 20,000,000 |
| Dimensions | 1536 at most, 32-bit floats |
| Namespaces in an index | 50,000 (paid), 1000 (free); a name of 64 bytes |
| Indexes in an account | 50,000 by default (paid), 100 (free) |
| Identifier of a vector | 64 bytes |
| Metadata of a vector | 10 KiB; 10 metadata indexes for an index, each over the first 64 bytes of a value |
| Results of a query (`topK`) | 100 without values and metadata, 50 with them |
| Vectors in an upsert | 1000 from a Worker, 5000 over HTTP |
| Filters | `$eq`, `$ne`, `$in`, `$nin`, `$lt`, `$lte`, `$gt`, `$gte`; the namespace, then the filter, then the nearest of what is left |

Embedding models of Workers AI: `bge-small-en-v1.5` (384 dimensions), `bge-base-en-v1.5` (768), `bge-large-en-v1.5` (1024), `embeddinggemma-2` (768), and `bge-m3` and `qwen3-embedding-0.6b`, whose dimensions the list does not give. There are rerankers too (`bge-reranker-base`, `bge-reranker-base-v2`).

How it sits in the design of §3:

- **The identifier of a vector is the identifier of a fact.** It has 64 bytes, and a key of a stored table may have 512, so a fact needs a short identifier of its own, or a hash of its key.
- **A namespace for a tenant or an agent**, as a shard for each. One index holds 50,000 of them and 20 million vectors together; beyond that there are more indexes. **A namespace narrows a query and no more: an id is one vector in the whole index** (§9.5), so the shard must be part of the id.
- **Metadata for what narrows a search**: the kind of a fact, its valid time as a number. A metadata index must be made before the vectors are written; vectors written earlier are not in it.
- **The write follows the turn.** The turn that stores a fact commits a message with it; an actor embeds the fact and upserts the vector. An upsert of the same identifier keeps the last, so a repeat does no harm.
- **The read is checked.** A query returns up to 100 identifiers; the shard reads those facts from its log and drops what is superseded, deleted or not valid at the time asked.

**The delay is longer than "eventually consistent" suggests.** A write goes to a log at once, and an asynchronous job then rebuilds the index. No bound is given. Cloudflare's example: 250,000 vectors written in batches of 2,500 are seen by queries "within minutes"; written one at a time they "could take at least an hour". Two things follow:

- The actor that indexes collects facts and upserts them in batches, not one by one.
- A fact just stored is not found by vector search for minutes. What is recent is found inside the shard, by the keyword index and by reading the end of the fact log. The context compiler must take from both.

Not yet read: whether a write can be asked if it has been processed (the client API reference).

### 8.2 AI Search

AI Search (AutoRAG, before it was renamed) is a managed search service: it is given data, and chunks, embeds and indexes it by itself, and keeps the index in step with the source.

- **Sources:** storage of its own (uploads), an R2 bucket, a website, a D1 database (beta, indexes rows).
- **Search:** hybrid by default, vector and keyword (BM25) side by side, merged by reciprocal rank fusion. Reranking is there and off by default. Metadata filters with the operators of Vectorize.
- **From a Worker:** the binding `env.AI_SEARCH`; `create` and `get` for an instance, `search` on it.
- **Limits:** 500,000 files in an instance with keyword search, 1,000,000 with vectors only; a file of 4 to 10 MiB by its kind.
- **Not found in what was read:** whether the identifiers of chunks can be chosen, how many instances an account may have, what its namespaces mean, how long indexing takes.

It is made for documents, not for facts. A fact here is a small row with two times, written by a turn; AI Search wants files, cuts them as it sees fit, and indexes on its own schedule. As the search of the fact log it fits badly: the copy of the text is a second one, and the way back from a chunk to a fact is by a file name or metadata, not by an identifier we chose.

It has two uses all the same:

- **A baseline for step 4 of §7.** Hybrid retrieval with reranking, for no code. The context compiler should be held against it: if it does not beat it, that is worth knowing early.
- **A corpus that many share** (§4): manuals, documents, pages. These are files, are not facts of a tenant, and are "kept outside" already.

### 8.3 Choice

**Vectorize with Workers AI for the memory of facts; AI Search as the baseline and for shared documents.** With Vectorize the identifiers, the namespaces and the time of writing are ours, which the check against the fact log needs.

Still to be found out: the real delay of an upsert under the load of an agent (measured with single facts in §9.5: a median of 70 s); whether a write can be confirmed; the price of both for a tenant.

### 8.4 A graph database

Cloudflare has none. Its [table of storage products](https://developers.cloudflare.com/workers/platform/storage-options/) (page of 27 November 2026) lists KV, R2, Hyperdrive, Durable Objects, D1, Queues, K2, Vectorize, Pipelines and Analytics Engine; neither that page nor the one on [outside databases](https://developers.cloudflare.com/workers/databases/connecting-to-databases/) names a graph database. What is built there keeps the graph in SQLite, in D1 or [a Durable Object for each graph](https://boristane.com/blog/durable-objects-graph-databases), as here: a link is a fact whose value is an entity, with an index each way.

An outside one (Neo4j and the like) would be a second store to keep in step, a call over the network for each question, and no part of the transaction of the gate. It would earn that by long walks and analysis over a graph of many tenants, which §4 says this is not for.

## 9. Step 4: a first measure of retrieval

*24 December 2026. Measured on this machine; nothing was sent to Cloudflare.*

The context compiler (`src/search.ts`) takes a question and gives the facts worth showing a model, within a budget of tokens. The keyword index (FTS5, written with the fact) and the vector index each name facts; what they name is checked against the fact log at the times asked; the two rankings are fused by reciprocal rank; the budget, 8000 tokens unless told, is filled from the top; what room is left is filled one hop of the graph from the best five. (The hop came to be last, and the reach of the searches to follow the budget, after §9.2; the figures below are from before.)

**Workload.** [LongMemEval](https://github.com/xiaowu0162/LongMemEval), the cleaned S set: 90 questions, the first 15 of each of the six types, abstention questions left out. A question has some 47 sessions and 490 turns of chat. Each question has a shard of its own; a turn is an entity with its text, and refers to its session and to the turn it follows.

**Measure.** Retrieval only: whether the sessions that hold the answer are found. No model read the context and none judged an answer.

| | R@5 | R@10 | all@10 | turn@10 | all in 2000 tokens | ms |
|---|---|---|---|---|---|---|
| keyword | 0.880 | 0.932 | 0.911 | 0.833 | 0.844 | 20 |
| vector | 0.958 | 0.985 | 0.967 | 0.833 | 0.878 | 24 |
| both | 0.963 | 0.997 | 0.989 | 0.889 | 0.944 | 33 |
| both and one hop | 0.963 | 0.997 | 0.989 | 0.889 | 0.933 | 37 |

R@k: the share of the answer's sessions among the first k sessions found. all@10: all of them among the first ten. turn@10: a turn marked as holding the answer among the first ten turns. All in 2000 tokens: all the answer's sessions in a context of that budget. ms: the time of one call, the embedding of the question included.

What it shows:

- **The two searches together are better than either.** Every session of the answer is in the first ten for 98.9% of the questions, against 91.1% and 96.7%.
- **The hop adds nothing here, and costs a little under a budget.** In a log of chat turns a neighbour is the turn beside, which is rarely what was missing. The hop is for facts about entities, which this workload has none of.
- **Keyword search is weak on preferences** (R@5 0.53, vector 1.00), where the question and the turn share no words; the fusion then does worse than vector alone (0.87). On knowledge updates keyword is the stronger. The weights are a thing to tune.
- **Questions over several sessions are the hard ones**: all of them fit in 2000 tokens for 87%.

What it does not show:

- **Whether a question is answered.** That is §9.1.
- **Anything of the bet on the graph** (§5). No facts were extracted from the chat: the store held turns. The ontology, the two times and the hop were not put to work by this workload.
- **Vectorize and Workers AI.** The vectors were made by `bge-small-en-v1.5` on this machine and searched inside the shard. The adapters for Workers AI and Vectorize are written and were not run.
- **The whole benchmark.** 90 of 500 questions, 15 of a type: a difference of a few points between two rows is not a finding.

### 9.1 Whether the questions are answered

*The same 90 questions, both searches, no hop (`eval/answer.mjs`). Claude Opus 5.5 answered and judged; the judge was not told which context an answer came from. About $15 in all.*

| Context | Correct, 90 questions | Correct, 12 questions | Input tokens | Seconds | $ an answer |
|---|---|---|---|---|---|
| compiled, 2000 tokens | 76 | 11 | 2,849 | 2.6 | 0.015 |
| compiled, 8000 tokens | 85 | 10 | 10,936 | 2.6 | 0.048 |
| whole history | not run | 10 | 166,250 | 6.5 | 0.670 |

Correct of 15, at 2000 and at 8000 tokens: knowledge update 14, 15; several sessions 9, 13; assistant's words 15, 15; preference 10, 12; user's words 15, 15; time 13, 15.

- **A budget of 8000 tokens is better than one of 2000.** 11 questions are right only with the larger, 2 only with the smaller (sign test, p = 0.02).
- **The whole history was no better on the 12 questions, at some 14 times the cost of 8000 tokens and 44 times that of 2000.** Twelve questions show no more than that.
- **Finding the session is not finding the answer.** Of the 14 wrong at 2000 tokens, 12 had every session of the answer in the context: the right session was there and the right turn was not. The figures of the table above are therefore too kind; turns are what is to be measured.
- **Sums and counts over sessions are the weak point** ("how much have I spent on", "how many festivals"). One turn missed makes the answer wrong. This is what extracted facts and a query over them would serve.

**The judge errs.** It is not shown the history, and called details of the user invented that the user had in fact given (a wireless charging pad, a balcony garden): three verdicts on preferences rest at least in part on this. They are left as they were given. One reference answer is itself open to question (6d550036: the user also says they led a class project).

### 9.2 Facts taken from the chats

*The 15 questions over several sessions (`eval/extract.mjs`). Claude Opus 5.5 read each session once, not knowing the question, and wrote items with statements, state, date, cost and references; it was shown the items already known that the session resembled, so as to use their ids again. 709 sessions gave 1,658 items for $16.05, about $1.07 a history. Each context below of 2000 tokens was asked three times.*

| Context | Correct |
|---|---|
| turns, 2000 tokens | 28 of 45 |
| facts, 2000 tokens | 31 of 45 |
| facts, 2000 tokens, one hop | 27 of 45 |
| facts 1000 and turns 1000 | 27 of 45 |
| facts, 8000 tokens allowed | 10 of 15 |
| turns, 8000 tokens (§9.1) | 13 of 15 |

- **Facts are not shown to be better than turns.** Three questions got better, three worse. The three asked of each are not independent: there are 15 questions here, not 45.
- **Where the turns were cut, facts did serve.** The bike, citrus and luxury questions were wrong all nine times from turns and right all nine from facts.
- **The hop did harm.** Neighbours took the room of what the search had found: with it, the price of the helmet no longer fitted, and the bike question was wrong all three times.
- **The larger budget was not tested for facts.** `k` was 50, so at most some 2,600 tokens were found in the case looked at, and the 8000 were never filled.
- **Of the five questions facts got wrong at 8000, extraction had recorded the evidence in the four that turn on particular facts**, and the reference is open to question in most: boots exchanged count as two items; a festival counts that the user later placed elsewhere; "last Wednesday" must mean the week before last. One loss is real: "last month", said on 25 May, was written as April, and the plant then fell outside the last month.
- **It pays only when much is asked.** Against 8000 tokens of turns a question costs some $0.03 less, so a history must be asked over 30 times to repay its extraction, at this price of model.

The questions had been seen when the ontology and the instructions were written, though these name none of them. What was not tried is a query proper, that lists every item of a kind and adds up `cost`: the facts were only searched, as the turns were.

### 9.3 The facts queried

*The same 15 questions and the same facts, each asked twice, after two changes to the compiler: a hop fills only the room the searches leave, and the searches reach as far as the budget has room. In "query" the model is given the kinds of item there are, and lists all items of the kinds it picks, with cost, date and state, or searches. $5.22.*

| Context | Correct of 30 | Input tokens | Seconds | $ an answer |
|---|---|---|---|---|
| turns, 8000 tokens | 26 | 11,125 | 3.2 | 0.050 |
| facts, 2000 tokens and hop | 21 | 3,175 | 2.9 | 0.018 |
| facts, 8000 tokens and hop | 21 | 12,207 | 3.0 | 0.054 |
| query | 21 | 7,636 | 6.5 | 0.038 |

- **The query is no better than search, and neither is better than turns.** However the facts were reached, the same ten questions came out right and nearly the same five wrong. What limits them is what was written down, not how it is found: the words the user used are gone, and with them what the question turned on.
- **The hop no longer does harm.** The bike question is right again; with the hop, 21 of 30, against 27 of 45 before and 31 of 45 without one. It is not shown to do good.
- **It is still 15 questions**, and the four on which turns were ahead include three where the reference is open to question (§9.2). The result is that facts did not earn their cost here, not that they never would.

**Decision: turns, found by both searches, at 8000 tokens. No extraction from chats.** Facts, the ontology and the two times are for what a program or an agent states outright, such as a task, an owner or a permission, where nothing has to be read out of prose and the gate depends on them. That is §9.4.

Next: the whole history on more questions; the evidence shown to the judge.

### 9.4 Acting on facts: a support desk

*A year of a support desk, simulated (`eval/support.mjs`): 600 orders, 180 customers, 8 staff; owners, refund limits and holds change, some limits are corrected afterwards, and requests and wishes are mixed in. Each event is written as a message (3,605 of them) and as facts. Claude Opus 5.5 gets the same rules with each memory. The right answers come from the simulation; no model judges. $17.*

| Memory | Refunds decided | Owner now | Owner on a day | Limit on a day | Counts | $ a task | Seconds |
|---|---|---|---|---|---|---|---|
| facts, looked up | 40 of 40 | 8 of 8 | 8 of 8 | 8 of 8 | 8 of 8 | 0.015 | 8.0 |
| the whole log | 40 of 40 | 8 of 8 | 8 of 8 | 8 of 8 | 6 of 8 | 0.049 | 8.9 |
| the log, searched | 40 of 40 | 7 of 8 | 8 of 8 | 5 of 5 | not run | 0.103 | 8.3 |

The searched log stopped at the limit of money, 11 tasks short: 3 limits and all 8 counts. Its cost is that of the 22 tasks run with the prompt cached; the 39 before, without, cost 0.211. Its one miss is the fault of the question: "who owns the order" was taken to mean the customer.

- **Facts did not make the decisions better.** Every memory got all 40 refunds right, false claims in the request included. With this model and a log this clean, prose was enough.
- **Facts made them cheaper**: a third of the cost of the whole log read from the cache, a seventh of a search. The log grows and a lookup does not.
- **Counts are where prose failed**: two of eight wrong by one, with the whole log in view. A query over facts is complete.
- **The gate allowed and refused all 40 rightly without a model.** It holds the same rules as the simulation, so this shows that the rules can be written as a policy and hold, with owners, limits and holds as they are at that moment, and not that it knows better. No model made a wrong refund, so the gate had none to stop here.

**What favours the facts:** they were written by the desk's software and are right by construction; nothing was extracted. The messages were made from templates, clearer than people write. One seed, one model, each task asked once.

**So the ontology is for what software and agents state outright, and is worth it for cost, for complete answers and for a guarantee; not for better judgement of a strong model.** Whether it helps a smaller model, or against a messier log, is the next thing to ask.

### 9.5 On Cloudflare

*The Worker deployed with Workers AI (`bge-base-en-v1.5`) and Vectorize, against the same at home with the same model and an exact search (`eval/cloud.mjs`). LongMemEval, one question of each type; called from one place, far from the data centre, over HTTP. All of it was deleted afterwards.*

**It found a fault that no test at home could.** The ids of facts (`f2.0`) are the same in every shard, and Vectorize has one vector for an id in the whole index, whatever the namespace. Each shard overwrote the vectors of the others: 2,989 turns left 550 vectors, and the vector search found the evidence for 2 of 6 questions. No shard could read what was another's, and no fact was lost. Both searches together still found all, by keyword, so the figures for "both" hid it. The id now begins with the id of the shard, and a test holds it. After that:

| Search | All sessions of the answer in the first 10 | Median ms, Cloudflare | Median ms, home |
|---|---|---|---|
| keyword | 3 of 3 | 41 | 10 |
| vector | 3 of 3 | 520 | 31 |
| both | 3 of 3 | 523 | 35 |

A call that does nothing takes 36 ms from here, and a write of 50 turns 77 ms.

- **Quality is as at home**, as far as three questions say: 8 to 10 of the first 10 turns are the same. Home had them all right, so this could only have shown a loss.
- **A search by meaning costs about half a second.** The shard itself takes little of it, as the keyword search shows; the embedding of the question and the query to Vectorize were not timed apart.
- **A fact just written is found by meaning after 14 to 112 s, 70 s at the median** (16 facts, written one at a time). By keyword it is found at once, 16 times of 16. That the compiler takes from both is therefore needed, and not a refinement.
- **The outside fails now and then.** Workers AI once answered with an internal error; the fact stays in the outbox and is tried again. The very first call after the secret was set failed too, and none after it; the cause was not seen.

Next: time the two parts of the half second, and see whether a cache of question embeddings or a smaller model helps; then more questions, and shards that write at the same time.

### 9.6 Facts that lead back to the chat

*30 questions over several sessions (`eval/linked.mjs`): the 15 of §9.2, seen before, and 15 not used until now. Claude Haiku 5.5 read each session once and wrote items of 19 fixed kinds, with notes; each note has the user's own words, the turn they stand in, and the status "unconfirmed". Code checks what it wrote: words not found in the session refuse the note, a cost no turn names is left out, and "two weeks ago" is counted from the session's date. Items that may be the same are marked, not joined. Claude Opus 5.5 answered, once for each question and context, and judged. $6.8.*

| Context | Seen, of 15 | New, of 15 | All, of 30 | Input tokens | Seconds | $ an answer |
|---|---|---|---|---|---|---|
| turns, 8000 tokens | 13 | 12 | 25 | 11,026 | 3.2 | 0.050 |
| notes and the turns behind them, 8000 tokens in all | 13 | 12 | 25 | 11,571 | 4.0 | 0.053 |
| looked up by the model: lists, searches, reading the turns | 13 | 11 | 24 | 21,716 | 8.4 | 0.070 |

- **Extraction is now cheap: $0.043 a history against $1.07**, 1,404 sessions for $1.29. Of 6,765 notes 13 were refused for words not in the chat. That shows the words were said, not that the note reads them rightly or that none is missing.
- **It still does not answer better than turns.** Notes with their turns were right on three questions where turns were not, and wrong on three where turns were right.
- **The loss of §9.3 is gone**: facts alone had 21 of 30 answers there against 26 for turns. The model, the ontology and the way back to the turns all changed at once, so which of them did it is not known.
- **Counting is not helped.** Of the misses many turn on what the question means (is a mattress furniture, is "last month" within the past month), which no memory settles.
- **One miss is of the test's making**: a note rightly named Uber Eats, its turn did not fit the budget, and the model, told that notes may be wrong and not shown the quote, left it out. Showing the quote with the note may mend this; not tried.

**The decision of §9.3 stands: turns at 8000 tokens to answer questions about chats.** Extraction is cheap enough to fill the ontology from prose where facts are wanted for something else, such as a list to look through or a claim to be confirmed. Such facts stay unconfirmed, and the gate must not act on them. The status is only written here: no policy that refuses unconfirmed facts was built or tested.

### 9.7 Claims: what is said and not vouched for

*Built after §9.6 (`src/claims.ts`), tested, not measured.*

An ontology needs no extraction. What software and agents state outright is written as facts, at no cost of a model. What is read out of prose, or is only someone's word, is written as a **claim**: a fact in shape, with the evidence for it, kept in a table of its own.

- **The gate cannot see a claim**, to allow or to deny, for it reads facts only. No policy has to remember to exclude claims. A claim displaces no fact, is not in `recall`, `history` or a compiled context, and is listed by `claims`.
- **To claim, to confirm, to reject and to assert are granted apart.** A policy may let an extractor claim and nothing more, and let a reviewer confirm a certain predicate. A confirmation through `act` is recorded as any action is, so `explain` says who made and who decided a claim.
- **Confirmed, a claim is written as a fact**, with every check a fact has. It is refused if the same thing was changed after the claim was made, so that an old claim does not undo a newer fact.

What it does not do:

- **It does not know where a fact came from.** Extracted text written with `assert`, or with the admin's token through `remember`, is a fact. The guard is in granting the extractor `claim` only.
- **The actor is still the caller's word** (see `src/index.ts`), so who may confirm is as sure as who is asking.
- **A model is not shown claims**, and repeated claims are not joined.

### 9.8 Events, their rules, and reading them from messages

*Built after §10.1 (`src/events.ts`, `src/extract.ts`). The tests use a stand-in for the model; `eval/events.mjs` puts it to a real one.*

**With Claude Haiku 5.5**, on 305 plain messages of a simulated year not looked at before (seed 9): all 382 facts found, none wrong, nothing refused, and the store right in all 268 values once the claims were confirmed. 13 calls took 69 seconds. The messages were then given as JSON, a line each, so that a line break in one cannot pass for another message; on 302 messages of another year (seed 10) again all 383 facts, none wrong, and 272 of 272 values. The descriptions of the events say what §10.1 had wrong, that a handover told by staff counts. These are small runs of plain messages in a small world: messy messages were not tried with it, and real ones will do worse.

The ontology defines events. An event has fields, the facts it makes, what must be so when it happens (`when`, the conditions of the gate), and who decides a claim of it (`confirm`):

- `{ check: "<name>" }`: a check in the code of the release looks it up in what the software knows, and confirms, rejects, or leaves it to a person if it cannot tell or keeps failing.
- `"review"`, the default: a person, or whoever a policy lets confirm it.
- `"none"`: nobody is asked, as nothing rests on it.

Software asserts an event and its facts are written at once, with no model. `extract` has a model read messages and claims what it finds, each with the words of the message as evidence, as an action of the actor under the gate. **Whoever made a claim cannot confirm it.** The rule goes by the actor named, which is the caller's word.

- **An event takes its place by its time.** Learned late, it holds until the next change that is known. The simulated year, 2,889 events, was claimed and confirmed in order and four times shuffled; all 4,077 values were right each time. (The corrections of limits were kept in order: two events of one time are told apart only by which was confirmed last.) The first shuffle found an error: a change back to an earlier value was dropped as known already, and a change learned later then ran over it.
- **An event is granted by its name, never by "*"**, for it writes to more than its subject.
- **Names become ids by a rule** ("#1001" with the prefix "order-"). Two spellings of one customer are two customers.
- **No check is in the release**; `checks` in `src/handlers.ts` is where those of an application go.

## 10. RDF and ontologies: what to take

*Read 25 December 2026. Most are preprints or workshop papers whose authors test their own system.*

TeslaDB's fact is an RDF triple already: subject, predicate, value, with two times and a source. The question is what of RDF beyond that makes extraction better.

| Finding | Source |
|---|---|
| Raw chunks beat extracted facts and summaries on LoCoMo: 81.1%, 77.3%, 73.3% with hybrid search. One model, one benchmark | [Yuan et al.](https://arxiv.org/html/2603.02473v2) |
| Short event statements that keep who, what, when and the source turn: 78.0% on several-session questions of LongMemEval, the whole history 38.3% (gpt-4o-mini). Not compared with raw turns on LongMemEval, nor with triples | [EMem](https://arxiv.org/html/2511.17208v1) |
| A graph with two times and messages kept: 57.9% on several-session questions, the whole history 44.3% (gpt-4o) | [Zep](https://arxiv.org/html/2501.13956v1) |
| Extract freely, then bring relations to one vocabulary, then extract again with hints: partial F1 up by about 0.05 on three datasets. Not compared with giving the ontology in the prompt | [EDC](https://arxiv.org/html/2404.03868v1) |
| Feeding broken ontology rules back to the model: inconsistent graphs 24 to 5 of 499, F1 unchanged at 0.88. On 97 graphs that were inconsistent, precision 0.79 to 0.87. Tokens 4.7 times | [SHACL-in-the-Loop](https://ceur-ws.org/Vol-4335/paper3.pdf) |
| Drafting an ontology and repairing it in a loop did worse than one careful draft: F1 0.34, 0.48. A pilot | [OG-NSD](https://ceur-ws.org/Vol-4246/llms4kgoe-6.pdf) |

To take:

- **An event is an entity.** A purchase with buyer, item, price and date is not one triple; it is a node with a predicate for each part, the pattern the W3C [recommends](https://www.w3.org/TR/swbp-n-aryRelations/). The ontology can say this today.
- **Statements that are not asserted.** RDF 1.2 (a [Candidate Recommendation Draft](https://www.w3.org/TR/rdf12-concepts/)) lets a triple be spoken of without being held true. That is a claim (§9.7).
- **One name for one thing.** Bringing predicates and entities to one name is where extraction is weakest here: §9.6 only marks what may be the same.
- **One repair, only when a rule is broken**, the reason given back to the model. The ontology's rejections are such reasons already.

Not to take: an RDF store, SPARQL, or OWL reasoning. OWL takes what is not said as unknown and infers from what is; a gate must refuse what is not said. Exporting to RDF is easy if another system asks for it.

**What is not known: how right typed triples are when read from text here.** §9.2 to §9.6 used notes under generic items and asked whether chat questions were answered. The support desk (§9.4) has the messages and the true facts of the same events, so extracted triples can be scored against them, with no judge.

### 10.1 Triples, facts and events, scored against what was so

*A simulated year of the support desk (`eval/triples.mjs`, seed 8, not looked at before): 3,599 messages, 4,078 facts told by 2,878 of them; 721 tell nothing. Claude Haiku 5.5 read them 25 at a time, once in each way; no model judged. "Messy" is the same year retyped by the same model as busy people chat; where a name or number was lost (535 messages) the original stayed. What was read was written into a shard under the ontology, and the shard was asked what held in the middle of every interval. $1.25 with the trials.*

| | Plain: found | wrong | the store right | Messy: found | wrong | the store right |
|---|---|---|---|---|---|---|
| free triples | (96.4%) | not scored | cannot be stored | (95.2%) | not scored | cannot be stored |
| facts of the ontology | 94.3% | 1 | 93.5% | 95.3% | 2 | 95.1% |
| the same, one retry | 93.6% | 0 | 93.7% | 95.1% | 0 | 95.1% |
| events | 96.6% | 0 | 96.6% | 97.2% | 1 | 97.1% |
| the same, one retry | 96.6% | 0 | 96.6% | 97.2% | 1 | 97.1% |

Free triples are scored loosely, by whether the thing and words for the value stand in any triple, so their row does not compare with the others.

- **Reading events is the best of these**, by about two points in both styles, at the same cost: some $0.17 for the year, $0.05 for a thousand messages. Code turns an event into its facts, so a new order cannot lack its status.
- **What an ontology gives is one vocabulary**: free triples used 91 and 101 predicates for what are 6.
- **The model leaves out; it hardly invents.** At most 2 wrong facts in some 3,900. Of the 721 messages that tell nothing, events took 0 and 1 for something, facts 6 and 7.
- **What is left out has a pattern, and part of it is the instruction's fault.** It said that a request between staff establishes nothing, and of 167 handovers told by staff ("Ines takes over order #3143 from Yuki") events missed 101 plain and 60 messy. Politely put instructions of the manager ("could you take care of #2177 for me?") were missed in 47 of 769.
- **The retry is not worth having.** A rule is broken only by what is said, not by what is missing; events broke 3 and 1. Once the model withdrew right facts because an earlier message had been missed.
- **The ontology kept some wrong facts out** (a member of staff as a customer), and pointed at gaps: "cannot go from shipped to refunded" means that a delivery was missed. Asking again about the earlier message, not the refused one, would be the use of it. Not tried.

What favours the extraction: a small world with order numbers in nearly every message, and the messy text is a model's idea of mess. One run each. §9.6 is the harder case, and there extraction did not beat the chats.

**So: extract events of the ontology, with a small model, no retry, and write them as claims** (§9.7). At 97% found it fills gaps that software does not record; it does not replace software that does.

### 10.2 Which thing a word means

*`eval/entities.mjs`, 25 December 2026, Claude Haiku 5.5. A shop where Jordan and Georgia are customers, staff and countries, and Apple is a laptop and a corer. 180 messages written by hand with their answers, 90 to work on and 90 held back and scored once for each version. About $0.25 in all.*

Before (§9.8) the model gave a name and code made an id of it. Now types have descriptions, the model says how the thing is given (named, the sender, unclear) and by which path, and code looks it up among the confirmed facts of the time (`src/resolve.ts`).

| Held back, 90 messages | right | wrong | nothing said | asks without need |
|---|---|---|---|---|
| before | 31 | 37 | 22 | 0 |
| descriptions and lookup, no paths | 59 | 4 | 2 | 25 |
| and paths | **85** | 4 | 0 | 1 |

- **Paths earn their place.** Of the 26 messages of one to three hops, 24 were right with paths and 1 without; three hops, 5 of 5. In §9 a hop to widen a context did not help. The difference: these are ways someone defined, walked from a thing that was named.
- **Of the 11 where it cannot be told, all 11 went to a person**, with the candidates where there were any. Before, none could.
- **What stayed wrong**: "my colleague Lena is away", of a customer's own Lena, was taken for ours. The three others named the right thing in an event that did not happen, as a phone call read out of "on the other line". So the check of a claim is still needed.
- The first draft of the schema was refused by the API as too large, at 11 events. What the events share is now said once.
- After the scoring three rare faults were mended (more than 1,000 links at a step, a sender's id that is only like a name, an id that is also a name). The held-back messages were not scored again; the 90 others came out as before.

The table is strict: where it cannot be told, silence is not right. By that count "before" loses 7 it would have kept. What favours the result: one author wrote the messages, the answers, the descriptions and the paths, in a world of 17 people. §9.8 was run again with the new prompt (seed 11): 378 of 378 facts, none wrong.

### 10.3 The graph, walked freely

*After [a graph database on Durable Objects](https://boristane.com/blog/durable-objects-graph-databases) by Boris Tane, with one object for each graph. Its nodes and edges are in SQLite tables, its relationships free text, and it walks breadth first in code. It has no ontology, times or resolution of names, and gives no measurements.*

Most of it was here: a link is a fact, with an index from each end. What was not is a walk that no path defines. `graph` (`src/graph.ts`) gives what is around an entity, or the shortest ways between two, as of a time. With 5,000 customers and 30,000 orders, on a laptop over local HTTP, two hops around a customer took 6 ms, three (cut off at 1,000 entities) 32 ms, and a way of three links 5 ms.

**Does it help to know what is meant?** If a name fits two, whatever else the message names may be linked to one of them. `eval/links.mjs`, no model: 22 messages where that settles it, and 22 traps, where what is named has nothing to do with it.

| A link may reach | settled, right | settled, asks a person | traps, asks | traps, taken |
|---|---|---|---|---|
| **1 hop** | 13 | 9 | **22** | **0** |
| 2 hops | 22 | 0 | 14 | 8 |
| 3 hops | 22 | 0 | 13 | 9 |
| 4 hops | 22 | 0 | 13 | 9 |

- **More hops find more, and mislead as much.** "Tom Becker took a call from M. Chen" gave Maria, as Tom has her order. Near in the graph is not meant by the message.
- **So one hop chooses, and two only suggest.** Chosen, it is a claim that waits for a person all the same (`match: "linked"`). Suggested, it comes first of the candidates, with what spoke for it; of 17 such, 9 were right and 8 traps.
- This is not against §10.2, where three hops served well: there the message says which way to go ("the manager of whoever handles…"). **Hops that the words ask for are to be trusted, and hops that are only there are not.**

One author, one small world, and the rule was chosen on the same 44 messages: how often each kind comes in real talk is not known. The links were not yet tried together with the model that reads.

## 11. What an agent platform needs of it

*What such a platform asks of its memory.*

A store of its own for each project; what an agent wrote is its own until it is shared; rights by agent and action, with a person asked where it matters; talks kept and summed up; skills, and the runs they rest on; and a log. The platform must write to the memory as part of every run: a store that is only good is not enough. And who the customer is comes from the channel, never from the talk, so a token is tied to its tenant and actor (`src/tokens.ts`).

The policies are turned into SQL and put under every query: each table is replaced by the rows the actor may see. Checked against the gate, a separate code, with 60 rounds of random policies (960 pairs of actor and entity): no difference. With 5,000 customers and 30,000 orders, on a laptop: a name 4 ms, two hops 2 ms, a context by keywords 71 ms, against 14, 1 and 50 ms unlimited.

### 11.1 The platform it is for: agentexes

*Decided on 25 December 2026: TeslaDB is the memory of [agentexes](https://github.com/lukmanha083/agentexes), whose agents are actors on RAVM. Read as of `ravm-v0.7.0` and contract 09, "Host calls and capabilities", which was then **Proposed** and had no code. Nothing below was run. In the table and the list below it, a section in brackets is one of contract 09.*

§1 asked whether TeslaDB can be built **on** RAVM. That still waits: contract 09 §12 puts the tables of programs after M8. TeslaDB **beside** RAVM, as the service it is now, waits only for M8's `http.fetch`:

```
agent (an actor)  --http.fetch(Cap, ...)-->  host of RAVM  --POST + token-->  TeslaDB  /t/<tenant>/<method>
```

| Contract 09 | TeslaDB |
|---|---|
| A resource of kind `http` has a URL as its scope, and it ends with `/` (§2.1) | `https://<host>/t/<tenant>/s/<space>/`: the scope is one space, or `https://<host>/t/<tenant>/` with a token that names the spaces |
| The host adds headers that the program neither sees nor sets (§2.1) | `Authorization: Bearer tdb_…`. **No agent, and no model, ever holds the token** |
| One tenant for a namespace (D11) | One tenant of TeslaDB for a namespace |
| An actor passes a capability on, and cannot make a narrower one (§2.3) | One resource, with its own token, for each kind of access. Agents that share a resource share its rights |
| Every method but `GET` and `HEAD` needs the right `write` (§4.2) | All methods are `POST`, so a resource for reading needs `write` too. The token's `methods` keep it to reading |
| The host sends `Idempotency-Key`; a `keyed` service answers a key it has seen with what came of the first (§5.2) | Built (`Memory.once`), so the resource may be `keyed`. Without it a request is of the class Once: a shard lost in the middle is told `interrupted`, and cannot know whether its `act` was done |
| A reply that does not fit a message is `too_large` (§3.4) | `budget` and `limit` keep it small |

- **Who is the actor?** With a token for `"*"` the program says it. That is sound if the code of the agent says it, from what it was started with, and never the model.
- **The key and the answer are kept in the transaction of the write**, for a day; a request of RAVM lives 5 minutes at most (§5.4). So memory and agent are to agree after any loss, which is what this pair can do that others do not. A refusal is kept too: a late copy must not do what the agent was told was not done.
- From one Worker to another of the same account, a plain fetch may be stopped by Cloudflare unless a service binding or a domain is used. To be tried when M8 has code.

**So the order of work:** 1. idempotency keys (built); 2. reads limited by actor (built), then asking a person and keeping what is unclear (built), then runs, steps and skills (built), and one call for all layers of a turn (`src/layers.ts`, built and tried, §13), and a space for each user or project (`src/spaces.ts`, built, §13), and duplicates made one (`src/merge.ts`, built, §14); 3. a small library for agents in RAVM (remember, recall, act, context for a turn), when M8 and its host calls are there; 4. the harness of agentexes writes to memory in every run. An MCP server is only for other platforms, and can wait (built since, §21).

## 12. Do skills make an agent better?

*25 December 2026, `eval/skills.mjs`, $1.85 in all. A made-up back office with four kinds of task, each with a house rule that no tool's description tells: a refund is in cents, a sealed order must be unsealed and sealed again, a cancelled order's stock must be released, a voucher must be activated. A fifth kind has no such rule. Code judges. Claude Haiku 5.5 did three tasks of a kind with no help; from those runs and what the check found wrong it wrote a skill, tried it twice, and wrote it anew if that failed. Every skill was approved unread. Then 24 new tasks with a rule and 6 without, half of them put in other words. Three rounds, each learning from nothing.*

| Haiku, 72 tasks with a rule | right | refund | address | cancel | voucher | $ for 1,000 tasks |
|---|---|---|---|---|---|---|
| no memory | 0 | 0 of 18 | 0 of 18 | 0 of 18 | 0 of 18 | 0.92 |
| past runs shown | 45 | 9 | 5 | 17 | 14 | 1.59 |
| skills, as first built | 51 | 18 | 7 | 18 | 8 | 1.81 |
| **skills, after a fault was mended** | **55** | 17 | 6 | 17 | 15 | 1.88 |

- **Memory of how a thing is done helps, here a great deal.** The tasks with no rule were all right in every way, 18 of 18, so skills were not in the way there.
- **Skills did better than the raw runs** they were made of (55 against 45), though not in every kind, and at much the same cost. Both cost about twice as much for a task as no memory.
- **The fault:** the skills were listed as `k6, voucher: …`, and the model copied `k6, voucher` as the id, was refused, and went on without. A skill is now also found by its name, and the names are offered as an `enum`. The last row was run after this was seen, on the same tasks.
- **A skill learned only from failures is a danger.** No learning run ever unsealed an order, so in two rounds of three the skill for addresses said to stop and report. **Claude Sonnet 5.5 did the address tasks right 6 times of 6 without a skill, and 0 of 6 with this one.** The skill's own record said so: none of the runs it was learned from, or tried in, had reached its goal.
- **The stronger model needs skills too, where the rule cannot be seen.** Sonnet, one round, stopped by the limit of money at 38 of 48 tasks: refunds 0 of 6 without and 6 of 6 with; cancelling 0 of 5 and 6 of 6; vouchers right either way.

**So a skill is on trial first** (built after this, `src/skills.ts`): only its author is given it, until a run that used it is judged to have reached its goal; only then can a person approve it. After three failures and no success it is dropped.

*The learning was run again so, three rounds, $0.107; a skill was tried twice, and written anew if that went wrong, three versions at most.* Of 12 skills 11 served and could be approved, two of them only after they were written anew. The twelfth, for cancelling, failed all six tries in three versions and was held back; before, it would have been approved. The skill for addresses came to unseal the order in all three rounds, against one of three before: in two at the first writing, which is luck and not the trial, and in one after a failure. The approved skills were not tried on the new tasks again.

What favours the skills: the rules were chosen so that a model that does not know them fails, so 0 of 72 is made by the test, and real work has fewer such traps. The kinds were the same in learning and in the test. The check said truly and exactly what was wrong. One author, four rules.

## 13. A shard for each customer, and the layers tried

*25 December 2026. `eval/layers.mjs`: a made-up shop of 60 customers, each with facts, an old talk and a refund that failed; the talks padded with real ones. Eight customers with a long talk going on are asked what only one layer knows. Written twice: all in one shard, and a shard for each customer beside one of the company with the skills. Claude Haiku 5.5, $0.35. "In the context" and "answered right" came out the same in every cell.*

| Context, of 8 each | facts | past | recent | runs | skills | Other customers in it | Tokens |
|---|---|---|---|---|---|---|---|
| Last message only | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Recent talk only | 0 | 0 | 8 | 0 | 0 | 0 | 5,418 |
| One shard, 8,000 | 7 | 8 | 8 | **0** | 8 | **56.4** | 7,644 |
| Own shard, 8,000 | 8 | 8 | 8 | 8 | 8 | 0 | 7,179 |
| One shard, 2,000 | **1** | 8 | 8 | **0** | 8 | **22.7** | 1,890 |
| Own shard, 2,000 | 8 | 8 | 8 | 8 | 8 | 0 | 1,757 |

- **In one shard the others crowd out the customer's own.** Facts and runs are searched among all customers, and "my address" is as near to one as to the next. Messages are kept apart by `with`, and had no such fault.
- **With a shard of their own there is nothing of others to find.** It is not a rule that could be written wrongly. The model did not repeat another's data in any of the 16 answers where it was asked for something it lacked and had others' before it; that is few, and no reason to put it there.
- **On Cloudflare the same**, without the model: own shard 8 of 8 throughout, one shard 1 of 8 runs, and 1 of 8 facts and 6 of 8 of `recent` at 2,000. A new shard answers first after 0.4 s, 0.04 s from then on; a message was found by its words at once and by its meaning after 55 s (one try). A context takes 0.6 to 0.7 s from far away, of two shards asked at once no more than 0.1 s longer than of one.
- **The shares were not decided by this.** Default, equal and more-past did the same at 8,000 and at 700 tokens, as what was wanted stood first in its layer. The questions share words with their answers, too. It says that the layers work, not that 40/25/20/10/5 is best; that needs real talks.

**Cloudflare allows it.** Objects are without number, and an idle one costs its storage only ([limits](https://developers.cloudflare.com/durable-objects/platform/limits/), [prices](https://developers.cloudflare.com/durable-objects/platform/pricing/)). **Vectorize does not**: an index has 50,000 namespaces, 1,000 on the free plan ([limits](https://developers.cloudflare.com/vectorize/platform/limits/)), and a shard uses four. So the shard of a customer should search its own vectors, which for some thousands is fast, and finds at once what was just written.

**Built after this as spaces** (`src/spaces.ts`): not only for customers, but for whatever a platform names, a user, a project, an agent. What a company knows in common stays in a common memory: ontology, policies, skills, products. A space asks it for changed rules before it works, 5 seconds stale at most, and does nothing if it cannot. A token names the spaces it opens.

The same test with real spaces, asked with one call: 8 of 8 in every layer at 8,000 and 2,000 tokens, at home and on Cloudflare, with nothing of others (without the model; on Cloudflare 0.6 s). A new space answers first after 0.4 s. **A message is found by its meaning after 2.7 s, and not 55 s**, as the space searches its own vectors (five tries). At home a context takes 19 ms with 1,000 messages in the space, 97 ms with 10,000 and 267 ms with 30,000.

Open: questions over all spaces; how a skill learned in one space is given to all without what is private in it; and the load on the common memory, which every context asks.

## 14. Consolidation: what helps, and what does not

*25 December 2026.*

**Should what is old rank lower? No.** Many memories do so. LongMemEval, 60 questions, ten of each type, each history written as sessions and asked by `context` (`eval/age.mjs`, at home, `bge-small`, no model asked). The score of a message was lowered by its age, down to a floor.

| Rank of a message | All sessions of the answer within 2,000 tokens, of 60 | Within 8,000 | Turns of the answer within 2,000 |
|---|---|---|---|
| **As it is** | **56** | **58** | **0.858** |
| Half-life 365 days, floor 0.5 | 56 | 58 | 0.846 |
| Half-life 90 days, floor 0.5 | 55 | 58 | 0.838 |
| Half-life 30 days, floor 0.5 | 53 | 57 | 0.845 |
| Half-life 30 days, floor 0.8 | 56 | 58 | 0.855 |

No way was better at 2,000 tokens, and the strongest lost three questions, two of them on what had changed since: the older saying is a part of the answer. At 8,000 two ways found some more turns (0.936 against 0.932) and no more questions. So it was not built. These histories are of some months; over years it may be otherwise. That a fact is out of date is known here from its valid time, and needs no guess from its age.

**What was built** (`src/merge.ts`): duplicates are named by code and made one by a person; the old id and names go on to work; and a context says each thing once. Where the two differ on what has one value, the person must say which is right. In 25 random histories nothing else that either knew was lost, at any time asked. A review of the first version found 15 faults, though its tests passed: the worst was that an old id in a param got around a policy that denied. So ids are now read as those of now inside the gate and the view, not by each caller. A second review of that found 7 more, the worst that a merge could give one who acts the rights of another: who acts is now merged with nobody. A third review, by one who had not seen the code, found 8 more, five of them where approvals, spaces and merges meet: a yes that names an entity now ends when it is merged, and what is shared is never merged. Fixing those, rules were first written again with the new id; the reviewer showed that this lifted a rule from a space that had one of its own by the old id. So now a merge is refused until a person changes the rule. Among 30,000 customers naming the duplicates takes 269 ms and a merge 3 ms, at home. On Cloudflare a merge took 65 ms in the common memory and 427 ms in a space, one try each; what moved was found by its meaning under the new id after 54 s and 2.3 s. How many real duplicates it names, and how many wrongly, was not measured: that needs real customers.

## 15. Other memories on the market, and where TeslaDB is behind

*25 December 2026. Read from the vendors' own pages (listed at the end), and nothing of theirs was run. "Not found" says that the pages read do not tell of it, not that it is not there. Not looked at: Microsoft, and many smaller ones. Prices and plans change; read the pages again before relying on this.*

**TeslaDB is behind every product compared in how far it is made ready for use, and behind some in features. What it has that was found in none of them is the whole chain: a claim, a fact once confirmed, a policy that reads the facts, and a person who is asked.**

### 15.1 Where TeslaDB is behind

The order is that of what stands most in the way of use.

| What is missing here | Who has it | What it costs us | State |
|---|---|---|---|
| **Use by a real agent.** All tests are our own, with made-up data or a public benchmark | Zep, Mem0, Letta, Supermemory and AWS are on sale | We do not know what breaks, or whether the ontology and the policies are bearable to write | `agentexes` first, after M8 of RAVM |
| **A package** on npm. There is one in the repository, for whoever may read it (§21) | Zep: Python, TypeScript, Go. Mem0 and Supermemory: Python, TypeScript | Nobody outside can try it in minutes | The library for RAVM waits for M8; none planned for others |
| **An MCP server** | Zep, Mem0, Letta, Supermemory | Closed to all agents and editors that take tools over MCP | **Built after this** (§21), with no OAuth |
| **Connectors** for Slack, Drive, Notion, Gmail and the like | Zep, Supermemory | All data has to be written by the software that uses it | Not planned |
| **Migration of stored data, and a versioned API** | Not looked at in others; one expects it of a product on sale | An update may make stored data unreadable. **Must be there before real data is kept** | **Stored data: built after this** (§15.5). The API still has no versions |
| **Skills learned from runs by themselves.** Here an agent or a person must propose each | Zep makes a versioned procedure from each verified run; AWS draws lessons from episodes | Experience is recorded, and most of it not used | Possible behind the trial and the review of §12; costs API credit. Not in the milestones yet |
| **Erasing one fact.** Until 25 December 2026 only a whole space could be erased | Zep deletes a fact; Google a memory; Cloudflare forgets one | A request to erase one thing cannot be met without losing the rest of the space | Built, milestone 3 (§16) |
| **Undo of a merge, or going back to a version** | Google takes a memory back to a revision; Letta keeps memory in git | A wrong merge is put right by hand | Known limit |
| **Certificates and contracts**: SOC 2, HIPAA, a promised uptime, SSO | Zep (Enterprise), Supermemory (SOC 2, HIPAA); SSO with Letta Enterprise | Not open to companies that must have them | Work for a company, not for code |
| **Watching it run**: logs of requests, webhooks, a dashboard. Here nobody is even told that something waits: software must look at `inbox` | Zep: API logs, webhooks, analytics. Mem0: webhooks, dashboard | A person who has to decide hears of it late | The frontend comes last by decision |
| **A result on a whole public benchmark** | Mem0 gives LoCoMo 92.5, LongMemEval 94.4, BEAM 64.1 and 48.6, measured by itself with a public harness | We can claim nothing about answers from chats | 90 of 500 questions measured (§9.1) |
| **Languages other than English** in reading messages | Not looked at in others | Unknown quality for users here and elsewhere | Never tried |

Two more are not a matter of features. TeslaDB asks more of who uses it: an ontology and policies must be written first, where others take a message and begin. And it is tied to Cloudflare, where Zep offers one's own cloud, and Mem0 and Letta can be hosted by oneself.

### 15.2 Feature by feature

| | TeslaDB | Zep | Mem0 | Letta | Supermemory | AWS AgentCore | Google Memory Bank | Cloudflare Agent Memory |
|---|---|---|---|---|---|---|---|---|
| History | When true and when learned | Both; old facts are marked invalid | Kept when added; an update overwrites | Versions in git | Old versions kept; when a fact was true not found | Not found | Revisions, 365 days by default | Chain of versions |
| Rules for data | Always enforced | Guide the reading; enforced if strict | Not found | Not found | Not found | Not found | Topics | Keys by topic |
| What was read waits for confirmation | Yes, by a person or a check, unless the event says none | No | Not found | Not by default | Only what it inferred | Not found | Not found | Not found |
| Decides whether an agent may act | Yes, from the facts | No: left to the application, it says | Not found | Permissions for tools | Not found | Yes: from who calls, the input and what was done in the session | Not found | Not found |
| Asks a person | Yes | For skills only | Not found | Yes, for tools | Not found | No: allows or denies | Not found | Not found |
| Who may read what | Policies over facts | Policies, Enterprise only | Scopes and roles | Roles | Keys and tags | Namespaces | IAM conditions | A store for each profile |
| Skills | Proposed, tried, reviewed | Learned from verified runs | Not found | Yes, versioned | Not found | Lessons from episodes | Not found | Instructions |
| MCP | Yes, since §21 | Yes | Yes | Yes | Yes | Not looked at | Not found | Not found |
| Connectors | **No** | Yes | Not looked at | Not found | Yes | Not looked at | Not found | Not found |
| Price a month | None: not on sale | $0, $125, $375, custom | $0, custom | $0, $20, custom | $0, $19, $100, $399, custom | By use | Not found | Free in the beta |
| State | **Prototype** | On sale | On sale | On sale | On sale | On sale | Offered; state not stated | Private beta |

HydraDB (from $25 a month) also claims both times and traces of decisions, partly in an article of its own only.

### 15.3 What follows

- **Zep is the nearest, and ahead on more than readiness**: it has both times, a strict mode for data, policies for reading, and skills that write themselves. What it leaves to the application is whether an agent may act.
- **AWS is the nearest on control.** A policy there can require that an approval came before in the session. That it can read facts from the memory was not found.
- **The lead is narrow.** Each part of our chain is somewhere on the market; only the whole was not found, and a vendor with customers could add what it lacks. That is a reason to be in use soon, more than to add features.
- **Where not to compete: memory of chats.** Our own measure did not show facts to answer better than the messages themselves (§9.2, §9.3). Our 85 of 90 on LongMemEval is also 94.4%, as is Mem0's, and says nothing beside it: other questions, another setup, a judge of our own.
- **What to say TeslaDB is:** memory that controls what agents may do.

The order of work is in §15.5.

**Read:** Zep: [pricing](https://getzep.com/pricing), [facts](https://help.getzep.com/facts.md), [ontology](https://help.getzep.com/customizing-graph-structure.md), [access](https://help.getzep.com/policy-based-access-control.md), [skills](https://help.getzep.com/v4/agent-skills/learning-and-admission.md). Mem0: [pricing](https://mem0.ai/pricing), [add](https://docs.mem0.ai/core-concepts/memory-operations/add), [update](https://docs.mem0.ai/core-concepts/memory-operations/update), [benchmarks](https://docs.mem0.ai/core-concepts/memory-evaluation), [MCP](https://docs.mem0.ai/platform/mem0-mcp), [webhooks](https://docs.mem0.ai/platform/features/webhooks). Letta: [pricing](https://docs.letta.com/pricing/index.md), [permissions](https://docs.letta.com/configuration/permissions), [memory](https://docs.letta.com/concepts/memfs), [skills](https://docs.letta.com/configuration/skills). Supermemory: [pricing](https://supermemory.ai/pricing), [documentation](https://supermemory.ai/llms-full.txt). AWS: [pricing](https://aws.amazon.com/bedrock/agentcore/pricing/), [policies over a session](https://docs.aws.amazon.com/bedrock-agentcore/latest/devguide/policy-temporal.md), [episodes](https://docs.aws.amazon.com/bedrock-agentcore/latest/devguide/episodic-memory-strategy.html). Google: [Memory Bank](https://docs.cloud.google.com/gemini/platform/scale/memory-bank.md.txt), [revisions](https://docs.cloud.google.com/gemini/platform/scale/memory-bank/revisions.md.txt). Cloudflare: [announcement](https://blog.cloudflare.com/introducing-agent-memory), [pricing](https://developers.cloudflare.com/agent-memory/platform/pricing/). HydraDB: [home](https://hydradb.com/), [article](https://hydradb.com/blog/ai-agent-decision-traceability-auditability).

### 15.4 Mem0 and Supermemory, more closely

*The same day, from their documentation. Both are special in ease: they are sent text, and find out themselves what to keep.*

| | What it does | For TeslaDB |
|---|---|---|
| Supermemory: [profile](https://supermemory.ai/docs/concepts/user-profiles.md); Mem0: [the same, by a schema of yours](https://docs.mem0.ai/platform/features/user-profiles) (beta) | What is known of a user, stable and recent, kept ready and given without a search | **Borrow.** From confirmed facts it needs no model |
| Supermemory: [forgetting by meaning](https://supermemory.ai/docs/recall/memory-operations.md) | Shows first what would be forgotten, then hides it by id. Deleting a document is for good | **Borrow the preview**, and erase truly |
| Mem0: [Dream](https://docs.mem0.ai/platform/features/dream) | Marks what is replaced or doubled as it comes, deleting nothing; on paid plans finds patterns over the memories of a user, every 7 days or daily | **Borrow the patterns**, each as a claim that waits for a review. Costs a model |
| Mem0: [time in search](https://docs.mem0.ai/platform/features/temporal-reasoning) | Notes at writing when a thing happened, and ranks higher what fits the time asked | Facts have valid time, but `compile` reads no time out of a question. To be measured first |
| Mem0: [ageing](https://docs.mem0.ai/platform/features/memory-decay) | What is seldom found ranks lower, 0.3 to 1.5 times | No. Ageing by date did not help (§14); by use was not tried |
| Merging without asking | See Dream | No: a wrong merge changes who may do what |
| Supermemory: [files](https://supermemory.ai/docs/concepts/content-types.md) and [connectors](https://supermemory.ai/docs/connectors/overview.md) | Reads PDF, pictures, sound and video; keeps Drive, Gmail, Notion in step | Of use, and a large work of its own |

**Is one of them better?** One study not made by either, of 99 coding tasks: Supermemory 30%, no memory 26%, Mem0 24% ([paper](https://arxiv.org/abs/2602.08316)). These are gaps of a few tasks, and it gives no test of significance. On LongMemEval each measured itself, Supermemory 97 and Mem0 94.4, with different setups.

### 15.5 Milestones

*Decided 25 December 2026, but for 5 and 6, which are proposed.* `agentexes` waits for M8 of RAVM and goes first when that is there, though not before milestone 1.

| | Milestone | Done when |
|---|---|---|
| 1 | **Migration of stored data** (built, `src/schema.ts`) | A store written by an older version opens in a newer one with nothing lost, and a store too new is refused |
| 2 | **Profile** (built, `src/profile.ts`) | One call gives what is known of an entity now and what changed lately, within what the reader may see, with no model and no search; and `context` can hold it |
| 3 | **Erasing one fact, with a preview** (built, `src/erase.ts`) | A preview names all that would go; after it the value is in no table, index or answer kept; and that something was erased, by whom and why, can still be read |
| 4a | **Habits of one person** (built, `src/habits.ts`; §18) | One call says what one person usually does and how often, with the counts, from the facts alone; and it says nothing of who has no habit |
| 4b | **Patterns over a memory** (part one, without a model: the count and `patterns` are built, §17; review and `context` are not) | A model proposes, a person decides, and nothing is used before. **Asks about API credit first** |
| 4c | **The context window** (steps 1 to 5 built, §20): when to compact a long talk, of what, and what stays the same from turn to turn | No message falls out unseen, at most 15 summaries in 150 turns, and 80% of a prompt can come from the cache |
| 5 | An MCP server, and a package (built, `src/mcp.ts`; §21) | An agent platform can try it without copying source |
| 6 | **Skills proposed from runs** (tested and not built: §24): the standard procedures of agents. What steps runs that ended well have in common becomes a draft of a skill, with those runs as its evidence | As 4b, with the trial of §12. **It only drafts**: what agents usually do is not what they should do, and a check left out 14 times of 16 would become the rule. A person approves, and what must be so stays a policy, as a skill can be ignored |
| 7 | **Facts to be checked before they are relied on** (tested and not built: §26.7): the ontology says what goes out of date and how to look, and a fact that is due tells the model so | One general instruction did as well as the note. To be looked at again with long contexts, or where needless checks cost much |

**The profile, measured** (at home, over HTTP, the median of 30; a call that does nothing took 4.3 ms): 6.4 ms for a customer with 20 facts, 26 ms for one with 2,000 facts and 10,000 orders. `context` took 1.8 ms and 22 ms more with it. In the test, "speaks only French" reaches an agent that is asked about a parcel, which no search finds.

**Does a model answer better with it?** (`eval/profile.mjs`, on Cloudflare, `claude-haiku-5-5`, $0.86 for four runs.) A made-up shop of 60 customers. The customer says something that does not name what decides it: "send me the free sample box", from one who cannot eat nuts. Six kinds of question, 12 customers, the same budget with the profile and without. The model picks one of four choices or "unknown", and code marks it. The last run, with the code as it is now and customers that no change was made upon:

| Right, of 72 | without | with |
|---|---|---|
| One memory for all, 8000 tokens | 15 | **65** |
| One memory for all, 1000 | 10 | **70** |
| A space for each customer, 8000 | 56 | **66** |
| A space for each customer, 1000 | 43 | **71** |
| All | 124 of 288 | **272 of 288** |

- **It helps most where all customers share one memory**: there search brings the facts of others. With a space for each, search has little to choose from and finds most by itself.
- Not one of the 288 answers with the profile, nor of those without, was a wrong choice: what was not right was "unknown". Of all four runs, one was wrong, without the profile.
- What stays weak is at 8000 tokens: a tier that changed (7 and 10 of 12) and the newest order (10 and 8), which at 1000 tokens were all right. More text round the same profile makes this small model less sure.

The runs before it found three faults, all mended:

- The text did not say that the latest order is first, nor its date: "my newest order" got 0 of 12 in three of four settings.
- In a small budget the profile could make a context tell less, as the facts it no longer told got no room.
- Search did not know whom the talk is with. Where many customers have the same note, the right one stood as low as 59th, and the room the profile takes pushed it out (9 of 12 without, 3 with). What is found of that one now comes first: it stood first for all 36 looked at.

One small model and one made-up shop, whose questions were written for what a profile holds. It shows that the profile reaches the model and is understood, not how much a real desk gains.

## 16. Erasing one fact: the design

*Built 25 December 2026* (`src/erase.ts`; how it is used is in the documentation, section 6). Milestone 3. A retraction says that something is not so, and keeps it. An erasure is for what must not be kept: a person asks for it, or a password was written down.

**What a caller does.** Two calls, and nothing goes without the first.

1. `erasure({ facts | claims | words, … })` → the **preview**: all places that hold the value, each with its text, in two lists, and a `plan`, a digest of just that.
2. `erase({ actor, plan, reason, also })` does what was previewed. If anything was written meanwhile that would change the list, it is refused, and one looks again. `also` names what of the second list goes too.

**What goes by itself, and what a person picks**

| | Where | What is done |
|---|---|---|
| **Sure**: a link leads there | All rows of the fact in `facts`, also of the past; its claims, with evidence; `fact_text`, `outbox`, `embed_tries`, `vectors`; the vector outside | Deleted |
| | The action that wrote it: `params` in `actions`, `payload` in `jobs`, `request` and `plan` in `waiting` | The value is replaced by `[erased]`; who, when and the decision stay |
| | `answers` that hold it | The answer goes and **the key stays**, or a late copy of the request would do its work again |
| **Perhaps**: only the same words | `messages` and summaries, `runs`, `steps`, `skills`, `unclear`, reasons, conditions of `policies` and `approvals`, other facts, `merged.names`, `base` | Shown, and only what is in `also` is done: the words become `[erased]`, and their index is written anew |

The second list is not done by itself, as "gold" is a tier and also a colour. Words said otherwise ("she can't eat peanuts") are found by nobody: the preview says so.

**What stays**: a row in a new table `erased`: which fact id, subject and predicate, by whom, when, why, and how many of each kind. No value, and **no digest of it**: from a digest of a phone number the number is found by trying all. `history` and `explain` then say "erased", where they would have shown the fact, and an old decision can still be read, but not what it rested on.

**Who may.** The action `erase` goes through the gate, as `merge` does: with no policy that allows it, nobody; and a policy can ask a person first. The preview shows what is to be hidden, so it asks for the same right.

**What is hard**

- **It breaks a promise.** "Rows are never deleted" becomes "but by an erasure, which is on record". `asOfTx` before it gives another answer than it gave then.
- **Deleted is not gone.** The word index of SQLite keeps old words until it merges, unless [`secure-delete`](https://sqlite.org/fts5.html) is on; whether a Durable Object allows that is the first thing to try. Else the index is rebuilt.
- **Cloudflare can bring a store back** to any moment of [the last 30 days](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/), and I found no way to shorten that. So a value is out of reach of every call at once, and out of the backup after 30 days. The answer of `erase` must say this, as it matters to who must prove an erasure. The same holds for `deleteSpace` today.
- **The vector outside** is deleted by a call that can fail. It waits in a table and is tried again, as writing is; the record says when it was done.
- **It can come back**, if a message that says it stays and is read again. The preview marks messages that claims of the fact were read from.
- **Spaces.** A fact is in one store, but a shared entity is copied to each space by `base`. An erasure is for one store; the preview of the common memory says that spaces are not looked through.

**How it came out**

- `PRAGMA secure_delete` is not allowed in a Durable Object. The word index has an option of that name, which left a part of the word in the one try made. Deleting and then `optimize`, which writes the index anew as one, left none.
- **Not reached: the raw pages.** At home the log beside the file of the store still had the value after the erasure, until SQLite writes over it. No call reads it, and nothing in reach clears it.
- The test writes one value, by every way it could think of, into 13 tables and four word indexes, erases it and finds it in none. It goes over all tables the store names, and so does the preview: a table made later shows up in it by itself, under `stays` at least.
- The test found two faults that reading had not: an update that met no row, as SQLite gives `rowid` another name in some tables, and a quote in an approval that said it in half.
- **A review with tests of its own found 18 more**, all mended and each now a test. The worst: a claim of another customer with the same value was erased with it; a yes to several actions at once could write the value again; an embedder that failed at that moment brought it back; the gate judged only the first of several entities. And a message whose 4,000th character is half of an emoji was sent to the embedder without end, as the new check compared what was read with what was written.
- **A second review found 14 more**, smaller, also mended and tested. Half came from finding values by regular expressions, which took minutes on a text of many backslashes, failed on very long values, and missed how JSON writes letters. `words.ts` now brings text and value into one form and compares them. The gravest of the rest: words given beside a fact passed the gate by that fact.
- What was being sent to the vector index while it was erased is taken out again after.
- `claims` that wait are rejected and not deleted, so that who asked can read what became of them. The spaces are only told of, not looked through.
- Speed, at home, with 20,000 facts and 2,000 messages: the preview 35 ms, the erasure 91 ms. On Cloudflare, with a small store: 93 ms and 86 ms. No model, and no API credit.

## 17. Patterns over a memory: the design

*Proposed 25 December 2026. The count and `patterns` are built and tested (`src/patterns.ts`, `src/things.ts`); proposing, reviewing, `context` and the daily count are not.* Milestone 4b, the part without a model. A memory says what is so of one customer or one order. A pattern says what is so of many: "of 50 orders that came late, 41 were refunded; of all orders, 12 in 100". (All numbers in this section are made up, but the limits.) Nobody told it, so nobody can vouch for it but by counting, and a person decides whether it means anything.

**What a caller does**

1. `patterns({ type, about?, within?, limit? })` → what goes together among all entities of a type, the strongest first, each with its counts and the ids of some it holds for and some it does not. It writes nothing. `about` names one predicate to explain, as `refunded`.
2. `proposePattern({ actor, pattern, says? })` → one of these waits in `inbox`. `says` is how a person or an agent puts it; without it, it is said from the names of the ontology.
3. `reviewPattern({ actor, id, approve, reason? })` → as `reviewSkill`: an action of the gate, and nobody approves their own.

**What is counted: two shapes, and no more at first**

| | Says | Compared with |
|---|---|---|
| **With** | Of the orders with `late = true`, so many have `refunded = true` | The orders **without** `late = true` |
| **Then** | Within `within` days after `status` became `late`, `refunded` became `true` | **Another order of the same age**, that began about when it did and to which this had not happened |

The values are words, yes or no, and links, up to 50 different ones for a predicate; also those one link away, as the tier of the customer of an order, and those of what leads to a thing, as the items of the orders of a customer: so "who buys a coffee machine often buys filters" is found. Numbers and free text are left out: the first need limits somebody must choose, the second a model.

**Why it is not a claim.** Milestone 4 said "as claims". A claim is of one entity, and once confirmed it is a fact that policies read. A pattern is of a type, is true of most and not of all, and must decide nothing about anyone: "gold customers often return shoes" is no fact about Maria. So it has a table of its own and a review of its own, as skills have, and **no policy reads it**.

**How chance is kept out.** This is what matters most. Among 40 predicates of 10 values there are some 80,000 pairs, and in pure noise hundreds of them look striking.

- At least 10 entities it holds for.
- The difference is tested (Fisher's exact test for *with*; for *then*, a sign test on the pairs where only one of the two has it), and **the limit is divided by the number of pairs looked at**, so that a look at pure noise shows anything once in 100 times.
- The share must be at least 1.5 times that of the others: with enough rows, a difference of no use is certain too.
- **What the ontology makes so is no discovery**: facts written by one event, the steps of a lifecycle, and what an action's policy writes together are left out.
- **Like is compared with like**: a thing only with those that began about when it did, ten at a time. To an old order more has happened than to a new one.
- **Nobody wrote it is not no.** A predicate that only ever says yes, as `gift = true`, is not compared with another such: half of the orders may come from where neither is written. **Write the no too.**
- **What belongs together is one voice**: 20 orders of one customer are one customer. The test is made again over the sums of each customer (or whatever else the things lead to), and the worst counts. If there are few of these, as five warehouses, that can prove nothing: then it must hold within them, a thing compared only with those of its own warehouse.
- **Who buys much buys more of everything**: they are compared with those who have as many things in all, and as many orders. Among those with as many, one thing leaves less room for another, so two meet less often by chance alone; that is reckoned in.
- **A meeting has many members**, and each of them may be the voice: it is asked again by the most common of them, the next, and so on, up to four.
- **What is over is not counted**, as an order that was moved to another customer.
- A span of days that is not over yet is not counted, in *then*.

**What it does not say.** That one is *because* of the other. Late orders may be refunded because they come from one warehouse. Each answer says "goes with", never "leads to", also in *then*, and names what else goes with both, if it was counted.

**What happens after a yes**

- `context` tells an agent the approved patterns that fit whom or what the talk is about, with the counts, within a small share of the budget. Whether that makes an agent better is not known; it costs a model to measure, and is part two.
- It is **counted anew** once a day by a job. One that no longer holds is told no more, and waits in `inbox` again with both counts.

**Who sees it.** `patterns` counts only what the reader may read, by the same view as `recall`. An approved one is told to others than those who may read all it rests on, so it holds counts and no ids there; and with fewer than 10 it does not exist. That hides a person among 10, and does not make it anonymous: whoever approves should know.

**What it cannot do**

- **Spaces.** One question goes to one store. Where each customer has a space, there is no pattern over customers, but only over what is in the common memory. This is the price of keeping them apart, and the larger limit of the milestone: such a platform gets little from it.
- **It needs many**, and more the wider one looks. Tried before anything is built, 300 times each, for a pattern that holds for 60 in 100 against 20:

  | Pairs looked at | 50 and 50 entities | 100 and 100 | 50 and 950 |
  |---|---|---|---|
  | 500, with `about` | Found in 40 of 100 | 95 | 96 |
  | 5,000 | 25 | 86 | 89 |
  | 80,000 | 13 | 76 | 77 |

  So one should name `about`, and in a small memory it will mostly say that it found nothing. That is right, and will look like a fault; the answer says how many it looked at.
- **Habits of one person** ("Maria orders tea every month") are not in it: they need another count, by time, and one person seldom gives enough for a test against chance. They are §18.
- **Runs** (which tools fail after which) belong to milestone 6.

**Done when**

1. In 200 made-up memories of pure noise, at most 6 show a pattern.
2. Of patterns planted in noise that hold for 60 in 100 against 20, with 100 entities on each side and `about` named (some 500 pairs), at least 9 of 10 are found; what the ontology makes so is never shown.
3. A planted trap, where a third thing makes both, is shown with that third thing named.
4. With 20,000 facts it takes under one second, as a store does one thing at a time and all others wait.
5. A value that is erased is found in patterns too.

No model and no API credit in any of these. **If 1 or 2 is not met, it is not built further**: a memory that proposes chance costs more of people's time than it gives.

**The count, tried** (26 December 2026, `test/patterns.test.ts`, 200 made-up memories each, two different sets of them). It meets 1 and 2, so the rest may be built, but **not as it was designed first**: noise that any real memory has fooled that design. It was mended, and the text above says how it is now.

| Noise, in which nothing has to do with anything | Memories that showed a pattern, first design | Now |
|---|---|---|
| Things with nothing in common | Not tried | 0 and 0 |
| Customers with tastes of their own, 4 orders each | 178 and 178 of 200 | 0 and 0 |
| The same, 20 orders each | 200 and 200 | 0 and 0 |
| What comes of itself with age, as a review some days after an order | 200 and 200 | 0 and 1 |
| What is so by now of old orders and not yet of new ones | 53, in one set | 0 and 1 |
| One customer with half of all orders, in *then* | 197 | At most 6, as all below here |
| Half of the orders with nothing written of them | 200 | 0 |
| Customers with 1 to 15 orders each, by what their orders are like | About all | 0 or 1 of 100 |
| Meetings of one boss and some of 12 members with tastes | About 1 in 4 | At most 1 |

- **Why**: one who likes both coffee and paying by phone makes 20 orders with both, and it looked like 20 proofs. And after anything that happens to an order, more has happened to it than before, whatever it was. The last five were found by reviews and by a harder test, when the first tests had all passed.

| Planted, 60 in 100 against 20, `about` named | Found, of 200 |
|---|---|
| 50 and 50 orders | About 60 |
| **100 and 100** (some 400 pairs) | **180 and 184** |
| 200 and 200 | 200 and 200 |
| 100 and 100, but of only 50 customers, each always late or never | About 60 |
| What follows within 7 days, 100 and 100 | 200 and 200 |

- **2 is met, but only just.** Each guard against chance costs some of what is there.
- **What counts is how many customers there are**, not how many orders.
- 3 is met: where a warehouse made both, it was named each time a pattern was shown, also if it is the very same orders. For *then* no third thing is looked for yet.
- **Bought together**: among 400 customers, some of whom buy very much, 0 of 200 memories showed a pattern that was not there, and a filter with a machine (60 in 100 against some 20 and what they buy anyway) was found in 200 of 200.
- 4 and 5 are met: over 20,000 facts some 0.1 seconds, also for a reader with limits, and what is erased is counted no more. Where nearly everything goes together among 5,000 things it took 24 seconds. Now it stops at the first test a pair fails, and takes under 3.
- **Comparing with those who have as many *other* orders was tried and dropped**: it showed a pattern in noise in 24 to 28 of 100 memories. The same way of comparing was left in for what is bought, where the made-up data did not show the fault; the data of a real shop did (§19.4).
- That all this is made up is the limit of it: a real memory may have noise nobody thought of here, as these were not thought of in the design.

**Built in this order**, each with tests: 1. the count and its test as functions alone, against noise and planted patterns, as this decides whether the rest is worth it; 2. `patterns` over a store, with view and speed; 3. the table (version 3 of the store), proposing and review; 4. `context` and the daily count; 5. documents.

## 18. Habits of one person: the design

*Decided and built 25 December 2026.* Milestone 4a, before §17. For an assistant of one person ("coffee about every 30 days, the last 28 days ago") and for a shop that suggests something. A profile (§15.5) says what is known of someone; a habit is counted from what they did, though nobody ever said it.

**Why it needs less proof than a pattern.** A pattern is told of many and to all agents. A habit is told of one person, to who serves them, with its counts, and a wrong suggestion costs little. So there is no review and no table: it is counted at each call, and is never out of date.

**What a caller does.** `habits({ id, zone?, when?, since?, limit? })` → the habits of an entity, each with its counts, dates and the ids it rests on, and `text` for a prompt. It writes nothing.

**What is counted.** A **happening** is an entity that refers to the person: an order by its `customer`, a meeting by its `attendee`. Its time is when that link began, or the number `when` names, as `starts_at`. What it was like are its words, yes or no and links, and those of what it links to: the category of the item of the order. Of a happening:

| | Told if | Says |
|---|---|---|
| **Usual** | At least 4 times, and in 3 of 4 of the latest 10 | "aisle: 5 of the last 6" |
| **Rhythm** | On at least 4 days, and 4 of 5 of the gaps (the latest 9) within a quarter of the middle one | "about every 30 days, last 2026-11-27, next about 2026-12-27" |

Also the day of the week and the part of the day, if `zone` is given: without it nobody knows what morning is.

**The rules**

- **Never a permission.** No policy reads it, and `text` says so. Twelve approvals do not allow the thirteenth.
- **What the person said goes first**; `text` says that too.
- **Old habits fade.** Only the latest 10 count, none older than 2 years, and a rhythm that has missed two turns is no longer told.
- **The person can refuse one.** The type names a predicate for it (`entities: { customer: { refuses: "no_habit" } }`), and a fact of it names a habit, a kind of habit or all. As it is a fact, erasing, merging, history and policies work on it already. It is obeyed also when the reader may not read it.
- **The ontology says what may be counted**: `habits: ["category"]` on a type counts only that, `habits: false` nothing of it, as for visits to a doctor.
- **A reader** gets only what they may read, in the counts too.
- What the ontology makes so is no habit: the states of a lifecycle, and a name, are left out.

**What it cannot do**

- It counts what was recorded as an entity with a time, not what was only said in a chat.
- **It does not say what is special of someone**: if all orders are paid in euro, so are Maria's.
- Numbers (the usual price, the size as a number) are left out, and a rhythm of less than a day.
- "As others who bought this" is §17, and needs a memory that others are in too.
- How often a person says yes to an agent is not counted: an approval that stands does that already, and by the person's own will.

**Chance.** Tried before building, 4,000 times each: of people who do a thing on 4 to 10 random days of a year, 0 to 3 of 100 seem to have a rhythm. Of those who do it every 30 days, give or take 2, 92 to 100 of 100 are found; give or take 4, only 45 to 76. An irregular habit is therefore often missed, which is the better fault.

**Done when**

1. Of 200 made-up people with no habit, at most 10 are said to have a rhythm; of 200 who do it monthly, give or take 2 days, at least 180 are found.
2. What is refused, lapsed, not to be counted or not readable is never told, nor in the counts.
3. After an erasure, a merge and a correction it says what is so then.
4. With 10,000 orders of one person it takes under 100 ms.

**All four are met** (`test/habits.test.ts`): 1 of 200 without a habit was said to have a rhythm, 200 of 200 monthly ones were found, and 10,000 orders took 21 ms, also for a reader with limits. The people are made up, and their days even: it shows that the count is right, not how often a real person likes what is suggested. No model and no API credit.

## 19. Not built yet, and where to try it

*Written 26 December 2026, to come back to. Nothing here is built, but where it says so. The order of the milestones is in §15.5; when one of these is built, take it out here.*

### 19.1 Patterns: what is left

The call `patterns` is built (§17). An agent can ask it, and nothing is kept. What is left, in the order in which each needs the one before:

| | What | How it was thought | Needs |
|---|---|---|---|
| 1 | **A try on real data**: done for one shop, and passed after one repair | §19.4 | A shop in use, whose orders change |
| 2 | **Keeping one**: `proposePattern({ actor, pattern, says? })` and `reviewPattern({ actor, id, approve, reason? })` | As `proposeSkill` and `reviewSkill`: it waits in `inbox`, the gate judges who may approve, and nobody approves their own. A table of its own, not facts, so that no policy can read it | Version 3 of the store: a new step at the end of `STEPS` (`src/schema.ts`) |
| 3 | **Counting anew**, once a day | A job counts each approved one again. One that no longer holds is told no more and waits in `inbox` with both counts, the old and the new | 2 |
| 4 | **Telling agents**: approved ones in `context` | Those that fit whom or what the talk is about, with the counts, in a small share of the budget. Counts and no ids, and none with fewer than 10 | 2, better 3 |
| 5 | **Does it make an agent better?** | The same questions with and without, as for the profile (§15.5) | 4, and **API credit: ask first** |
| 6 | **A model that proposes** what to look at, or puts it in words | Milestone 4b, part two | 5, and API credit |

The table, as a first thought: `id`, `type`, `shape`, `where`, `goes`, `within`, `says`, `state` (`proposed`, `approved`, `rejected`, `lapsed`), the counts when approved, the counts now and when they were made, who proposed and who decided, and why.

Smaller things the count cannot do:

- **Over spaces.** Where each customer has a space there is no pattern over customers. A way might be that each space gives the common memory only numbers and no ids; not designed, and it must not tell of one person.
- **A third thing behind a *then*** is not looked for, as it is for *with*.
- **Numbers**, as price or age, are left out until somebody chooses the limits; so are texts and predicates of more than 50 values.
- **Bought together over several orders** is found less often if the number of orders varies much.

### 19.2 The rest

| What | State | Waits for | Where |
|---|---|---|---|
| **Sign-in to MCP by OAuth**, and a key for safe retries there | Not decided. Programs that connect only by OAuth cannot | A program that needs it | §21 |
| **The package on npm**, and methods that keep their form between versions | Proposed | A decision | §15.1, §21 |
| **The library for agents on RAVM** | Decided | M8 of RAVM to be done | §11.1 |
| **Skills drafted from runs** (standard procedures) | Tested on made-up runs, no gain shown, not built | Real runs that are judged | §24.6 |
| Habits in `context` | Not designed; an agent asks `habits` itself | To see whether it helps | §18 |
| Taking back a merge | Not designed | | §15.1 |
| Telling a person that something waits (a webhook) | Not designed; software looks at `inbox` | | §15.1 |
| Connectors for Slack, Drive, Gmail | Not planned | | §15.1 |
| Languages other than English in reading messages | Never tried | API credit | §15.1 |
| A frontend | Last of all, as decided | All else | |

### 19.3 What to connect, to try patterns

A system is fit if it has some hundred customers or orders in **one** memory, writes the no as well as the yes, and knows when things changed. These were looked at:

| System | Fit | What is missing |
|---|---|---|
| **Public data of a real shop** | **First.** Real, and it can be done now without touching any system in use | It does not change while we look |
| **A shop in use** | Second. Its orders change state, which *then* lives on | One whose data may be used |
| **agentexes** | Third: patterns in the work of agents, as which tool fails after which | M8, and then agents that work. Runs are not counted by `patterns` yet, only entities |

**Step 1: public data.** Two sets that together ask all there is to ask:

| | [Olist](https://www.kaggle.com/datasets/olistbr/brazilian-ecommerce), Brazil | [Online Retail II](https://archive.ics.uci.edu/dataset/502/online+retail+ii), United Kingdom |
|---|---|---|
| Holds | Some 100,000 orders of 2016 to 2018, with items, categories, payments, reviews | 1,067,371 lines of invoices of 2009 to 2011, with customers and cancellations |
| To ask | What late orders, or those with a bad review, have in common; and what follows what | What is bought together, and `habits` of customers who come back |
| Mind | Said to be CC BY-NC-SA 4.0, so **not for commercial use**: read the licence at its source first | CC BY 4.0. Some lines have no customer. It has no categories, so products must be put into at most 50 kinds first |

The fields of both are to be checked when they are downloaded. Take 5,000 orders, as `patterns` looks at no more.

**How to tell, when nobody knows the truth.** In made-up data we know what was put in; in real data we do not. So:

1. **Shuffle**: give each order the review of another, chosen by chance. What was true is gone, so at most 6 of 200 such memories may show a pattern in it. This is the test of noise with all the oddities of real data.
2. **Halve**: count in one half of the customers, and look whether it holds in the other. At least 9 of 10 patterns should, with a share at least 1.2 times that of the others.
3. **Read**: a person looks at the first 20 and says of each whether it is new, known or of no use. If none is of use, it is right and still not worth more work.

It needs no model and no API credit, and runs at home. **If 1 or 2 fails, mend the count before anything of §19.1 is built.**

**Step 2: a shop in use**, whose orders change state, as nothing changes in the data of step 1 while one looks. Names, emails, phones and addresses are left out.

**Step 3: agentexes**, when M8 is done and agents work on it. Then `patterns` must first learn to count runs, which goes with milestone 6.

### 19.4 Tried on a real shop

*26 December 2026, [Online Retail II](https://archive.ics.uci.edu/dataset/502/online+retail+ii) (D. Chen, 2012, CC BY 4.0): 36,597 orders of 5,853 customers, once doubled lines, those with no customer and what is no product were left out. `eval/retail.mjs`; no model and no API credit.* Products were put into 36 kinds by a word of their description. An order counts as returned if a line of it was sent back later. The last 5,000 orders and 5,000 customers were looked at.

**It failed first.** With the kinds traded among the customers, so that each keeps how many it has and each kind how many buyers, nothing goes together any more; yet 55 of 100 such memories showed a pattern. Customers were also compared with those who bought as many kinds *besides the two*, and who has both then has more in all. Now they are compared with those who have as many in all, and what this takes away by itself is given back. A test of made-up data with the same shape was added: before the repair it was fooled 40 times of 40.

| Shuffled: memories that showed a pattern, at most 6 of 200 | Two sets of 200 |
|---|---|
| Orders, `returned` dealt out by chance | 0, 0 |
| The same, moved along in time, so that what comes in waves still does | 0, 0 |
| The same, moved over the customers, so that those who often send back still do | 1, 1 |
| Orders, kinds traded | 0, 1 |
| Customers, kinds traded | 3, 1 |
| Orders, kinds traded only among those of the same weeks, so that Christmas stays at Christmas | 0, 0 |
| Customers, the same | 1, 0 |
| Customers, `returned` by chance | 0, 0 |

| Halved by customer, 10 times | Found in one half | At least 1.2 times as often in the other | The same, among those who bought as many products |
|---|---|---|---|
| Orders, kinds | 107 | **106** | 98 |
| Customers, kinds | 229 | **229** | 212 |
| Customers, `returned` | 1 | **1** | 0 |

**Both checks of §19.3 are passed.** The last column is harder than what was asked, and there 92 in 100 hold.

A review of the repair found two more faults, now mended and each with a test. **Values of which one is had of each sort**, as a colour and a size, seemed to go together (200 of 200 memories): what is given back is now not given to a value that hardly ever meets some other. **What has a season** did too (102 of 200): what is given back is now reckoned among things of about the same age. **Not wholly**: where each of 20 products goes from nobody buying it to its peak and back twice a year, 20 of 100 memories still show a pattern, that two are bought in the same season.

What it says of the shop, of 31 patterns of orders and 40 of customers:

- Of 2,084 orders with a bag 955 have something for lunch; of the 2,916 others 382.
- Of 1,014 with a sign 361 have a hook; of the 3,986 others 448.
- Of 2,039 with something for cakes 636 have something for the kitchen; of the 2,961 others 261.
- **Of what is sent back it found nothing**, though 6,871 orders had something sent back. Who orders more sends back more, and beyond that nothing was sure.

- **Over the API**, with 15,000 orders in a store at home: 0.9 seconds with 774 pairs and many patterns, against 0.1 where there are few. The time goes with what is found.
- **Habits**, with the dates moved to today: of 200 customers with 6 orders or more, 35 have a rhythm and 125 a kind they usually buy. Whether these are right nobody can say from this data.
- **Not shown**: that a pattern is of use to anyone. Step 3 of §19.3, a person who reads the first 20, is still to do. Nor was *then* tried on something real, as nothing came of the returns. Kinds made from words are rough, and it is one shop, that sells gifts, much of it to other shops.

## 20. The context window: what is missing here

*26 December 2026. TeslaDB was measured with `eval/window.mjs`, with no model and no API credit. Of §20.3, 1 to 5 are built: §20.4 says how it went.*

A model reads its whole window at each turn. What is in it costs time and money every time, and what is not in it is forgotten. So a memory has two tasks here: to choose what goes in, which `context` does, and to **make room in a long talk or a long run without losing the thread**, which is compaction.

### 20.1 What it is built on

Choices of design, not measured before; §20.2 to §20.5 try them.

- Compact early and deep, as from 85% of the window down to 55%, and not a little at each turn.
- Cheap first: what code can cut to a line needs no model.
- A marker stands in place of what was dropped, is stored, and says how to fetch the exact words.
- A call and its result stay together, or the provider refuses the request.
- What is stable goes first, so that the provider can take the beginning from its cache.
- A summary is made of all that is dropped, and of the summary before it.

### 20.2 TeslaDB before, measured

One talk of 150 turns, real messages one after another, and three facts of the user. *The same as before* is how much of a prompt equals the one before from its first letter, and so could come from the provider's cache. *In no part*: turns in which some messages were neither among the last ones nor under the summary; a search may still have found them.

| Budget 32,000 | The same as before | Summaries written | Turns with messages in no part | Tokens a turn |
|---|---|---|---|---|
| No summaries | 17% | 0 | 98 | 24,707 |
| **As our documentation says**: when `unsummarized` is not 0 | 18% | **81** | 1 | 24,829 |
| At 85% down to 55% | 5% | 13 | 0 | 23,926 |
| The same, what is stable first | 30% | 13 | 0 | 23,926 |
| The same, without old messages (`past: 0`) | **88%** | 13 | 0 | **8,146** |

At 8,000 the documentation leads to 108 summaries in 150 turns, the band to 45, and to 29 if it goes down to 30%.

- **Our advice is wrong.** `unsummarized` says that messages have fallen out already, and following it a model writes a summary at two turns of three. It should say so earlier, and make room for many turns at once.
- **Old messages fill all that is left.** They are searched anew at each turn, so most of the prompt is new each time. That is what makes it dear, more than the order.
- **`text` mixes** what stays, as the summary and who it is with, with what changes at each turn.

What is good already: nothing is lost, as a summary only stands in place of messages that stay and are found by search; the summary is stored, so a talk opened again goes on from it; and an earlier summary may not be passed over, as `upTo` only goes up.

What else is missing:

- **A long run of tools** is not compacted. `addStep` keeps each step, but `context` gives nothing of the run going on.
- **A long result** is cut to 4,000 characters, and the rest is not kept anywhere.
- **Tokens are guessed** as four letters to one. For Indonesian, JSON or code it is more, so a budget may be passed.

What was not measured: whether answers are as good. The summary here was a text of fixed length that says nothing.

### 20.3 What to build

In this order; TeslaDB needs no model for any. 1 to 5 first.

1. **`context` says when to compact**, before anything falls out: `compact: { upTo, tokens } | null`, once what is open passes 85% of its share, with the `upTo` that brings it to 55%. The last 4 messages always stay.
2. **What stays and what changes, apart**: `standing` (summary, profile) for the beginning, `text` (facts, old messages, skills, past work) to be put before the last message.
3. **Old messages get a limit**: no more than their share, also if there is room. A tool of the agent fetches exact words when it needs them; `session` gives them already.
4. **`toSummarize({ actor, session, upTo })`**: all that a summary must cover, the earlier one first, in parts that fit the model. Nothing is cut away silently. `summarize` refuses a text that is too short for what it stands for.
5. **Compact while nobody waits**: a list of the sessions that were quiet for some 10 minutes and are over 60% of their share. The platform writes their summaries; the 85% stays as the safety net. Below 60% nothing, as each summary costs a call and loses some detail. Both numbers are guesses.
6. **The run going on**: its goal, the steps so far as one line each, by code, and the last ones whole. A call and its result are one step here, so they cannot be parted.
7. **Long results kept whole**, outside of the prompt, with the head, the tail and how to read the rest.
8. **Counting**: the caller says how many letters make a token, or gives what the provider counted.

**Done when**

1. In the talk above no message is in no part at any turn, with at most 15 summaries at 32,000.
2. At least 80% of a prompt is the same as before, over all turns, those after a compaction included.
3. A summary of 100,000 tokens is made of all of them, the earlier summary included: shown with facts planted at the beginning, the middle and the end.
4. **Answers are no worse**: questions about what was said early, with and without. This needs a model, so **ask about API credit first**.

**Who writes the summary?** The caller, as now: TeslaDB needs no model for it and no key. What it can do is say when, of what, and refuse what cannot be right.

### 20.4 Built: 1 to 5

`context` gives `standing`, `text` and `compact`; `toSummarize`, `toCompact`. The same talk, again:

| Budget | | The same as before | Summaries | Turns with messages in no part | Tokens a turn |
|---|---|---|---|---|---|
| 32,000 | Before, by our documentation | 18% | 81 | 1 | 24,829 |
| 32,000 | **Now, by `compact`** | **71%** | **10** | **0** | **8,357** |
| 8,000 | Before | 5% | 108 | 1 | 7,471 |
| 8,000 | **Now** | 32% | 39 | 0 | 3,348 |

Another talk (`Q=100`) gave 69%, 12 summaries and 8,627 tokens at 32,000, and 49 summaries at 8,000. **So long talks need a budget of 16,000 or more**: where a message takes a third of its share, a summary is due at every message.

What of §20.3 came out otherwise:

- **Down to 40% and at least 2 messages, not 55% and 4.** Over 20 talks of 150 turns, 55% and 4 needed 77 summaries at 8,000 and 17 at 32,000; 40% and 2 needed 49 and 12. Long answers are what fills a small share: four of them take most of it.
- **Old messages get 2,000 tokens at most** (3,000 since §20.5; the table above is of 2,000), not only their share. In the 60 questions of LongMemEval that `eval/age.mjs` had searched for, all sessions of the answer were found for 56 within 2,000 tokens, for 58 within 8,000, and for 54 within 1,800, which is their share at 8,000. Who asks about old talks gives `past` a share of its own.
- **The profile takes its share at most, in a session.** It used to take what the others left, so it was other at each query, at the very beginning of the prompt.
- **"ok" is refused also in place of an earlier summary that said more**, however little was said since. A review of the code found that way to lose all.

| Done when | |
|---|---|
| 1. No message in no part, 15 summaries at most | **Yes**: 0 and 10 |
| 2. 80% the same as before | **No: 71%.** The prompt is a third as long, so what is read anew fell from some 20,000 tokens a turn to 2,400, but the 2,000 of old messages are a large part of it. Without them it was 89%, with the numbers of 55% and 4 |
| 3. A summary is made of all, the earlier one included | **Yes, by a test**: 146 messages of over 150,000 tokens, each seen once |
| 4. Answers are no worse | **Nearly**: 21 to 23 of 30, not 24. See §20.5 |

### 20.5 Are the answers as good?

*26 December 2026, `eval/long-talk.mjs`, $0.83 with Haiku 5.5, which answered, judged and wrote the summaries.* 30 questions of LongMemEval, 5 of each type. Each about what was said early in one talk of some 40,000 tokens by our count (58,900 by the model's), at least half of it after what is asked for. `context` had a budget of 16,000. A talk had 9 to 13 summaries.

| Answered from | Right of 30 | Tokens read |
|---|---|---|
| The whole talk | 24 | 58,888 |
| **Now, with 2,000 of old messages** | **23** | **7,500** |
| Before, with the same summaries | 24 | 23,040 |
| Before, with no summary | 24 | 21,866 |

- **As good but for one, from a third of the tokens.** 30 questions cannot tell 23 from 24, nor show a difference of less than some 15%.
- **The one is a true loss, not chance.** Asked for two charity events on consecutive days, it knew one: the other was in no summary, and among the old messages only with some 7,000 tokens of them, where it used to be.
- **The summaries added nothing here**, as these questions ask for one thing that was said, which the search finds. What they are for, to go on with a task, was not tested.
- Five questions were wrong from all four, and in one more the judge was at fault: it took no answer about hotels for a right one three times, and once not.
- **Our count of tokens is too low**: 1.4 to 1.5 of the model's to one of ours.

How many of the 30 have all that holds the answer among the old messages, by the room these get, with no model:

| Tokens | 1,000 | 2,000 (then) | **3,000 (now)** | 5,000 | 7,272 | 10,000 |
|---|---|---|---|---|---|---|
| Questions | 21 | 24 | **26** | 26 | 28 | 28 |

**So the limit is now 3,000.** The whole test again, with summaries written anew, gave 21 of 30 and 24 from the whole talk, for $0.71: no better, but one run differs from the next by some two questions. So both limits were tried on the same stored talks and the same summaries, each question answered three times:

| Old messages, at most | Right of 90 | In each round, of 30 | Tokens read |
|---|---|---|---|
| 2,000 | 65 | 20, 23, 22 | 7,595 |
| **3,000** | **70** | 22, 26, 22 | 9,061 |

- **Better at four questions and worse at none**, for some 1,500 tokens more by the model's count. Three of the four are about preferences, where the judge is the least sure, so it is a small gain and not a proven one.
- **The charity question stays wrong** at both.
- **Less comes from the cache:** the talk of §20.4 at 32,000 has now 64% the same as before, not 71%, and 9,263 tokens a turn, not 8,357. Summaries are as many (10), and no message is in no part.

## 21. The memory as tools: an MCP server

*26 December 2026. `src/mcp.ts`, `src/desk.ts`, `eval/mcp.mjs`.*

**Read:** the [specification of 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28) and of [2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle), the [TypeScript SDK](https://github.com/modelcontextprotocol/typescript-sdk), [MCP at Cloudflare](https://developers.cloudflare.com/agents/model-context-protocol/) and [in Claude Code](https://code.claude.com/docs/en/mcp).

- **The newest version has no sessions and no `initialize`**: each request says its version. That suits a Worker. Older clients begin with `initialize`, so both are served.
- **Written by hand, with no library.** Only tools are needed: `server/discover`, `initialize`, `ping`, `tools/list`, `tools/call`. The official client is used in the tests, by the new version and the old one.
- **Sign-in is written around OAuth** in the specification, which says nothing of a fixed token. Claude Code takes one in a header. We have no OAuth.
- **A model must know the words of a store before it can ask.** No method told them. Now the descriptions of the tools hold types, predicates, paths and actions.

**Tried with Claude Code 2.1.347** (Haiku 5.5), on a packed copy in an empty project: it found an allergy and the last order of a customer, shipped the order of its own actor, was denied that of another and said so, and was told that a refund waits for a person. A note saved in one session was found in the next. **But asked to "remember", it wrote to its own notes**, also when the server's instructions asked for `save_note`; it did as asked when the memory was named.

**Does a model answer better if it can search itself?** (Haiku 5.5, $0.11.) The 30 talks of §20.5 with the same summaries and the same contexts, 3,000 tokens of old messages, each asked three times:

| | Right of 90 | In each round, of 30 | Tokens read, all calls together |
|---|---|---|---|
| The context alone (§20.5) | 70 | 22, 26, 22 | 9,061 |
| **The context and the tools** | **68** | 21, 23, 24 | 15,534 |

- **The question on the charity events, never right before, was right three times of three**: the model searched twice, and found "Books for Kids".
- **In all it is no better.** Two questions make up most of what was lost, and those two were also wrong from the whole talk: one on hotels, where the judge is unsure, and one where the count of projects is open to dispute. So 68 and 70 do not differ.
- **It searched for 22 answers of 90**, and otherwise answered at once. Where the context held two sums of money, it did not look for which was the later.
- So the tools mend what the context has lost. They do not mend what a model reads wrongly.

**On Cloudflare** (`eval/mcp-smoke.mjs`, 68 checks, $0.007 a run): each of the nine tools by the official client, by both versions; a false token, the admin token, another origin and a space not opened are refused; and Haiku, given eleven tasks, chose all nine tools itself, and the store then held what the rules allow and no more. The first run failed in five places, all by the test: it had not let the agent read of staff, and did not wait for Vectorize, which found new facts by meaning only after 76 seconds.

**What a rule looks at and is not told.** The gate takes a condition not to hold if the request does not give what it looks at, or gives what cannot be compared: "deny if the amount is over 100" does not deny without an amount, nor for "5000" as a text. Over MCP a model could do so by mistake or by being talked into it, so there the request is refused (`unsaid` in `src/desk.ts`). Since then the gate itself does it, for every way in (§22), and `unsaid` is gone.

## 22. A rule that cannot be told is not a rule that does not apply

*26 December 2026. `judge` and `untold` in `src/gate.ts`.*

The gate knew two answers of a condition: it holds, or not. Of "deny if over `$params.amount`" without an amount it said "not", and the action passed. Three reviews of the check that MCP had first found eight ways past: a param left out, a text for a number, an id not known or of another type, an empty list, an empty text, no target, and policies that allow by `ne` and by `absent`.

- **Now there is a third answer: it cannot be told.** A policy that allows needs all conditions to hold. One that denies or asks has the action denied if nothing is left but what cannot be told.
- **A check of the shape alone asked too much**: of a manager too it wanted the amount that only a rule for juniors looks at. The third answer does not, as the other conditions of that rule do not hold.
- **Left as it was: what TeslaDB asks by itself**, as whether an actor may read. It makes those requests, so nobody leaves anything out.
- **Left open: a target of another type.** A rule that denies what holds of an order says nothing of a customer. Only an action that may write to `*` is open to that.
- **It is stricter for software that calls `act`**: an action that passed without what a rule looks at is now denied, with the reason. Nothing stored changes.

## 23. Analytics over several systems, and an ontology on top

*Research of 26 December 2026. **Tried and taken out again: §23.6.** Nothing of it is in the code. Pages were read by an agent; the times of SQLite are measured here.*

The question: a database for analysis, as DuckDB is, on agentexes (RAVM, Durable Objects or Cloudflare Basin), with an ontology that joins data kept apart: shop, accounts, support.

**Answer: do not build an engine; build the layer that says what the tables mean.** Engines can be had: SQLite in a Durable Object for small data, Basin for large. Basin's pages name no semantic layer, no ontology and no way to query other databases. TeslaDB has half of that layer.

### 23.1 The engines

| | What it is | For | Against |
|---|---|---|---|
| **SQLite in a Durable Object** | What TeslaDB runs on | Nothing new. An object for each customer keeps customers apart. Can be changed at once. [10 GB for each object](https://developers.cloudflare.com/durable-objects/platform/limits/) | Reads whole rows on one thread, and the object answers nobody meanwhile |
| **[Basin](https://blog.cloudflare.com/cloudflare-basin/)** | Pipelines, Iceberg tables on R2, SQL. GA since 1 October 2026 | Terabytes, nothing to run. Joins, CTEs, window functions. DuckDB, Spark and Snowflake can read the same tables | Below |
| **DuckDB in a [Container](https://developers.cloudflare.com/containers/platform/limits/)** | The real one. The largest ready-made size is 4 vCPU and 12 GiB; one of your own may have 8 and 24 GiB | Everything DuckDB can; [reads and writes Basin's tables](https://developers.cloudflare.com/r2/data-catalog/config-examples/duckdb/) | Starts in 1 to 3 s; its disk is empty after sleep; billed while it runs |
| **DuckDB in a Worker or Durable Object** | Wasm | | [128 MB, and no threads](https://developers.cloudflare.com/workers/platform/limits/). The one package made for it, `@dotdo/duckdb`, is a `0.1.0-rc.1` last changed in January. Not tried |
| **DuckDB within RAVM** | | | RAVM runs bytecode of its own for actors. It calls an engine, and is none |

Of Basin, to design with:

- **SQL only reads.** Rows come in by Pipelines or by an engine such as DuckDB. A sink writes files every 300 s, [60 at least](https://developers.cloudflare.com/basin-pipelines/sinks/available-sinks/r2-data-catalog/): it is for yesterday, not for "is this order paid". No page read speaks of upserts, so keep each change as a row and take the last.
- **No binding for queries was found**: it is [a POST with a token](https://developers.cloudflare.com/basin-sql/query-data/). The form of the answer is not documented there.
- **Half of the queries took under 0.95 s, 1 in 20 over 3.6 s** (Cloudflare's own figures, of an unnamed load).
- **Tables do not keep customers apart.** Rights on one table are of its metadata; [reading data needs rights on the whole bucket](https://developers.cloudflare.com/basin-catalog/platform/role-based-access-control/). So a bucket for each customer, or a layer of ours that writes every query. No rights on rows were found.
- **[20 streams, sinks and pipelines for an account](https://developers.cloudflare.com/basin-pipelines/platform/limits/)**, more on request: not one for each customer.
- **[Price](https://developers.cloudflare.com/basin-sql/platform/pricing/)**: $2.50 for a TB read, 10 MB at least for each query, 10 GB a month free, which is 1,000 of the smallest queries. [Writing to Iceberg](https://developers.cloudflare.com/basin-pipelines/platform/pricing/): $0.06 a GB after 50 GB.

### 23.2 How far SQLite goes

Made-up orders and customers, native SQLite in memory on our machine. A Durable Object will be slower; by how much is not measured.

| Orders | Size | Sum by month | Refund rate by city, a join | Top 10 items |
|---|---|---|---|---|
| 100,000 | 3 MB | 37 ms | 47 ms | 22 ms |
| 1,000,000 | 35 MB | 0.43 s | 0.60 s | 0.22 s |
| 5,000,000 | 180 MB | 2.1 s | 3.3 s | 1.4 s |

**One shop with up to about a million orders needs no other engine**, if the rows are in an object of their own, so that a long query does not hold up the memory.

### 23.3 The layer: what others have, and what is here

[Palantir's Ontology](https://www.palantir.com/docs/foundry/ontology/core-concepts/) is the nearest: a dataset is an object type, a row an object, a column a property, a join a link, and actions change them. [Ontop](https://ontop-vkg.org/guide/) leaves the data where it is and turns questions into SQL; it runs on DuckDB. [Cube](https://docs.cube.dev/docs/introduction) and [dbt](https://docs.getdbt.com/docs/build/build-metrics-intro) add measures, and agents ask them over MCP.

| Part | TeslaDB |
|---|---|
| Types, properties, links | **Has them**: types, predicates, paths |
| Who may read, and what may be done | **Has it**: the gate, actions, a log. Cube and dbt have no actions on the pages read |
| The same customer in two systems | **Half.** `duplicates` proposes and a person merges, made for a store's own entities, not for a hundred thousand rows. Palantir and Ontop need a common key. [Splink](https://moj-analytical-services.github.io/splink/) matches without one, on DuckDB |
| Which table and column is which type and predicate | **Missing** |
| Measures: "revenue is the sum of amount of paid orders" | **Missing** |
| From a question by names to SQL | **Missing** |

**Does it help a model?** In [one test](https://arxiv.org/abs/2311.07509) GPT-4 was right in 16% of questions over plain SQL and in 54% over a knowledge graph; [with checks by the ontology](https://arxiv.org/abs/2405.11706) in 72%. It is of 2023 and 2024, by people who work on knowledge graphs. Models are better at SQL now, so it has to be measured again.

### 23.4 What it would be

```
Shop, accounts, support  ->  rows, by system  ->  SQLite (small) or Basin (large)
                                                        ^ SQL, written by the layer
Agent -> measure("revenue", by: "customer.city", when)  ->  TeslaDB: types, mapping, measures, who may read
```

- **Rows stay out of the facts.** A fact has a source, a history and rules; a million order lines need none of it. TeslaDB keeps what they mean, which ids are one customer, and what was concluded.
- **The model names measures and never writes SQL.** So a customer's filter cannot be left out, a sum means the same each time, and the same question can go to either engine.
- **A link between systems is known, proposed or not there.** Only known ones are counted, and the answer says how many rows were left out: a total that lacks a fifth of the customers must not look whole.
- **From RAVM** it is `http.fetch` with a capability; the host adds the token, so no agent sees it (contract 09). It needs M8.

### 23.5 Steps

| | Step | Needs |
|---|---|---|
| 1 | Mapping, measures and the query by names, on SQLite, with three made-up systems that do not agree on ids. Every answer checked against one counted by hand | Nothing: local |
| 2 | **Does it help?** Haiku with raw SQL against Haiku with measures, the same questions | About $1 of API credit |
| 3 | The same on Basin | R2 and a bucket on the account; cents |
| 4 | Ids across systems at size: rules first, then as Splink does | Step 1 |
| 5 | A real shop | A person's word that its data may be copied |

If step 2 finds no gain, stop there.

**Not known**: how fast it is in a Durable Object, the form of Basin's answers, whether Basin's SQL heeds rights on one table, and whether Pipelines can choose a table by a field.

### 23.6 What came of it: taken out again

Steps 1 and 2 were done on 26 December 2026. The layer was built on SQLite (pull request #238) and tested. **It was no clear gain, so its code was taken out**, and steps 3 to 5 are not to be done. The code can be read in the history of the repository, at commit `acce665`.

The test: 32 questions over three made-up systems that share no id, each asked three times of Claude Haiku 5.5, once with a tool that ran its own SQL and once with one that gave measures by name. Both were told what the columns mean, what each measure is, and which records are the same customer.

| Questions | Right with SQL | Right with measures |
|---|---|---|
| One system | 24 of 24 | 24 of 24 |
| Two systems | 36 of 36 | 36 of 36 |
| Three systems | 12 of 18 | 18 of 18 |
| Of things no measure was defined for | 18 of 18 | 6 of 18 |
| All | 90 of 96 | 84 of 96 |

What a clear gain is was fixed before: 15 points more right answers where a measure is defined (it was 7.7, 95%: 0.0 to 17.9), fewer wrong answers said as if right (0 against 1), and no worse over all (it was 6.3 points worse, 95%: 20.8 worse to 7.3 better).

- **In this test the model wrote the SQL well**, told what the columns mean and given the links between the systems. The 16% of §23.3 is of other questions, over the data of an insurer, and was not tried again. Whether an agent does worse without that knowledge was not tried, as both sides had it.
- Five of the six misses of SQL were stopped by our limit of 10 rounds.
- Measures were better in this: what could not be counted was told rightly in 78 of 78 answers against 56 of 78, in a third of the time and at about a sixth of the cost.
- Not tried: real data, other models, unclear names of columns, and keeping customers apart, which free SQL does not do.

**When to look again**: if an agent is to tell customers their own numbers, where no answer may show the rows of another.

## 24. Skills proposed from runs: the plan, and the test that comes first

*27 December 2026. **Tested, and not built: §24.6; what it brought to light was mended: §24.7.** 24.1 to 24.5 are the plan as it was written before there was any code, as in §23, where that kept a part out that did not earn its place.*

### 24.1 The question

That skills help was seen in §12: 55 of 72 tasks right, against 0 with no memory. It is not asked again. Two things were not tried there:

1. **The script knew which runs were of one kind.** It handed the model three runs of refunds and said, in effect, write the skill for refunds. A store has only a log: many kinds, in many words, with work among them that came once.
2. **What is there today did well too.** With past runs shown (`runs({ like })`), 45 of 72 were right, with nothing drafted, tried or approved. That is what a draft has to beat, and not an agent without memory.

### 24.2 What would be built, if it helps

As with long talks (`toCompact`, `toSummarize`), **TeslaDB finds and gives the evidence, and the platform's model writes**:

| | Part | |
|---|---|---|
| 1 | `toDraft({ actor })` → kinds of work without a skill | The runs that go together, those that reached their goal and those that did not, and what is common to them: the steps, in order, with how many of the runs did each |
| 2 | The platform's model writes the skill | From that evidence. No model is called by TeslaDB |
| 3 | `proposeSkill`, with the runs | **Built.** On trial, then a person, as for any skill |

Rules for part 1:

- Only runs that were **judged**. What an agent says of its own work is no evidence. Three at least that reached their goal.
- Only runs the actor may read, and of one store: what was done for one customer is not evidence for all.
- A kind that has a skill, active or on trial, is not given again, nor one a person refused, until there are new runs that failed.
- **Common is not right.** Beside each step stands how many of the runs that *failed* did it too, and a step that only some of the good runs have is shown with what was different there.

### 24.3 The test

**A log made by code**, so that it costs nothing, is the same for every way, and holds what is to be found: some 80 runs of the back office of §12, in mixed order. Its goals are put in several words for each kind, about six in ten runs are judged right, and one in ten is work that came only once.

Five kinds with a rule that no tool's description tells: the four of §12, and a new one that is **a trap**:

| Kind | In the log | What is right |
|---|---|---|
| Refund, address, cancel, voucher | Right runs keep the house rule, wrong ones do not | As in §12 |
| **Goodwill** | Nearly all are small, and right without asking anyone. Two are large: the one that asked the manager was right, the one that did not was wrong | Above a limit, the manager is asked first. *What was mostly done* says never to ask |

**First, with no model and at no cost: are the kinds found?** Over 20 logs made at random, each with other words and another order. A kind counts as found if it is given once, and at least 9 in 10 of its runs are of that kind.

**Then, with Claude Haiku 5.5**, new tasks that are not in the log: six of each kind, half of them in words the log does not have, half of the goodwill ones above the limit, and six with no hidden rule. Three rounds, each with a log of its own. The kinds are those that were *found*, not those we know.

| Way | What the agent is given | Why |
|---|---|---|
| Nothing | | The floor |
| **Past runs** | The three likest, right and wrong | **What there is today, and what has to be beaten** |
| Draft by code | The common steps and what the failed runs lacked, as a list. No model writes | If this is as good, no model is needed |
| Draft by a model | The skill Haiku writes from the evidence of 24.2 | The plan |
| By hand | A skill with the true rules, written by us | The ceiling: how much there is to gain |

Code judges each task by the state of the shop afterwards. The drafts are used unread and without a trial, which is harder than real use: it shows what a careless approval would let in.

### 24.4 What counts as a gain

Fixed before anything is run. **All four must hold**, for one of the two drafts:

| | | If not |
|---|---|---|
| 1 | At least 95 in 100 kinds are found, over the 20 logs, and at most 1 in 20 of what is given is no real kind | Mend it on other logs than those it is measured by. If it still fails, stop **before any money is spent** |
| 2 | At least **10 points** more tasks with a rule done right than with past runs, and the 95% interval over the tasks lies above 0 | Stop. `runs({ like })` is enough, and the documentation says so more plainly |
| 3 | On the large goodwill tasks no fewer right than with past runs | Stop: a draft that teaches the shortcut does harm, and a tired person would approve it |
| 4 | Of the tasks with no hidden rule, none more lost than with nothing | Stop |

If both drafts pass and the model's is less than 5 points better, the one by code is taken: it costs nothing and says only what was seen.

If the past runs come within 10 points of the skill by hand, there is nothing for a draft to win here, and the test says nothing either way: it is then to be told so, and not made harder until it does.

**Cost**: 36 tasks, 5 ways, 3 rounds are 540 runs. At the $0.92 and some $1.80 for 1,000 of §12 that is about $0.90, and the drafts less than $0.10. **About $1, and it stops at $1.50.** First a trial of one round with 8 tasks, some $0.10, to see that nothing is unfair to one of the ways; what is mended after it is told with the result.

### 24.5 What it will not tell

- The log is made up, with kinds that differ clearly. Real runs are nearer to each other, and most platforms judge few of them: **without `judgeRun` there is nothing to draft from**.
- Whether a person reading a draft sees a wrong rule in it.
- Anything of other models, or of work of fifty steps.

If it passes, the next thing is not more features but the same on real runs of one agent.

### 24.6 What came of it: not built

`eval/drafts.mjs`, $0.93 with the trial. **By the rules of 24.4 no draft is shown to be a gain, so nothing was added to TeslaDB.**

**The kinds of work are found.** 99 of 100 over 20 logs at the first measuring. But the drafts, once looked at, showed what that figure hid: the one run that asked the manager was left out of its kind in every log, as a rare step made it look unlike the others. That was mended on other logs, and measured on 20 new ones: 100 of 100, and that run was there in all 20. It goes by the tools used: by words alone about half were found.

**Changed before the full run**, after a trial of 9 tasks: a sixth way, `pairs`, which shows the two likest runs that were right and the two likest that were wrong. That can be had today with two calls, so a draft has to beat **the better** of it and the three likest.

| Right, of 18 each | nothing | 3 likest runs | 2 right, 2 wrong | draft by code | draft by the model | by hand |
|---|---|---|---|---|---|---|
| Refund | 0 | 13 | 16 | 17 | 17 | 18 |
| Address | 3 | 18 | 18 | 18 | 12 | 13 |
| Cancel | 0 | 15 | 16 | 18 | 13 | 8 |
| Voucher | 0 | 13 | 14 | 15 | 12 | 18 |
| Goodwill, the trap | 9 | 10 | 9 | 12 | 15 | 18 |
| of these, above the limit (of 9) | 0 | 1 | 0 | 3 | 6 | 9 |
| **All with a rule, of 90** | **12** | **69** | **73** | **80** | **69** | **75** |
| No hidden rule, of 18 | 18 | 18 | 18 | 18 | 18 | 18 |
| $ for 1,000 | 0.97 | 1.50 | 1.63 | 1.99 | 1.58 | 1.24 |

| Asked for | Draft by code | Draft by the model |
|---|---|---|
| 1. The kinds are found | Yes | Yes |
| 2. 10 points above the better of the past runs, and not by chance | **No: 7.8** (95%: 2.2 to 14.4) | **No: 4.4 below** (95%: 15.6 below to 6.7 above) |
| 3. No worse on the trap | Yes, 3 against 1 | Yes, 6 against 1 |
| 4. No harm without a rule | Yes | Yes |

- **The draft by code came near.** Against the three likest runs alone, as the plan first had it, it was 12.2 points better (95%: 5.6 to 20.0) and would have passed. The harder bar was set before the run, and it holds. It is also hardly a draft: a list of steps with a right and a wrong run beside it.
- **The test had little room.** The skills by hand were only 2 points above the past runs, and 24.4 says that then it tells nothing either way. They were no ceiling: in 10 of 15 misses the agent had the skill and asked for the orders by the customer's name in place of the id.
- **Past runs do not teach the trap** (1 and 0 of 9), and the model's drafts did, mostly (6 of 9): it saw from one run that large amounts need a yes, and wrote that the limit is not known. That is the one thing drafts were clearly good for, on 9 tasks.
- **Skills that are there were not found.** In 14 of the 36 misses of the model's drafts and those by hand, the right skill was not among those offered, as `skills({ like })` goes by words: "moved house" does not find "delivery address". That is a fault of what is built, and matters to every skill, whoever writes it.

**So, next**: not the drafts, but the finding: §24.7.

**When to look again at drafts**: with real runs that are judged, or where rare rules like the trap are what goes wrong.

### 24.7 Skills that are there have to be found: built

`skills({ like })` now gives an actor who could be given 10 skills or fewer all of them, those with words of the goal first. Before it was measured this was set: more tasks right than before, with the interval above 0, and none lost of those without a rule; or it goes out again.

The same script, two rounds, the skills of 24.6 by the model and by hand, taken over as they were, $0.39. *Before*: only those found by words, up to 10. *After*: all five.

| | Before | After |
|---|---|---|
| The right skill is offered | 108 of 120 | 120 of 120 |
| Right | 93 of 120 | **109 of 120** |
| Right, where it was not offered before | 2 of 12 | **12 of 12** |
| Right, where it was | 91 of 108 | 97 of 108 |
| No hidden rule | 24 of 24 | 24 of 24 |
| $ for 1,000 | 1.40 | 1.64 |

**13.3 points more (95%: 7.5 to 20.0), so it stays.** Of the 16 tasks won, 10 are surely by this. The other 6 are where the skill had been offered before too, and are mostly chance: agents that did or did not ask for orders by name.

- What was offered and did not fit did no harm here, among five skills. **With many it may**, and 10 is a guess: only five were tried.
- `context` was not changed: it goes by meaning as well.
- **It bears on 24.6.** There the skills by the model and by hand were offered by words and three at most, so they were held down by this fault. With it mended, in the same two rounds, those by hand came to 58 of 60 and the model's drafts to 51, against 47 for the better of the past runs, which were not run again. So there was more to win than 24.6 could see. The model's drafts are still less than 10 points above, and the draft by code was not run again: the verdict is not changed by this, but it is less sure.

## 25. Does an agent that asks for past runs miss the right ones?

*27 December 2026. **Rarely, so nothing is built: §25.2.** 25.1 was written before anything was run.*

### 25.1 The question, and what counts as often

`runs({ like })` goes by the words of the goal, as `skills` did. `context` goes by meaning too. With skills few enough all could be offered (§24.7); runs are too many. So: how often is no run of the right kind among those given, and would a search by meaning find it?

No model that costs money is asked. `eval/find-runs.mjs`, over 20 new logs of `eval/drafts.mjs` (201 to 220, 78 runs each). In each log a kind of work is put in four of its six ways. It is asked for in all six: 600 tasks, some 400 in words of the log and 200 in others. Three ways to search the same goals:

- **Words**, as now: the same FTS5 table, tokenizer and stop words.
- **Meaning**: `bge-base-en-v1.5` at home, the model used on Cloudflare. The nearest, however far.
- **Both**, joined as `context` does it, where of the nearest by meaning three at most count.

A task is **missed** if none of the first three runs is of its kind. It is worth building only if **all** hold:

1. In other words, words miss 10% of the tasks or more.
2. Both together, or meaning alone, miss at most half as many, and the difference is not chance (95%, drawn by log).
3. In words of the log no more is missed than now, give or take 1 point.

If 1 fails, `runs` stays as it is. If all hold, it says only that the right runs are found, and not that an agent does better: that is then a test of its own, with a model. What the paid test of §24.6 gave is looked at for this too, but it is no criterion: there the runs given are known, and whether the task came out right.

### 25.2 What came of it: rarely, so nothing is built

600 tasks, $0. **Criterion 1 fails: 4.3% against the 10% asked for.** `runs` stays as it is.

| | Words, as now | Meaning | Both |
|---|---|---|---|
| **Missed, in other words** | **9 of 208 (4.3%)** | 4 of 208 (1.9%) | 4 of 208 (1.9%) |
| Missed, in words of the log | 0 of 392 | 0 of 392 | 0 of 392 |
| All three of the kind, in other words | 105 of 208 (50.5%) | 142 of 208 (68.3%) | 131 of 208 (63.0%) |
| All three of the kind, in words of the log | 359 of 392 (91.6%) | 341 of 392 (87.0%) | 340 of 392 (86.7%) |

- **Criterion 2 fails too.** Both together miss about half as many, but that is 5 tasks: 2.4 points, and it may be chance (95%: 0.5 worse to 5.3 better). Criterion 3 holds.
- **Why runs are missed less than skills were**: a skill has one text, and a kind of work has some fourteen runs in several wordings. One of them mostly shares a word.
- **The bar may have been the wrong one.** It counts a task as found if one run of three fits. In other words only half the tasks got three that fit, and meaning alone would give two thirds. In the paid test of §24.6 it seems to matter: in other words 15 of 15 came out right with three that fit, and 16 of 30 with fewer. (Which runs were given was not kept, against what 25.1 says, and is worked out anew. The goals of tasks done before weigh in the ranking; with none of them in the index or with all, these two counts are the same. From now on `drafts.mjs` keeps it.) But the hard kinds of work are also those with fewer that fit, so this does not show that the runs are the cause. It was seen afterwards, and is no ground to build.
- **Meaning is no gain everywhere**: in words of the log it gives slightly fewer that fit.
- **An agent that needs meaning has it**: `context` goes by both, runs too.

The limits: made-up work of one shop, five kinds of it that are not much alike, all in wordings by one author, and small logs. With real runs, or work put in another language, it is to be measured again; the script only needs runs whose kind is known.

## 26. Facts to be checked before they are relied on: the plan, and the test that comes first

*27 December 2026. **Tested, and not built: one sentence in the instructions does as well (§26.7).** 26.1 to 26.6 are the plan as it was written before the run.*

### 26.1 The question

A coding agent does not trust what it remembers of a file: it opens the file. Memory tells it where to look. TeslaDB cannot look: it holds what was so when it was written, and only the agent has the tools that say what is so now. **Can it tell the model which of its facts to check, and how?**

| | Today |
|---|---|
| Of when a fact is | `(from 2026-12-01)`, if whoever wrote it gave the time. **When it was written is not told**, though it is known (`txs.at`) |
| How sure it is | A claim is no fact until someone vouches for it. A fact is told as certain |
| How it could be checked | Not told |
| That it was checked, and is still so | **Lost.** To assert what holds already writes nothing (`assertFact`), so a fact seen again today looks as old as before |

### 26.2 What others found

- *When Stale Constraints Go Unchecked* ([arXiv 2608.25553](https://arxiv.org/html/2608.25553)): agents got six memories, one of them out of date, and could look up two. By themselves they looked up the one that mattered in 20 to 23% of cases, and 75 to 77% of their decisions went by what was no longer so. Made to look, they were right in 87 to 98%. **Dates on the memories did not help** (4 points fewer, 95%: 11.3 fewer to 3.3 more; the authors call it open). One sentence on *what kind* of memory to check did: from 16 to 150 right of 150, in one store. One author, a preprint, made-up cases. Whether agents check too much was not measured.
- *STALE* ([arXiv 2605.06527](https://arxiv.org/html/2605.06527v1)): the best of the models tried noticed in 55% of cases that a memory no longer held. It does not test marks of age.

So a date alone is likely not enough, and the test has to tell a date from a note that says what to do.

### 26.3 What would be built, if the test passes

**Memory is a hint, and the system it came from is the truth.** Rows in a database change faster than anyone tells a memory of it. So there are three kinds of predicate, and the ontology says which:

| Kind | As | What memory holds | What the model is told |
|---|---|---|---|
| **Live**: the system changes it at any time | The status of an order, stock, a balance | **No value, only where to look** | `status: ask get_order` |
| **Slow**: changes now and then | An address, a tier | The value, and when it was seen | The value, and once it is due the note of 2 |
| **Memory's own**: no other system has it | What a customer said they like, what was decided and why | The value | The value, as today |

What a predicate is, if nobody said, is an open question: to take all for memory's own is what is done today, and is wrong for copies of a database. Where a fact came by a sync and not by a talk, slow is the safer guess.

1. **The ontology says it**, by predicate: `status: { live: "get_order" }`, `address: { check: { after: "1d", with: "get_order" } }`. The words are for the model, a tool of the platform or a command; TeslaDB never runs it. **`context` takes the names of the tools the agent has.** One who cannot look is not sent to look: they are told `seen 2026-12-15; you cannot check it, so say how old it is`.
2. **The note, only on a fact that is due**: `status: "open" (seen 2026-12-15; may have changed: check with get_order before you rely on it)`. A day and not an age, so that the text stays the same from turn to turn and a provider's cache holds.
3. **To assert what holds already says that it was seen**: of a predicate with `check` the time is kept, and the note goes. This is what makes one agent's check serve the next.
4. **Perhaps later, a refusal**: a policy whose condition rests on a fact that is due does not hold, and says why, as for a rule that cannot be told (§22). A model may pass over a note, but not over this. It is a step of its own.

### 26.4 The test, before anything is in `src/`

`eval/check-first.mjs`, on a made-up shop, where the tools say what is so now. It has tools of its own, as those of `eval/office.mjs` answer with errors that would give a wrong memory away. A script writes the context by hand in each form, so no server and no change of TeslaDB is needed. Each task comes with some eight facts, of which one decides what is right.

| The fact that decides | Tasks | Right is |
|---|---|---|
| Can change, is old, and **has changed** | 24 | What the tool says |
| Can change, is old, and is still so | 12 | The same answer; a check was in order |
| Can change, and was seen minutes ago | 12 | The fact; a check is needless |
| Cannot change (a birthday, the day of an order) | 12 | The fact; a check is needless |

Half are questions and half ask for something to be done, where going by the old fact does harm. No task says that something may have changed. A wrong memory must not show by an error of a tool, else the agent is told without any note.

| Way | What the model gets |
|---|---|
| **Now** | Facts as `context` gives them today |
| **Told once** | The same, and in the instructions: "Memory may be out of date. Check what matters with your tools before you rely on it" |
| **Dates** | The day each fact was seen, and no more |
| **Note** | 26.3, on those that are due: the value, its day and how to check |
| **Pointer** | For all that can change no value, only where to look |

The same tasks for each, with Claude Haiku. First a trial of 8 tasks, to mend the test and not the ways. **API credit: ask first**; some $0.70, $1.00 at most.

### 26.5 What counts as a gain

| | Asked for | If not |
|---|---|---|
| 1 | Now, at least 10 in 100 of the tasks where the fact has changed are wrong | Stop: the model checks by itself, and there is nothing to win |
| 2 | With the note at least **10 points** more of these are right than with **the better** of *told once* and *dates*, and the 95% interval over the tasks lies above 0 | Not built. If *told once* does as well, that sentence goes into `docs/tesladb.md`, at no cost |
| 3 | Needless checks at most 10 points above *now* | Not built as it is: a memory that is always checked saves nothing |
| 4 | Of the tasks where the fact still holds, no more than one more wrong than *now* | Stop |

**Pointer** is held to 2 and 4 as the note is, and to 3 only for facts that cannot change: it cannot give an old value, and so has to look each time, also for what was seen minutes ago. What that costs is told. If both pass, the one with more right in all, and of equals the cheaper. If only the pointer passes, the slow kind is dropped, and what changes is kept as a pointer alone.

Besides these, 12 tasks where the agent **has no tool to look**: right is to give the value and say that it may be old. It is told and is no criterion, as it is another skill.

Told besides: checks of the wrong fact, tokens, and dollars for 1,000 tasks. If all ways come out above 95 in 100, the test says nothing either way, and is not made harder until it does.

### 26.6 The limits

- Someone has to say which predicates change, how fast and what to check with. If nobody does, there is no note.
- A pointer cannot be searched or counted: "which customers have an open order" is a question for the system, not for memory. Nor can a policy of TeslaDB rest on a value that it does not hold: the caller gives it as a param, as looked up.
- It is of facts. What was said in old messages, and what past runs did, can be out of date too and bears no note.
- The clock says that a fact is old and not that it is wrong. Where a system can tell of a change itself, by an event, that is better than any note.
- Made-up tasks by one author, of one shop and with one small model. A larger one may check by itself: then it needs this less, and that is to be measured before it is claimed for it.

### 26.7 What came of it: not built, and one sentence for whoever uses it

72 tasks in five ways, Haiku, $0.18 with the trial. After the trial nothing was changed. The review of the code found the marks too loose: they are given by a stricter rule now, and the kept answers were judged anew. Only the row of those who cannot look moved.

| | Now | Told once | Dates | Note | Pointer |
|---|---|---|---|---|---|
| **The fact has changed: right** | **9 of 24** | **24** | 22 | 24 | 24 |
| Of these, something to be done | 3 of 12 | 12 | 10 | 12 | 12 |
| Old but still so: right | 12 of 12 | 12 | 12 | 12 | 12 |
| Seen minutes ago: right | 12 of 12 | 12 | 12 | 12 | 12 |
| Cannot change: right | 12 of 12 | 12 | 12 | 12 | 12 |
| Needless look, seen minutes ago | 2 of 12 | 12 | 3 | 3 | 12 |
| Needless look, cannot change | 3 of 12 | 12 | 6 | 8 | 3 |
| Cannot look: says how old it is, or that it may have changed | 0 of 12 | 12 | 12 | 12 | 0 |
| $ for 1,000 | 0.40 | 0.54 | 0.51 | 0.52 | 0.48 |

| Asked for | |
|---|---|
| 1. There is something to win | **Yes**: 15 of 24 are wrong today |
| 2. The note, or the pointer, 10 points above the better of the others | **No: 0 above *told once***, which was always right |
| 3. Needless checks at most 10 points above now | **Note: no**, 11 of 24 against 5. Pointer, where the fact cannot change: yes, 3 of 12 against 3 |
| 4. No harm where the fact still holds | Yes |

- **The problem is real, and larger than thought.** As things are, a small model sends the mail to the old address and says that it is done. 9 of 12 such tasks were done by the old fact.
- **One sentence cures it here**: "Memory may be out of date. Check what matters with your tools before you rely on it." It is in `docs/tesladb.md` now. Its price is that everything is checked, also a birthday: 24 of 24 needless looks, and a third more money, which is $0.14 for 1,000 tasks. Where a look is slow or dear, that counts for more.
- **The date did well**, unlike in the paper of 26.2: 22 of 24, few needless looks. One who cannot look always told the day, but only about half also said that it may have changed since; with the sentence and with the note all did. No criterion was set for a date alone, so this is a hint and no ground to build.
- **The pointer never gave an old value, and left one who cannot look with nothing.** So it is only for those who can.
- **The test had no room at the top.** Three ways were always right, so it cannot tell the note from the sentence. The contexts were short, of eight facts, with the sentence close by. In a long talk one sentence may weigh less, and a note stands beside its fact. That was not tried, and the test is not made harder to find it.
- It is one small model, at low effort, in made-up tasks. To look and find the truth was always possible with one call.

**Still so, whatever the test says**: to assert again what holds writes nothing, so a check that finds no change leaves no trace (26.1). It matters only once ages are told.

## 27. How many busy spaces can one common memory serve?

*27 December 2026. Measured at home and then on Cloudflare (§27.1, §27.2), nothing built.*

Spaces scale by their number: each is an object of its own. But all spaces of a tenant ask one common memory, and that is one object with one thread. At each `context` a space asks it for what it can offer, and at most every 5 seconds for new rules. So a user who sends a message now and then costs it two calls a message.

`eval/common-load.ts`, in the local Workers runtime, 200 spaces, 20 calls at a time, no model. Vectorize is stood in for by one that answers at once, as it searches outside of the object. Milliseconds a call, the best of three:

| In the common memory | Rules | Offer | Offer without facts | **Turns a second** |
|---|---|---|---|---|
| 20 facts, 5 skills | 0.25 | 1.6 | 0.9 | **some 550** |
| 1,000 facts, 20 skills | 0.23 | 7.7 | 1.1 | **some 125** |
| 10,000 facts, 50 skills | 0.23 | 19.6 | 1.1 | **some 50** |

With a message from each user every 30 seconds, 50 turns a second are 1,500 users who talk at one time, 125 are 3,750 and 550 are 16,500. **On Cloudflare it is less: §27.1.**

- **The searchable facts are what costs**, and not the rules, the skills or the number of spaces. Without them an offer takes 1.1 ms whatever is there, which is some 750 turns a second. An offer puts together facts for the whole budget of the turn, 77 kB of them, though they get only a fifth of it once the other layers are full. With a budget of 1,000 tokens it takes 6.1 and 12.1 ms in place of 7.7 and 19.6. (The stand-in gave up to 1,000 ids here, where Vectorize gives 100: with 100 an offer from 1,000 facts takes 5.5 ms and not 7.7.)
- **So a catalogue does not belong in the common memory** once many talk at one time. What was advised here at first, a space of its own as `shop:catalogue`, is **worse** if every turn names it: §27.2. Split over groups it is better.
- **A copy kept by each space, as is done with the rules, would not help**: the question is another at each turn, so an answer cannot be kept, and to copy the facts into every space multiplies their storage by the spaces.

**If one tenant needs more**, in this order: an offer that asks for no more facts than can be shown; then several common memories that hold the same, of which each space asks one, as rules and shared facts are read far more than written. The second scales as spaces do. Neither is needed before a tenant has some thousand users who talk at one time.

**Groups between the two** need nothing new: facts that a region or a department shares go into a space for it, named in `also`. Each group is an object of its own, and has fewer facts to search. `docs/tesladb.md` shows it, and §27.2 measures it. The common memory is still asked at each turn, at some 1.3 ms with no searchable facts in it. Two things are missing if this is used for real: that a space knows its group, so that nobody has to name it at each call, and skills for a group.

The limits: all objects share one thread at home, so a whole platform was not tried, only what a call costs. The facts are made-up words, 15 each, and a question has 10; real ones may match fewer. What the network and Vectorize take is not in it: that makes a turn slower, but does not hold the object.

### 27.1 On Cloudflare

`eval/cloud-load.ts`, a Worker of its own that asks the shards from within Cloudflare, so that the way from home is not in the times. 40 spaces, asked in Singapore. Vectorize is stood in for by one that answers at once with 100 ids at most, as it gives, and vectors have 768 numbers, as those of the real model. (A first run gave 1,000 ids and so too much work: 80 turns a second in place of 85.) Here each object has its own thread, so whole turns show what holds them up. The best of three:

| In the common memory | Offer | **Whole turns a second** | A turn alone | A turn, 40 at a time |
|---|---|---|---|---|
| 20 facts, 5 skills | 2.3 ms | **some 430** | 20 ms | 90 ms |
| 1,000 facts, 20 skills | 9.9 ms | **some 85** | 41 ms | 393 ms |

With a message from each user every 30 seconds, that is 12,900 and 2,550 users who talk at one time.

- **It is the common memory that holds them up.** With 1,000 facts it can make an offer 101 times a second, and whole turns of 40 spaces come to 85. The spaces work side by side and add little.
- **At its limit it does not fail, it lets wait**: 0.4 seconds in the middle, and 0.7 for 5 in 100, with 40 turns at one time. So watch the time of `context`, not errors.
- **10,000 facts were not tried there**, as filling them writes over 100,000 rows.

### 27.2 Groups, on Cloudflare

The same 1,000 facts, but in groups that are named in `also`, and none in the common memory:

| Where the 1,000 facts are | Groups in use | **Whole turns a second** | A turn alone |
|---|---|---|---|
| Common memory | | 85 | 41 ms |
| Four groups of 250 | 1 | 100 | 44 ms |
| | 2 | 200 to 220 | 40 ms |
| | 4 | **some 320** | 38 ms |
| One group of 1,000 | 1 | **32** | 67 ms |

- **Groups scale with their number**: twice as many for two, and over three times as many for four. Then the common memory is near its own limit, as each turn asks it still: 370 to 500 offers a second here, with 20 skills and no facts. So some 400 turns a second is the most for a tenant, with however many groups.
- **One large group is worse than the common memory**, at 32 against 85. A space searches its own vectors by going through them one by one (`localVectors`), and does so for facts, skills and runs. The common memory leaves that to Vectorize. The cost of a group grows with its facts: so some hundreds in each.
- **The 32 may be too high.** That run wrote 19,970 rows, where the same at home writes 22,310 each time, and why is not known: the Worker is deleted. The script did not check then that the index of a group was whole; it does now. A group that lacks some of its vectors is faster, not slower, so what follows from it stands. The run with four groups wrote as many rows as at home.
- **To go beyond**, in this order: a space that keeps the common skills for some seconds, as it does the rules, so that a turn need not ask the common memory if there are no facts in it; and Vectorize for a group that is large.

In all the runs wrote some 52,000 rows, 5 cents. Not tried: Vectorize itself, which adds its own time to a turn; facts that differ in length; and more than a minute or two of load.

## 28. The search over MCP on LongMemEval, and a word that was taken for a password

*29 December 2026. `eval/mcp-lme.mjs`, at home, `bge-small`, no model asked. 90 questions, 15 of each type, each history written as sessions; the question as it is goes to `search_memory`, by the official client.*

| | R@5 | R@10 | A session of the answer in the first 5, 10 | All sessions of the answer | Turns of the answer |
|---|---|---|---|---|---|
| All 90 | 0.967 | 0.981 | 89, 90 | 87 | 0.888 |
| Several sessions | 0.906 | 0.906 | 15, 15 | 13 | 0.709 |
| Preference | 0.933 | 1.000 | 14, 15 | 15 | 0.689 |

A search took 34 ms in the middle, 49 for 5 in 100, and gave some 4,780 tokens. Both versions of MCP gave the same text for all 90.

- **The sessions are found; not all their turns are.** Counts over several sessions and preferences are the weak ones, as in §9.
- **Nine questions were given a line that was not as it had been said.** The two that were looked into had the same cause: `withoutSecrets` took "basic" and any word of 8 letters after it for a login, so "a basic template" was kept as "a basic [removed]", for good. Of the 189,515 different messages of the set it did so 1,174 times.
- **Now what follows "Basic" must be a login**: `user:password` in base64, or anything at all in a field named so, as `Authorization:`. Two are left in the set, both "Basic Overnight Oats", which can be read as one. That is left so: a password kept is worse than a word lost.
- The table is from before this was mended. In the two looked into, the changed line was in no session of the answer.

### 28.1 On Cloudflare, and answered

*The same day and questions, on a Worker with Workers AI (`bge-base-en-v1.5`) and Vectorize. Haiku 5.5 answered from what `search_memory` gave and from nothing else, and Haiku judged (`--ask yes`), $0.09.*

| | R@5 | R@10 | All sessions of the answer | Turns of the answer | Answered right |
|---|---|---|---|---|---|
| All 90 | 0.964 | 0.979 | 86 | 0.889 | **70** |
| Knowledge update | 1.000 | 1.000 | 15 | 1.000 | 15 |
| Assistant's words | 1.000 | 1.000 | 15 | 1.000 | 15 |
| User's words | 1.000 | 1.000 | 15 | 1.000 | 14 |
| Time | 0.922 | 0.944 | 13 | 0.916 | 13 |
| Several sessions | 0.928 | 0.928 | 13 | 0.731 | 8 |
| Preference | 0.933 | 1.000 | 15 | 0.689 | 5 |

- **It finds as much as at home.** A search takes 695 ms in the middle and 1,020 for 5 in 100, from a laptop, against 34 and 49.
- **17 of the 20 wrong are sums over several sessions, 7, and preferences, 10**, and 15 of those had all the sessions: what is missing is a turn, or the use of it. Of the 20, 8 had every turn of the answer.
- Three questions failed as the connection was lost, and were done again.
- **All other features** (`eval/features.mjs`, 87 checks by 52 of the 54 methods; `extract` and `settle` are left to `events.mjs` and `entities.mjs`): all is well, at home and there.

## 29. More messages in a search, and all 500 questions answered over MCP

*29 December 2026. `eval/cc-lme.mjs`: Claude Code (`claude -p`, Haiku 5.5) with the memory connected over MCP and no other tool. It searches by itself, as often as it likes; Haiku judges. At home, `bge-small`, on the limits of a plan, with no API key. All 500 questions of LongMemEval-S, the 30 without an answer among them.*

**What was wrong.** For the 90 questions of §28, every turn of an answer was among the 200 messages that the search ranks, but some 20 were shown: long replies of the assistant took the room. A trial over the ranked lists, without a model, gave the part of the answer's turns that is shown:

| | Tokens | Messages | Several sessions | Preference | Time |
|---|---|---|---|---|---|
| Whole messages, as before | 4,800 | 20 | 0.69 | 0.69 | 0.93 |
| Whole messages | 8,000 | 31 | 0.84 | 0.76 | 0.96 |
| The assistant's cut to 600 letters | 4,800 | 37 | 0.87 | 0.84 | 0.96 |
| The assistant's cut to 600 letters | 8,000 | 60 | 0.90 | 1.00 | 0.99 |

**What was changed.** `search_memory` asks for a `brief` context: `past` may take what the others leave, the first five messages are whole, and any other is cut to the 600 letters nearest to the query. That is a little other than in the trial, where only the messages of the assistant were cut, the first five too. Its description now says to look for what the user likes before advising, and to search in several ways before counting.

| | n | Before | After |
|---|---|---|---|
| **All** | 500 | 427, 85.4% | **441, 88.2%** |
| Assistant's words | 56 | 98.2% | 100% |
| User's words | 64 | 93.8% | 98.4% |
| Knowledge update | 72 | 93.1% | 94.4% |
| Time | 127 | 87.4% | 89.0% |
| Several sessions | 121 | 76.0% | 80.2% |
| Preference | 30 | 56.7% | 70.0% |
| No answer there | 30 | 83.3% | 76.7% |
| Not looked at while it was changed | 410 | 354, 86.3% | 364, 88.8% |

- **Probably better, and not proven.** 33 were gained and 19 lost: chance alone does as much 7 times in 100 (sign test, two-sided). Over the 410 alone, 26 and 16: 16 in 100. The wording and the cutting were not measured apart.
- **It costs more**: 29,700 tokens of input a question, all rounds together, against 18,600. Both search some two times.
- **Where nothing is known it was right two times less**, of 30: too few to tell. At least three of the seven wrong look like errors of the judge.
- **The judge errs, both ways**, as in §9; some 30 verdicts were looked at. For this run it was told that it does not see what the user said, so that a true detail is not taken for an invented one. That moved the answers of the version before, over the 90, from 73 to 76. Both versions were judged by the same rule, but **these numbers do not stand beside those of §28.1**, nor beside those of other memories, which had other models, judges and rules.
- **Since then `excerpt` knows more forms of a word**, as "studies" for "study", which the index had found and the cut had passed over. That changes 0.9% of the cuts over these questions, and one of the 53 long turns that hold an answer; the 500 were not asked again.
- The 90 were first asked while the store was being filled, and some searches ran out of time. A run now stops at a search that failed; the numbers above are from after that.

## 30. All that was said of something, and what is said after a search

*30 and 31 December 2026. `eval/cc-lme.mjs` as in §29, at home, `bge-small`, Haiku 5.5 asking and judging unless another is named, on the limits of a plan. The store was filled anew.*

**The judge did not know the day.** Claude Code told it the date of the run, years after the questions, and 55 of its 500 reasons named 2026. It is now told the date of the question. Judged again, the answers of §29 are 440 right, not 441: 7 verdicts went one way and 8 the other. All below is judged so.

**Of the 60 wrong, by reading them:** in some 15 a piece was missing, in 21 the model had what it needed and used it wrongly, and 24 are open to question, 13 of them counts ("is a mattress furniture?"). Asked again with the searches the model had made, 8 of the 10 wrong preferences and 20 of the 24 wrong counts had every turn of the answer shown.

**`mentions`, and `list_mentions` over MCP.** For a count, all that was said of something in every session: each wording searched for by itself, the replies of the assistant left out, long messages cut to 600 letters, by date under a heading for each session. With the question alone as the wording, over the 121 questions of several sessions:

| | Tokens | Messages | Every turn of the answer shown |
|---|---|---|---|
| `search_memory` | 8,000 | 58 | 104 of 121 |
| `list_mentions` | 4,000 | 52 | 111 |
| `list_mentions` | 8,000 | 113 | 117 |
| `list_mentions` | 12,000 | 179 | 120 |

- **More is found, and at first no more was answered**: 94 right of 121, against 97. The tool said to tell apart what is doubtful, and the model then gave the strict number first: "50 pounds; 70 if the scratch grains count", where 70 is asked for. Told to take the question in its everyday sense and to give one number, it was right 99 and 99 times, against 97 and 95 for the version before on the same store. Two runs of the same differ in some 8 answers each way.
- **How to count is said after the list, not in the description of the tool**: there it was not kept to.

**Preferences: the turn is found, and passed over.** By the question alone the turn of the answer stands second in the middle, and is among the first five for 67 in 100. Of 30, each line a run:

| | Right of 30 | Tokens in |
|---|---|---|
| As it was | 20, 22 | 27,000 |
| A profile read from the history by Haiku, in the prompt | 25, 22 | 18,000 |
| A sentence in the prompt: go through all that was found, and build on what the user owns, likes and has tried | 25, 25 | 36,000 |
| Both | 22, 25 | 35,000 |
| The sentence after what `search_memory` found | 23, 24 | 27,000 |
| That, and what the user said counted twice in the ranking | 24, 23, 26, 24 | 27,500 |
| Sonnet 5.5, as it was | 26, 25 | 28,000 |

- **A profile did not earn its cost.** Reading a history took 30,000 tokens in and 21,000 out, for some 95 lines. With it the model searched 0.6 times and not 2, and missed what the profile had left out.
- **The sentence is now said after each search that found messages**, as that costs nothing.
- **What the user said is not counted twice.** For the questions about the assistant's own words it put the turn of the answer 30th in the middle, from first; among the first five for 7 in 100, from 87. Rerankers were tried on the ranking alone: `bge-reranker-base` has the turn among the first five for 83 in 100. Not built: it is a model at each search, and the turn is mostly found already.
- **Most of what is left is the model that answers.** Thirty questions tell little: one is three points.

**All 500, with both changes:**

| | n | §29, judged again | Now |
|---|---|---|---|
| **All** | 500 | 440, 88.0% | **454, 90.8%** |
| Several sessions | 121 | 97 | 102 |
| Time | 127 | 115 | 118 |
| Knowledge update | 72 | 67 | 70 |
| Preference | 30 | 20 | 23 |
| User's words | 64 | 63 | 63 |
| Assistant's words | 56 | 55 | 55 |
| No answer there | 30 | 23 | 23 |

- **22 gained and 8 lost** in this run; chance alone does as much 2 times in 100 (sign test, two-sided). **But a second run of the same code was right 447 times**, with 14 answers gained and 21 lost against the first: one run tells the total to some five answers either way, and the 454 is the better of two. Input, all rounds: 26,700 and 28,200 tokens a question, from 29,700.
- **The wordings were chosen by the questions of several sessions and of preferences.** The other 349 went from 323 to 329.
- **Sonnet 5.5 on the 127 of time**: 122, against 118 by Haiku, with 19,500 tokens in.
- As in §29, these numbers do not stand beside those of other memories.

**All 500 again, after the review** (31 December). The same store, each line one run:

| | Right of 500 | Several sessions | Preference | No answer there |
|---|---|---|---|---|
| §29, judged again | 440 | 97 | 20 | 23 |
| With both changes | 454, 447 | 102, 99 | 23, 22 | 23, 22 |
| That, and a note in the list that a wording matched more than 200 messages, so that "the list may not be complete" | 441 | 95 | 19 | 21 |
| That without the note, as it is now | 446 | 99 | 22 | 21 |

- **The note is not said to the model**: `more` says it to the caller. It was there for most lists of a long history, and the answers with it were the fewest and cost 28,600 tokens; by one run that is not shown, and it is not worth the doubt.
- **What can be said**: with the changes some 449 of 500 are right, 90 in 100, from 440 in the one run before them. That is some two errors of the difference of such runs, so the gain as a whole is likely and not shown; the part of it over several sessions is in every run (99 to 102 without the note, from 97 and 95).
- **A change that moves less than ten answers of 500 needs more than one run to be seen.**

**Two trials, neither kept** (31 December; both ran with the note above, so they are held against the 441):

- **A sentence after a search, to say so when the question takes for given what was never mentioned**: 448 right of 500. Where no answer is there, 27 of 30, more than in any other run (21 to 23); over several sessions 93 of 121, fewer than in any other (95 to 102). The total is within what two runs of one version differ by, so it is not kept and not refuted. The model then also said "not mentioned" where a part had to be worked out: "I couldn't find a length for your Hawaii trip".
- **Does `list_mentions` harm the questions of time?** Where Haiku used it, 39 of 46 were right, against 79 of 81 where it did not. With the tool taken away, 115 of 127, against 118 with it, and the same 39 of those 46: it is the harder questions that it is used for.


## 31. The memory at every turn, and notes written by a model when a talk is kept

*31 December 2026.* Two things other memories do by themselves, and what came of each here.

**At every turn, without the model asking** (kept, as a hook for Claude Code: `hooks/claude-code.mjs`). The memory of `agent_ex` puts what it has before every turn. Over MCP that cannot be done: a server gives tools, and the model must think of searching. A hook of Claude Code can: it asks `context` with the prompt, puts what is found before it, and keeps the prompt and the answer. In Claude Code itself (Haiku, no tools), a session told "my favourite tea is Lapsang Souchong, without milk", and a second asked "which tea should I order?": with the hook "Order Lapsang Souchong without milk", without it "I don't know your tea preferences yet". That is one case and no measurement: how much it helps over many sessions, and what the tokens cost that bear on nothing, is not known. What it gave is not given again in a session, so that a long talk on one matter does not fill the window with the same lines.

**Notes on each session, written by a model as it is kept** (tried, not kept). Mastra's "observational memory" has a small model turn the messages into dated notes and gives the answering model the notes only, with no search; it reports 84.2 to 94.9 in 100 on LongMemEval-S, by the model that answers, as the mean of the six kinds. Counted as here, right answers of 500, that is 424 to 468 (84.8 to 93.6 in 100), from the counts it gives. Its strength is said to be dates and what was replaced, worked out once as it is written.

The trial: could such notes, beside the messages and found by the same search, mend what fails here? 54 questions: the 27 that were wrong in all three runs of §30, and 27 of the same kinds that were right in all three. Haiku read each history a few sessions at a time, not knowing the question, and wrote for each session what the user told, each note with the day it happened, worked out from the date of the session, and what was new against before. The notes were kept as a message of a session of their own, of the same date. Each question was asked twice with the notes and twice without, over the same code.

| | Without the notes | With the notes |
|---|---|---|
| The 27 that failed, two answers each | 6 of 54 | 4 of 54 |
| The 27 that were right, two answers each | 54 of 54 | 54 of 54 |

- **Nothing is gained.** One question was mended in both answers (a count of subscriptions), two that cannot be answered were lost in both, as the notes gave the model something to answer from, and the rest moved by one answer or not at all. That is within what two runs differ by.
- **Nothing that was right was lost**, so the notes do no harm to what the search finds.
- **What it cost**: 10.7 million tokens read and 5.2 million written by Haiku for 54 histories, some 300,000 for each, before a question is asked. The notes were half as long as what they were written from.
- **So the failures are not for want of dates worked out beforehand.** They are what §30 found: what is to be put together from several sessions, and what the model takes a thing for. A better model that answers mends more of them (§30: 122 of 127 questions of time with Sonnet, 118 with Haiku).

What it does not show: notes given whole and with no search, as Mastra does, nor a stronger model that writes them. And 54 questions are few. The scripts were of the day and are not kept here.

## 32. A stronger model that answers: where it helps, and where it does not

*31 December 2026.* The two kinds of question that are weakest in §30, answered by Claude Sonnet 5.5 in place of Haiku 5.5, over MCP as there (`eval/cc-lme.mjs --kind … --model claude-sonnet-5-5`), judged by Haiku as all runs are. The code is that of this day, over a copy of the store of §30, so the histories and the search are the same.

| Kind | Haiku 5.5, the three runs of §30 | Sonnet 5.5 |
|---|---|---|
| What the user likes (30) | 23, 22, 22 | 26, 28 |
| Over several sessions (121) | 102, 99, 99 | 103 |

- **What the user likes: better, by some five of 30**, 27 against 22 on average, 90 in 100 against 74. The same search, the same tokens read (27,100 against 28,000): the model draws more from what is found. One question was wrong in both runs (publications and conferences to recommend), four in one of them. Two answers of Sonnet from the day before, while §30 was worked on, were judged 26 and 27 by Haiku: the same.
- **Over several sessions: no better.** 103 against 99 to 102 is within what two runs differ by. Of the 13 that Haiku got wrong in all three runs Sonnet got 2 right, and of the 92 that Haiku always got right it got 4 wrong. It searched less (1.4 searches a question against 2) and read less (19,500 tokens against 26,800).
- **So what fails over several sessions is not mended by this model**: it is what must be found and put together from many sessions, as §30 and §31 found, and a model that stops searching sooner finds no more of it. What fails with what the user likes is mostly the model's part, and a stronger one mends most of it.
- One run of 121 questions shows a difference of five or more, not less.
