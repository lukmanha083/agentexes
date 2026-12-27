# RAVM — Library Conventions and Typing Sketch (M4)

**Date:** 16 December 2026 · **Status:** conventions for the standard library of milestone M4; the types shown are a sketch, not the language design

The standard library is written in RASM first and in the source language later (specification D17). What it fixes in RASM (how a call is shaped, how callbacks are passed, how a value of a custom type looks as a term) is what the language will have to give types to. This document chooses those shapes so that a language typed in the manner of Rust (D16) can do so without wrapping or rewriting the library.

It answers four questions and no more: how terms stand for typed values (§2), how errors are reported (§3), how actors talk (§4), and how callbacks are passed (§5). Syntax, inference, traits in full, capabilities in types and the compiler are left to the language design, which is written after M4.

The type notation is Rust's, used loosely. Nothing here is checked by a compiler yet: in RASM the conventions are kept by hand and by tests.

## 1. What the VM gives

The conventions are built on these facts (contracts 04 and 05):

| Fact | Consequence here |
|---|---|
| `RECEIVE` takes the oldest message; `RECEIVE_REF` takes the oldest message that is a tuple with a given reference at index 1. There is no receive by pattern | A reply is a tuple with its reference at index 1 (§4.2) |
| `{'DOWN', Ref, Pid, Reason}` has its reference at index 1 too | One reference can wait for a reply and for the death of who should send it (§4.2) |
| Every receive ends the turn, and a turn's sends happen at its commit | A call is always two turns of the caller; a reply sent and a state change made in one turn are committed together (§4.4) |
| A function is called by a static reference (`CALL`, `CALL_EXT`) or through a closure (`CALL_CLOSURE`). There is no call by module and function name | Callbacks are closures (§5) |
| Types are erased when a module is compiled (D16); terms carry only their own kind | A value of a custom type must be told apart by its shape (§2) |
| Integers are checked `i64`; terms are immutable and collected | The language needs no ownership, borrowing or lifetimes |

## 2. Terms for typed values

| Type | Term | Example |
|---|---|---|
| `i64`, `f64` | Integer, Float | `42` |
| `bool` | The atoms `true`, `false` | |
| `()` | The atom `ok` | |
| `Atom`, `Binary`, `Pid<M>`, `Ref` | The term of that kind | |
| A tuple `(A, B)` | A tuple without a tag | `{1, 2}` |
| `List<T>`, `Map<K, V>` | List, Map | |
| A struct `Point { x, y }` | A tuple whose element 0 is the struct's name as an atom, then the fields in the order declared | `{point, 1, 2}` |
| An enum variant without fields, `Colour::Red` | The variant's name as an atom | `red` |
| An enum variant with fields, `Shape::Circle(r)` | A tuple whose element 0 is the variant's name, then the fields | `{circle, 5}` |
| `Option<T>` | `none`, `{some, T}` | |
| `Result<T, E>` | `{ok, T}`, `{error, E}` | |
| A closure `fn(A) -> B` | A Closure | |
| `Term` | Any term: the type of what is not known statically (an exit reason, a message from outside) | |

Rules that follow:

- **Names are written in snake case** as atoms: `Shape::BigCircle` is `big_circle`. The type's own name is not part of a variant's term: types are erased, and the compiler knows which enum it is matching.
- **The variants of one enum have different names**, and so different terms. Two enums may use the same name; a value is only ever matched against the type it has.
- **`Result<(), E>` is `{ok, ok}` and `{error, E}`**, with no special case. A library function that has nothing to return returns `ok`.
- **A message is an enum** (§4.1), so every message is an atom or a tuple with an atom at index 0.
- **Some names mean something to the VM or to the library** and are not free:

| Name | Where it is not used | Why |
|---|---|---|
| `reply`, `host_reply` | As a variant of a message type | `{reply, Ref, _}` is the answer to a call and is not given to `handle` (§4.3); `{host_reply, Ref, _}` is the VM's answer to a host call |
| `normal`, `kill` | As an exit reason, unless that meaning is wanted | `normal` is the quiet reason, and `kill` cannot be trapped (contract 05 §4) |

`'DOWN'` and `'EXIT'` cannot collide: a name in snake case is never such an atom.

A struct is a tuple and not a map because `GET_ELEMENT` with a fixed index is one cheap instruction and a map lookup is not. Maps are for data whose keys are data.

## 3. Errors

Three ways for a function to fail, each with one use:

| Way | Used for | In the language |
|---|---|---|
| Return `{error, E}` | What the caller is expected to handle: a missing key, a timeout, a server that is gone | `Result<T, E>` and `?` |
| Raise class `error` | A broken promise of the program: a wrong argument, an impossible state. Nothing in the library catches it; the actor ends and its supervisor acts | `panic!` |
| Raise class `exit` | Ending the actor on purpose with a reason its links and monitors are told | `exit(reason)` |

The class `throw` is not used by the library, and the language has no construct that produces it: control flow by exception is what `Result` replaces.

The library has no handlers (`handler` regions in RASM): it never turns a raise into a result. Nor does it undo what it did before a raise: a caller that catches a raise out of `call` or `start_link` keeps the monitor, the link or the child that was made up to there, where a turn that is left to abort keeps nothing. A callback of the user that raises ends its actor, and who is linked with the actor or monitors it is told. After a raise of class `error` the turn it was in is aborted and leaves nothing (§4.4); after one of class `exit` it commits, so what the actor did before it chose to end stays (contract 05 §2.5).

A function says in its documentation which of its failures are results. A function over collections that is given the wrong kind of term raises `badarg` as an instruction would.

## 4. Actors and messages

### 4.1 One message type for each actor

An actor has one message type, an enum. Its Pid is typed by it: only a `Pid<M>` can be sent an `M`. So an actor's interface is its message type and nothing else.

```rust
enum CounterMsg {
    Add(i64),                 // {add, 5}
    Get(ReplyTo<i64>),        // {get, {reply_to, Pid, Ref}}
    Stop,                     // stop
}
```

There are no separate "call" and "cast" messages as in BEAM's `gen_server`. A message that wants an answer carries where the answer goes (§4.2); one that does not is just sent. This is what lets each request have its own reply type with nothing but generics: the reply type is the parameter of the `ReplyTo` in that variant. A scheme with one `handle_call` for all requests needs the reply type to depend on the request's value, which a type system like Rust's does not express.

### 4.2 A call

`ReplyTo<T>` is a struct: `{reply_to, Pid, Ref}`. Its fields are not readable: the only thing done with one is to `reply` to it, so that no other message can carry its reference at index 1 and be taken for the answer. The reply to it is the message `{reply, Ref, Value}`, which has its reference at index 1, so the caller takes it with `RECEIVE_REF` whatever else is in its mailbox.

```rust
fn call<M, T>(to: Pid<M>, request: fn(ReplyTo<T>) -> M, timeout: Timeout)
    -> Result<T, CallError>;

enum CallError { Timeout, Down(Term) }     // timeout, {down, Reason}

fn reply<T>(to: ReplyTo<T>, value: T);      // sends {reply, Ref, Value}
```

What `call` does, in the caller's turns:

1. `Ref = MONITOR(to)`. The message `request({reply_to, self, Ref})` is sent to `to`. `RECEIVE_REF(Ref, timeout)` ends the turn: the monitor and the message exist from this commit.
2. The next turn starts with one of three things, and in each the monitor is given up with `DEMONITOR(Ref)`:

| The turn starts with | `call` returns |
|---|---|
| `{reply, Ref, Value}` | `{ok, Value}` |
| `{'DOWN', Ref, Pid, Reason}`: the actor ended and no reply was there before, or it did not exist (`noproc`) | `{error, {down, Reason}}` |
| The timeout | `{error, timeout}` |

The reference of the monitor is the reference of the call: one `RECEIVE_REF` waits for the answer and for the death of who should give it, which is what makes "the server died" an error at once instead of a timeout. `to` may be an Atom, a name: it is looked up with `WHEREIS` before the call, and a name nobody holds gives `{error, {down, noproc}}`. The three functions are the module `call`: `call:call/3`, `call:reply/2` and `call:discard/0` (§4.3).

Neither error says that the request was not handled. After a timeout the server may still handle it. And `{error, {down, _}}` can follow a request the server did handle and answer: between shards a reply that arrives at a full mailbox is dropped, while the `'DOWN'` is never refused (contract 05 C4, C5), and a reply can be rejected by the receiving shard's decoder (contract 05 §8.1). So a caller that tries again after either error may have its request handled twice; a request for which that matters carries what lets the server recognise the repeat.

`Timeout` is `infinity` or a number of milliseconds from 0 to 2³²−1, as `RECEIVE` takes it.

### 4.3 Messages nobody waits for

After a call has returned, messages with its reference can still arrive, and nothing can take them back:

- the reply, after a timeout;
- the `'DOWN'`, whenever the actor ends before the `DEMONITOR` is committed: after it replied, or after the timeout. For an actor that ends right after it answers (a task, a child whose `init` gave an error) the `'DOWN'` always follows the reply, when the reply was not lost between shards (§4.2). In one shard it is in the mailbox before the caller runs again, since an exit and all it tells is one step to the actors (contract 05 §4.10). `task:wait` and `start_link` therefore take it away after such a reply, with one more turn that does not wait (`RECEIVE_REF` on the reference with a timeout of 0): otherwise an actor that runs many tasks would fill its own mailbox with them.

A call does not use a further turn to look for them: an actor that was called usually lives on, and nothing follows its reply. Instead, whoever takes the oldest message sorts what it gets by its shape:

| The message | What a loop of the library does with it |
|---|---|
| `{reply, Ref, Value}`, `{'DOWN', Ref, Pid, Reason}`, `{'EXIT', Pid, Reason}` | Gives it to `other` (§5.2). The loop cannot know which references its actor still waits on or which monitors it holds, so it does not decide what is stale: `other` does, and drops what it does not know |
| `{upgrade, Release}` | Takes it itself: the actor goes to that release (§5.5). No `M` has this shape |
| Anything else | Gives it to `handle` as a message of the actor's type |

In the language the receive of the oldest message does this sorting, and gives:

```rust
enum Received<M> {
    Message(M),
    Reply(Ref, Term),                // {reply, Ref, Value}: late, or of a task not waited for
    Down(Ref, Pid<Term>, Term),      // {'DOWN', Ref, Pid, Reason}, as the VM sends it
    Exit(Pid<Term>, Term),           // {'EXIT', Pid, Reason}, when trapping exits
}
```

`Received` is a typed view of the message and not a term of its own: nothing is built, and the rule of §2 for variants does not apply to it. `Down` and `Exit` match the VM's terms `{'DOWN', …}` and `{'EXIT', …}` as they are, `Reply` matches `{reply, Ref, Value}`, and `Message` matches the message itself with no wrapper. What `other` is given in RASM is that message, unchanged.

Three things to know about this:

- **Stray messages count for the mailbox** (contract 05 C23). An actor that only ever calls, and never takes the oldest message, keeps the ones it gets; `call:discard/0` is for such an actor: it takes messages with a timeout of 0 until none is left, a turn for each, and drops them. And a reply is an ordinary message: sent to a full mailbox, it aborts the turn of the server that sent it (contract 05 §3.5), like any send.
- **`{host_reply, Ref, Result}`** (M8) is waited for by its reference like a reply, and a late one is sorted out like a reply. It is added to this table with host calls.
- **A term that is none of these and is not an `M`** can only come from a sender without types: hand-written RASM, or the outside before it is checked at the gateway. What the language's receive does with it is for the language design; a handler in RASM has a last case that decides.

### 4.4 What a turn means for a server

A server's handler runs in the turn its message started. A reply it sends, the messages it sends to others, and its new state are committed together when it next receives: a caller never holds a reply to a change that was lost. If the handler fails, none of them happened, and the caller's monitor tells it (§4.2).

It also means a handler cannot call another actor and stay in its turn: `call` contains a receive. A server that must ask another one either does so with `call`, accepting that its turn ends there and what it did before is committed, or sends the request on with the caller's `ReplyTo` and lets the other answer.

### 4.5 Starting an actor and knowing that it started

`SPAWN` gives a Pid at once and says nothing of whether the child's set-up worked. Where that matters (a supervisor starting children in order) the start is a call in the other direction. The reference the parent waits on has to be a monitor's, so that a child that dies in its set-up is noticed at once (§4.2), and a monitor's reference exists only once the child is spawned. So the child is given it in a message:

1. The parent spawns the child with `SPAWN_MONITOR`, which gives `{Pid, Ref}`, links to it with `LINK`, sends it `{reply_to, self, Ref}`, and waits with `RECEIVE_REF(Ref, timeout)`. Spawn, link and message are committed together, and nobody else knows the Pid yet, so that message is the first in the child's mailbox.
2. The child takes it with `RECEIVE`, runs its `init`, and answers `{reply, Ref, {ok, Pid}}` or `{reply, Ref, {error, Reason}}`; after an error it ends normally.
3. The parent's next turn starts with one of these:

| The turn starts with | The parent does | `start_link` returns |
|---|---|---|
| `{reply, Ref, {ok, Pid}}` | `DEMONITOR(Ref)`; the link stays | `{ok, Pid}` |
| `{reply, Ref, {error, Reason}}` | `DEMONITOR(Ref)`, `UNLINK(Pid)` | `{error, {init, Reason}}` |
| `{'DOWN', Ref, Pid, Reason}`: the child raised in `init` | Nothing: the monitor and the link are gone | `{error, {down, Reason}}` |
| The timeout | `DEMONITOR(Ref)`, `UNLINK(Pid)`, `EXIT_SIGNAL(Pid, kill)`, in this order | `{error, timeout}` |

The order in the last row matters: effects are applied in the order they were made, and a parent still linked with a child it kills would be told `killed` over the link and end with it. Until that turn commits the child is alive: an `init` that finished just too late has run, and what it sent is sent. And if that turn is aborted, after `start_link` returned (the parent raises an `error`, or a check at its commit fails), none of the three happened: the child is still linked, so the parent's exit reaches it and ends it, unless it traps exits or the reason is `normal`.

```rust
fn start_link<A, M, S>(spec: Server<A, M, S>, arg: A, timeout: Timeout)
    -> Result<Pid<M>, StartError>;

fn start_link<A, M, S>(name: Atom, spec: Server<A, M, S>, arg: A, timeout: Timeout)
    -> Result<Pid<M>, StartError>;

enum StartError {
    Init(Term),                  // {init, Reason}
    Timeout,                     // timeout
    Down(Term),                  // {down, Reason}
    AlreadyStarted(Pid<Term>),   // {already_started, Pid}
}
```

With a name, the parent gives the child the name in the turn that spawns it (`REGISTER`), so the child holds it before its `init` runs and loses it when it ends. If somebody holds the name already, nothing is spawned and the result is `{error, {already_started, Pid}}` with who holds it. The look and the spawn are one turn of the parent, but another actor's commit can take the name in between, when that turn is cut. Then the parent ends in one of two ways (contract 05 §6): with the error `badarg` raised by `REGISTER`, if the name was taken before that instruction, or with its turn aborted at the commit, if after.

A child that raises in `init` takes a parent that does not trap exits with it, as a link should. A parent that traps exits (a supervisor) learns of it from the `'DOWN'`, and finds in its mailbox afterwards the `'EXIT'` of a Pid it never got as a child; after an `init` that gave an error, an `'EXIT'` with `normal` (the `'DOWN'` that follows the reply is taken away by `start_link`, §4.3). So an actor that traps exits ignores the `'EXIT'` and the `'DOWN'` of a Pid or reference it does not know.

`start_link` is the only form in M4: an actor that is not linked to who started it has nobody to end it.

The first message costs the child one turn. An instruction that hands a child the reference of its spawner's monitor would save it; that is a change to contract 05 and is not proposed here.

## 5. Callbacks

### 5.1 A record of closures

A module of callbacks is passed as a struct whose fields are closures. There is no instruction that calls a function by a module's name, and none is added: a closure is checked when it is called (`badfun`, `badarity`), is a term like any other (it can be an argument of a spawn, part of a state, and stored), and is what a compiler produces for a function value anyway.

In the language this is how a trait is passed when it is not known statically, a table of functions. A compiler that knows the implementation may call the functions directly instead; the library does not depend on which.

A closure names its module by hash (contract 02 §5.2), so a server keeps running the code it was started with. Replacing it while it runs is `code_change` (§5.5), which gives a new record; the record is a field of the loop's state so that it can.

### 5.2 `server`

```rust
struct Server<A, M, S> {                    // {server, Init, Handle, Other, Terminate}
    init:      fn(A) -> Result<S, Term>,
    handle:    fn(M, S) -> Next<S>,
    other:     fn(Received<M>, S) -> Next<S>,
    terminate: fn(Term, S),
}

enum Next<S> { Continue(S), Stop(Term, S) }  // {continue, S}, {stop, Reason, S}
```

- `init` runs in the new actor. `{error, Reason}` is given to who started it (§4.5).
- A callback that returns what is not of its type (an `init` that gives neither `{ok, S}` nor `{error, Reason}`, a `handle` or `other` that gives no `Next`) ends the actor with the error `{bad_return, Value}`: a broken promise (§3).
- `handle` gets every message that is not sorted out before it (§4.3), with the state, and gives the next state. It answers a request by calling `reply` whenever it wants: in the same turn, or later after keeping the `ReplyTo` in its state. A request it never answers ends for its caller with the timeout, or with `'DOWN'` when the server ends.
- `other` gets the replies, `'DOWN'` and `'EXIT'` messages that reach the loop, in the shapes of §4.3. The library has two ready ones: `server:ignore/2` drops them all, and `server:stop_on_exit/2` drops replies and `'DOWN'`s and turns an `'EXIT'` into `Stop` with its reason, unless the reason is `normal`: an actor it is linked with that ended normally is no reason to stop (§4.5). (In RASM a closure is made of a function of its own module only, so a record names them through a function of two lines that calls them.) A server that starts a task and goes back to its loop instead of waiting gets the task's result here, as the reply with the task's reference.
- `terminate` runs when `handle` or `other` returned `Stop`, in the same turn, and what it does is committed with that turn. It runs in no other case: not when a callback raises (after an `error` the turn leaves nothing, so nothing it did could stay; a callback that wants `terminate` returns `Stop` instead of raising `exit`), not when the actor is killed or ends at a limit (contract 05 §1.4), and not when an exit signal ends an actor that does not trap exits.

After `Stop(Reason, S)` and `terminate` the actor ends with `exit` and that reason. With `normal` its links are left alone (those that trap exits get the message); any other reason ends them or is given to them.

A server that has something to clean up when it is told to stop therefore traps exits and passes `server:stop_on_exit/2` or its own `other`. One that does not is ended at once by the signal, without `terminate`.

### 5.3 `supervisor`

A child is described by data and one closure:

```rust
struct Child {                               // {child, Id, Start, Restart, Shutdown}
    id:       Atom,
    start:    fn() -> Result<Pid<Term>, Term>,   // calls a start_link
    restart:  Restart,                       // permanent, transient, temporary
    shutdown: Shutdown,                      // kill, or {wait, Milliseconds}
}

struct Supervisor {                          // {supervisor, Strategy, Intensity, Period, Children}
    strategy:  Strategy,                     // one_for_one, one_for_all, rest_for_one
    intensity: i64,                          // restarts allowed ...               from 0
    period:    i64,                          // ... within this many milliseconds  from 1 to 2^32 - 1
    children:  List<Child>,                  // in the order they are started; no two with one id
}

fn supervisor::start_link(spec: Supervisor, timeout: Timeout) -> Result<Pid<Term>, StartError>;
fn supervisor::start_link(name: Atom, spec: Supervisor, timeout: Timeout) -> Result<Pid<Term>, StartError>;
fn supervisor::children(supervisor: Pid<Term> | Atom, timeout: Timeout) -> Result<List<(Atom, Option<Pid<Term>>)>, CallError>;
```

A `Supervisor` or a `Child` that is not of these shapes raises `badarg` in who calls `start_link`, before anything is started. Of a `start` only that it is a closure is seen (§5.1): one that takes arguments raises `badarity` when it is called, in the supervisor.

`start` runs in the supervisor's actor, so the link of `start_link` is with the supervisor. A supervisor traps exits. To stop a child it sends it the exit signal `shutdown`: with `{wait, Milliseconds}` it then waits that long for the child to end and kills it if it has not, which gives a child that traps exits the time for its `terminate` (§5.2); with `kill` it kills at once. A supervisor's children have different message types, so it holds them as `Pid<Term>`: it only links, signals and restarts them and never sends them a message of theirs. A supervisor is itself started with a `start_link` and can be a child.

A supervisor is a `server` (§5.2), so everything of §4.5 holds for its `start_link`. What it does:

- **Start.** It starts its children in their order, each when the one before has started. If one does not start, those before it are stopped, last first, and `start_link` gives `{error, {init, {start, Id, Reason}}}`, where `Reason` is what the child's `start` gave as its error, `{bad_return, Value}` if it gave neither result.
- **When a child ends.** A `permanent` child is started again. A `transient` one is, unless it ended with `normal` or `shutdown`; then it stays in the list without an actor. A `temporary` one never is, and leaves the list. With the child that is started again go those the strategy names: none (`one_for_one`), all the others (`one_for_all`), or those behind it in the list (`rest_for_one`). They are stopped, last first, and then started in their order. Of those, a `temporary` child is stopped and leaves the list; any other is started whatever its restart type says, also a `transient` one that had no actor.
- **Intensity.** Every time a child is to be started again counts as one restart, whatever the strategy takes with it; and once more each time that start fails and is tried again. That try is a message of the supervisor to itself (`{retry, Ref, Id}`): it comes at once, but behind what was in the mailbox already, so the end of the parent stops a supervisor whose child never starts, and what the failed start did is committed first (an actor it gave up is ended and holds its name no more). When there have been `intensity` restarts within the last `period` milliseconds and one more is due, the supervisor stops its children and ends with the reason `too_many_restarts`. The shard's time cannot be read, so a supervisor cannot keep the times of its restarts: it counts them, and each is forgotten by a timer of its own (§5.4) after `period`, which sends it `{forget, Ref}` with a reference only the supervisor has. A timer whose send is refused (§5.4), because the supervisor's mailbox is full, forgets nothing: that restart counts until the supervisor ends. So a supervisor has at most `intensity` timers.
- **Stopping a child.** The supervisor monitors the child, sends the signal and waits for the `'DOWN'`. The link is kept meanwhile: a supervisor that is lost with its shard while it waits takes the child with it, also a child of another shard that the signal has not reached, since the signal of a volatile actor is lost with its shard (contract 08 §2.3) and the link is not. The `'EXIT'` that comes with the child's end is taken later, and dropped as that of an actor the supervisor no longer knows.
- **An `'EXIT'` of a child that lives.** An exit signal a child sends its supervisor looks like the `'EXIT'` of its end. The supervisor therefore monitors a child whose `'EXIT'` it gets and takes the `'DOWN'` with a timeout of 0 (one more turn): if none is there, the child lives, and the `'EXIT'` is dropped. That holds of a child of the supervisor's own shard. The `'DOWN'` of a child of another shard (contract 08 §4) takes the way there and back, so the supervisor keeps the monitor, one for a child, with the reason of its last `'EXIT'`, and goes on with its other messages: the `'DOWN'` that comes says the child has ended, with that reason if it had ended before the monitor was there (`noproc`) and with the reason of the `'DOWN'` if it ended later. A child that lives keeps the supervisor's monitor until it ends, and is started again once then: also one of the supervisor's own shard that has given up its link since, of whose end the supervisor would not learn otherwise.
- **Its own end.** The actor that called `start_link` is its parent. When the parent ends, or sends it an exit signal, the supervisor stops its children, last first, and ends with that reason. So a tree is stopped by the signal `shutdown` to its root, and a supervisor that is a child is given a `{wait, Milliseconds}` long enough for its own children's. An `'EXIT'` of anybody else it does not know, and every message it does not know, is dropped.
- **A `start` that raises.** The library has no handlers (§4.5): the supervisor ends with that error, and its children with it over their links, without the order and the waits of a stop. A `start` gives its error as `{error, Reason}`.
- **A `start` that waits.** While a `start` waits, the supervisor handles nothing. So a `start` gives its `start_link` a time: with `infinity` and an `init` that never returns, the supervisor does not stop when its parent ends.

A supervisor that is killed cannot stop its children: they get its exit signal over their links, and one that traps exits and ignores it lives on without a supervisor. A child it was stopping at that moment has no link any more, only the `shutdown` it was sent: if that child ignores it, nothing kills it after its wait. A child that traps exits therefore stops on an `'EXIT'` (`server::stop_on_exit`).

`children` gives each child's id and its actor, in the list's order.

### 5.4 `task` and `timer`

```rust
fn task::start<T>(work: fn() -> T) -> Task<T>;               // {task, Pid, Ref}
fn task::wait<T>(task: Task<T>, timeout: Timeout) -> Result<T, CallError>;
fn task::wait_all<T>(tasks: List<Task<T>>, timeout: Timeout) -> List<Result<T, CallError>>;

fn timer::send_after<M>(to: Pid<M>, message: M, after: i64) -> Timer;   // {timer, Pid}
fn timer::send_every<M>(to: Pid<M>, message: M, every: i64) -> Timer;
fn timer::cancel(timer: Timer);
```

A task is started as in §4.5, without the link: spawned with a monitor, and sent the `ReplyTo` that carries the monitor's reference as its first message. Its result is the reply, so `wait` is step 2 of §4.2, with one difference: after a timeout it also kills the task. A task is waited for once, by the actor that started it (the reply and the monitor are that actor's), and by `wait` only if its actor takes no oldest message in between: a loop would get the reply first (§5.2). The kill takes effect when the turn in which `wait` returned commits; until then the task runs and what it commits stays. If that turn is aborted (the waiter raises an `error`, or a check at its commit fails), the kill never happens, and the task, which has no link, runs to its end with nobody waiting: so a timeout does not promise that the work stopped, only that the waiter asked for it. A task whose `work` raises gives `{error, {down, Reason}}` through the monitor; no handler is needed for that. `work` is a closure without arguments that has captured what it needs. `wait_all` waits for each task of a list in its order and gives the results in that order; its timeout is that of each wait and not of them all, because the shard's time cannot be read and so what is left of a time cannot be known. The tasks run side by side, so a wait behind a long one mostly finds its answer already there.

A timer is an actor that waits with a receive timeout and then sends, one actor for each timer: `after` is milliseconds in the range of a `Timeout`, `every` the same from 1, and anything else raises `badarg` in who asks. The timer monitors `to` and waits for the time and for the `'DOWN'` with that one reference, so a timer of either kind ends, and sends nothing, when `to` has ended. `send_every` measures each interval from the send before it, and sends until it is cancelled or `to` no longer exists. Timers become due in the order of their times, and those of one time in the order of their actors' Pids (contract 05 §3.4); but a timer sends in the turn its time starts, and that turn is as long as its message is large, so a timer with a large message can send after one that was due later. Only timers with messages of one size, started by one actor, send in the order in which they are due. A timer whose send is refused ends as any sender does (`mailbox_full`, contract 05 §3.5), and a `send_every` then sends no more; nobody is told. `cancel` ends the timer's actor with an exit signal, which like every effect is applied when the turn that called `cancel` commits: until then the timer goes on and may send again, what it sent stays sent, and if that turn is aborted the timer was not cancelled. So who cancels may still get messages from it afterwards.

### 5.5 An upgrade

A server goes to another release (specification §11) when its loop takes `{upgrade, Release}`: a message like any other, so between two of the actor's messages, after those that were in its mailbox before it. The loop runs `REBIND` (contract 05 §10.1) and then the sixth field of its record, if it has one:

```rust
struct Server<A, M, S> {                    // {server, Init, Handle, Other, Terminate, CodeChange}
    …
    code_change: fn(i64, S) -> Result<(Server<A, N, T>, T), Term>,   // {ok, Server, T} | {error, Reason}
}
```

- **`code_change(from, state)`** is called once the actor is of the new release, with the number of the release it came from. It is a closure of the old module, as the whole record is; what makes it reach the new code is that it calls its module **by name** (`CALL_EXT`, which is resolved through the actor's release), and that function, of the new module, gives the new record and the state as the new code wants it. The record and the state it gives are the server from the next message on, in the same turn.
- **A `code_change` that fails leaves the server as it was**: one that raises, gives `{error, Reason}` or anything that is no `{ok, Server, T}` with a record. The actor is bound to the release it came from again, in the same turn, with the state and the record it had; nobody is told, and the next `{upgrade, Release}` tries again. What a handler cannot catch (contract 05 §1.4: the limits of a turn or of the actor's memory) ends the actor as in any callback.
- **`code_change` should not wait for a message.** A receive ends the turn, and the commit of that turn makes the new release the actor's (contract 05 §10.1: it goes below it no more). If `code_change` fails after that, the server keeps the state and the record it had, as after any failure, but is of the new release, as a server of five fields would be.
- **A record of five fields** has no `code_change`: the actor goes to the release, and its closures run on as they are. What they call by name is of the new release.
- **A `Release` the actor cannot go to** (one the shard was not declared, one below the actor's own, a term that is no number) leaves the server as it was, of the release it was of.
- **The release the actor is of already** is one it can go to: `code_change` is called again, with that number for the release it came from, so it must take a state that is already of the new shape.
- **A supervisor** is a server of five fields. Once it is of a release, the children it starts are of it (a child is bound as its spawner is), and a `start` that calls its module by name starts what that release has. The children it has are not touched: each goes when it is asked. Its specification is not changed by an upgrade.
- **An actor that waits for a reply** inside a callback (`call`) takes that reply by its reference; the upgrade stays in its mailbox until the loop takes it.

Who sends the message is the host of the shard, or any actor (from outside, the key that may do everything alone: contract 09 §8): it asks, and what it asks for is only what the shard was declared and never a release below the actor's own.

## 6. What this leaves to the language design

- The syntax, and how much of Rust's is kept.
- Type inference, generics and traits; whether a trait known statically is compiled to direct calls (§5.1).
- How a capability appears in a function's type (specification §5.8), and how durability does.
- What the oldest-message receive does with a term that is not of the actor's type (§4.3), and how `ReplyTo` is kept unreadable (§4.2).
- Whether two enums may share a variant's name when both can be in one mailbox. Here they may, because an actor has one message type.
- Built-in functions, if library code proves too slow as bytecode (specification §14).

## 7. What changes in the plan

- Decision D16 is refined: the language is typed in the manner of Rust and its compiler behaves as Rust's does, within what RAVM is. Its design is in two steps: this sketch at the start of M4, the full design after M4, when the library has shown what writing actors is like.
- `server` has one `handle` instead of `gen_server`'s `handle_call` and `handle_cast` (§4.1).
- Larger things built on the library (durable workflows, event streaming) are written in the source language, not in RASM. They need persistence (M5) and host calls (M8) in any case.
