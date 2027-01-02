//! Deterministic simulation of a shard (specification §9.7, §15.2).
//!
//! A seed gives a configuration and an **event log**: what a host does to
//! a shard, in order. Replaying a log gives the **commit sequence**: every
//! actor that began or ended, with how it ended, every actor slice with
//! the reductions it spent, and what each event came to, as bytes. The
//! same log must give the same bytes on every run, natively and in Wasm.
//!
//! The log injects faults: an actor is killed, or asked to collect,
//! between any two shard slices, which with a slice of one reduction is at
//! any reduction; and the configuration is drawn so that turns run into
//! their ceiling, mailboxes fill and memory runs out.
//!
//! A replay **with lives** goes on after its shard is lost (contract 06
//! §6.4, §7): the process is lost between two events ([`Event::Crash`]),
//! or the store fails at a write ([`Event::Fail`], [`Fuse`]) and the shard
//! stops; the next shard is activated over what was committed, and
//! recovers. [`drive`] is a host that gives again what was not committed,
//! and [`sweep`] loses a shard at one write after another and holds what
//! each loss led to against the others.
//!
//! This file is used by `tests/simulation.rs`, `tests/crash.rs` and by
//! `examples/simulate.rs`, and has no other file of the tests in it.
//! Several shards with a network between them are `net.rs` beside it,
//! which is made of these replays. The
//! fault-injection suite of `ravm-std` uses its replay over a world of its
//! own (`crates/ravm-std/tests/common/tree.rs`), and the Wasmtime host
//! turns its logs into what a host of the boundary can do
//! (`crates/ravm-wasmtime/tests/common/mod.rs`).
#![allow(dead_code)] // Each user takes a part of this.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::host::{self, Kind, Request, Resource, Seeded};
use ravm_core::interp::Class;
use ravm_core::shard::{
    AckError, Config, DeliverError, Exit, OpenError, Priority, Progress, Record, ResultError,
    SendError, Shard, SpawnError,
};
use ravm_core::store::{MemoryStore, Row, Store, StoreError, TableRow, rows};
use ravm_core::trace::{self, Traced};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, encode_document};
use ravm_format::term::{Id, Term};

pub const SHARD: u32 = 1;

/// The actors of the simulated world.
pub const WORLD: &str = r"
module w abi 1
const #{}
const #{priority => high}
const #{durable => true}
const <<99,108,111,99,107>>             ; the resources of `stamp`: clock,
const <<114,97,110,100,111,109>>        ; random,
const <<108,111,103>>                   ; log
const <<115,116,97,109,112,101,100>>    ; a line of the log
const <<98,117,99,107,101,116>>         ; the resources of `asker`: bucket,
const <<98,97,115,101>>                 ; and of `writer`: base
const <<107>>                           ; a key, and a statement
const #{timeout => 25}

; Takes messages for ever.
func sink/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    POP
none:
    TAIL_CALL sink/0
end

; Takes {From, X} and sends X to From, for ever. Anything else ends it.
func echo/0 export locals 1 stack 2
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 0
    LOAD_LOCAL 0
    GET_ELEMENT 0
    LOAD_LOCAL 0
    GET_ELEMENT 1
    SEND
none:
    TAIL_CALL echo/0
end

; Takes N messages, then returns.
func hold/1 export locals 1 stack 2
    LOAD_LOCAL 0
    INT 0
    LE
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @none
    POP
none:
    LOAD_LOCAL 0
    INT 1
    SUB
    TAIL_CALL hold/1
done:
    NIL
    RETURN
end

; Ends with the message that comes within Ms, or with `timeout`.
func timer/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RECEIVE @late
    RAISE exit
late:
    ATOM timeout
    RAISE exit
end

; Links with Pid and ends with the message that comes.
func linker/1 export locals 1 stack 1
    LOAD_LOCAL 0
    LINK
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Traps exits, links with Pid, and takes two messages.
func trapper/1 export locals 1 stack 1
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    LINK
    INT 2
    TAIL_CALL hold/1
end

; Monitors Pid and ends with its 'DOWN'.
func watcher/1 export locals 1 stack 2
    LOAD_LOCAL 0
    MONITOR
    ATOM infinity
    RECEIVE_REF @none
    RAISE exit
none:
    NIL
    RETURN
end

; Counts down from N; returns if N is even, ends with `boom` if not.
func worker/1 export locals 2 stack 2
    LOAD_LOCAL 0
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 1
    INT 0
    LE
    JUMP_IF_TRUE @done
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
done:
    LOAD_LOCAL 0
    INT 2
    REM
    INT 0
    EQ
    JUMP_IF_TRUE @ok
    ATOM boom
    RAISE exit
ok:
    NIL
    RETURN
end

; Spawns a linked worker, a monitored one and a sink, and takes two
; messages.
func parent/1 export locals 1 stack 5
    ATOM w
    ATOM worker
    LOAD_LOCAL 0
    NIL
    CONS
    CONST 0
    SPAWN_LINK
    POP
    ATOM w
    ATOM worker
    LOAD_LOCAL 0
    INT 1
    ADD
    NIL
    CONS
    CONST 0
    SPAWN_MONITOR
    POP
    ATOM w
    ATOM sink
    NIL
    CONST 1
    SPAWN
    POP
    INT 2
    TAIL_CALL hold/1
end

; Gives itself Name and ends with the message that comes.
func namer/1 export locals 1 stack 2
    LOAD_LOCAL 0
    SELF
    REGISTER
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Sends Message to Name and ends with what the name is.
func caller/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    LOAD_LOCAL 0
    WHEREIS
    RAISE exit
end

; Takes Name away.
func unnamer/1 export locals 1 stack 1
    LOAD_LOCAL 0
    UNREGISTER
    NIL
    RETURN
end

; Never ends its turn.
func spinner/0 export locals 0 stack 1
on:
    JUMP @on
end

; Builds a list of N elements and ends with its length.
func grower/1 export locals 2 stack 2
    NIL
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 0
    INT 0
    LE
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CONS
    STORE_LOCAL 1
    LOAD_LOCAL 0
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    LOAD_LOCAL 1
    LENGTH
    RAISE exit
end

; Throws X, which nothing catches.
func thrower/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RAISE throw
end

; Sends Pid an exit signal with Reason.
func killer/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    EXIT_SIGNAL
    NIL
    RETURN
end

; A chain of N linked actors below this one, each waiting for a message.
func chain/1 export locals 1 stack 5
    LOAD_LOCAL 0
    INT 0
    LE
    JUMP_IF_TRUE @wait
    ATOM w
    ATOM chain
    LOAD_LOCAL 0
    INT 1
    SUB
    NIL
    CONS
    CONST 0
    SPAWN_LINK
    POP
wait:
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Sends Pid the messages {Self, N} down to {Self, 1}, then takes one.
func relay/2 export locals 2 stack 3
loop:
    LOAD_LOCAL 1
    INT 0
    LE
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    SELF
    LOAD_LOCAL 1
    MAKE_TUPLE 2
    SEND
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
done:
    INT 1
    TAIL_CALL hold/1
end

; Makes and removes a link and a monitor, and waits a little.
func fickle/1 export locals 1 stack 2
    LOAD_LOCAL 0
    LINK
    YIELD
    LOAD_LOCAL 0
    UNLINK
    LOAD_LOCAL 0
    MONITOR
    DEMONITOR
    MAKE_REF
    POP
    INT 5
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end

; Programs whose result does not depend on the schedule.

; Sends Parent the square of I.
func square/2 export locals 2 stack 3
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    LOAD_LOCAL 1
    MUL
    SEND
    NIL
    RETURN
end

; Spawns a square/2 for each of N down to 1 and ends with the sum of what
; they send.
func sum/1 export locals 3 stack 6
    LOAD_LOCAL 0
    STORE_LOCAL 1
spawn:
    LOAD_LOCAL 1
    INT 0
    LE
    JUMP_IF_TRUE @collect
    ATOM w
    ATOM square
    SELF
    LOAD_LOCAL 1
    NIL
    CONS
    CONS
    CONST 0
    SPAWN
    POP
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @spawn
collect:
    INT 0
    STORE_LOCAL 2
    LOAD_LOCAL 0
    STORE_LOCAL 1
next:
    LOAD_LOCAL 1
    INT 0
    LE
    JUMP_IF_TRUE @done
    ATOM infinity
    RECEIVE @done
    LOAD_LOCAL 2
    ADD
    STORE_LOCAL 2
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @next
done:
    LOAD_LOCAL 2
    RAISE exit
end

; Is started with the capabilities of a clock, of randomness and of the
; log (contract 09): reads the time, draws twice, writes a line, and
; ends with {stamped, Time}. What it draws is no part of what it ends
; with: a turn that runs again draws again (contract 05 §9).
func stamp/1 export locals 1 stack 4
    LOAD_LOCAL 0
    CONST 3
    MAP_GET @none
    HOST_CALL clock.now 1
    STORE_LOCAL 1
    LOAD_LOCAL 0
    CONST 4
    MAP_GET @none
    INT 12
    HOST_CALL random.bytes 2
    POP
    LOAD_LOCAL 0
    CONST 4
    MAP_GET @none
    INT 12
    HOST_CALL random.bytes 2
    POP
    LOAD_LOCAL 0
    CONST 5
    MAP_GET @none
    ATOM info
    CONST 6
    HOST_CALL log.write 3
    POP
    ATOM stamped
    LOAD_LOCAL 1
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Is started with the capability of a bucket (contract 09): asks for an
; object K times, each with 25 ms for its reply, and waits for each.
; Ends with {asked, Result} of the last, or {asked, none}.
func asker/2 export locals 2 stack 5
    LOAD_LOCAL 0
    CONST 7
    MAP_GET @none
    STORE_LOCAL 2
    ATOM none
    STORE_LOCAL 3
again:
    LOAD_LOCAL 1
    INT 1
    LT
    JUMP_IF_TRUE @done
    LOAD_LOCAL 2
    CONST 9
    CONST 10
    HOST_CALL r2.get 3
    ATOM infinity
    RECEIVE_REF @done
    GET_ELEMENT 2
    STORE_LOCAL 3
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @again
done:
    ATOM asked
    LOAD_LOCAL 3
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Is started with the capability of a database: runs a statement, which
; is made once at most (contract 09 §5.2), and ends with {wrote, Result}.
func writer/1 export locals 0 stack 5
    LOAD_LOCAL 0
    CONST 8
    MAP_GET @none
    CONST 9
    NIL
    CONST 10
    HOST_CALL d1.query 4
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    ATOM wrote
    SWAP
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Traps exits and starts a worker that fails again each time it has
; failed, K times; ends with {restarts, K}.
func keeper/1 export locals 2 stack 5
    ATOM true
    SET_TRAP_EXIT
    INT 0
    STORE_LOCAL 1
again:
    LOAD_LOCAL 1
    LOAD_LOCAL 0
    GE
    JUMP_IF_TRUE @done
    ATOM w
    ATOM worker
    INT 1
    NIL
    CONS
    CONST 0
    SPAWN_LINK
    POP
    ATOM infinity
    RECEIVE @done
    GET_ELEMENT 2
    POP
    LOAD_LOCAL 1
    INT 1
    ADD
    STORE_LOCAL 1
    JUMP @again
done:
    ATOM restarts
    LOAD_LOCAL 1
    MAKE_TUPLE 2
    RAISE exit
end

; Spawns an echo and sends it N, then what comes back less one, down to
; nothing; ends with {pong, 0}.
func pingpong/1 export locals 2 stack 5
    ATOM w
    ATOM echo
    NIL
    CONST 0
    SPAWN
    STORE_LOCAL 1
loop:
    LOAD_LOCAL 0
    INT 0
    LE
    JUMP_IF_TRUE @done
    LOAD_LOCAL 1
    SELF
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    SEND
    ATOM infinity
    RECEIVE @done
    INT 1
    SUB
    STORE_LOCAL 0
    JUMP @loop
done:
    ATOM pong
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    RAISE exit
end

; For the test that a turn that does not commit leaves no trace.

; Traps exits and ends with the first message that comes.
func first/0 export locals 0 stack 1
    ATOM true
    SET_TRAP_EXIT
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Links with Observer in a first turn. In a second it does what a turn can
; do that others can see, works for a while, and waits: it spawns, sends,
; gives Third a name, signals, and removes its link. (A monitor and
; `trap_exit` are there too; what they leave is gone with the actor in any
; case.)
func busy/2 export locals 2 stack 5
    LOAD_LOCAL 0
    LINK
    INT 0
    RECEIVE @go
    POP
go:
    ATOM w
    ATOM sink
    NIL
    CONST 0
    SPAWN
    POP
    ATOM w
    ATOM sink
    NIL
    CONST 0
    SPAWN_LINK
    POP
    ATOM w
    ATOM sink
    NIL
    CONST 0
    SPAWN_MONITOR
    POP
    LOAD_LOCAL 0
    ATOM hello
    SEND
    ATOM busy
    LOAD_LOCAL 1
    REGISTER
    LOAD_LOCAL 0
    MONITOR
    POP
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    ATOM leak
    EXIT_SIGNAL
    LOAD_LOCAL 0
    UNLINK
    INT 40
    CALL worker/1
    POP
    ATOM infinity
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end

; An actor that counts its `step`s, those of the release 0 apart from
; those of the release 1, goes to the release of {upgrade, N}
; (specification §11) and is from there on what that release has under
; this name, and ends with its two counts at anything else. Together
; they are the steps it was sent, whatever was lost meanwhile.
func turner/2 export locals 1 stack 4
    slots old new message
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL message
    LOAD_LOCAL message
    ATOM step
    EQ
    JUMP_IF_FALSE @other
    LOAD_LOCAL old
    INT 1
    CALL side/0
    SUB
    ADD
    LOAD_LOCAL new
    CALL side/0
    ADD
    TAIL_CALL turner/2
other:
    LOAD_LOCAL message
    TEST_ARITY 2 @done
    LOAD_LOCAL message
    GET_ELEMENT 0
    ATOM upgrade
    EQ
    JUMP_IF_FALSE @done
    LOAD_LOCAL message
    GET_ELEMENT 1
    REBIND
    POP
    LOAD_LOCAL old
    LOAD_LOCAL new
    TAIL_CALL_EXT w:turner/2
done:
    LOAD_LOCAL old
    LOAD_LOCAL new
    MAKE_TUPLE 2
    RAISE exit
none:
    NIL
    RETURN
end
func side/0 locals 0 stack 1
    INT 0               ; the side of this release
    RETURN
end
";

/// The line of a world that says which release it is of, and what it
/// is in the next: the module of the release 1 ([`Event::Upgrade`]) is
/// the world with this one line changed.
const SIDE: (&str, &str) = (
    "    INT 0               ; the side of this release",
    "    INT 1               ; the side of this release",
);

/// The module of `source` as the release 1 has it, if the world has
/// one.
pub fn next_of(source: &str) -> Option<Module> {
    source.contains(SIDE.0).then(|| {
        assemble(&source.replace(SIDE.0, SIDE.1), DEFAULT_MAX_MODULE_BYTES)
            .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind))
    })
}

/// The world, assembled and loaded.
pub fn world() -> (AtomTable, Release) {
    world_of(SHARD, WORLD)
}

/// The world of `source`, assembled and loaded for the shard `id`.
pub fn world_of(id: u32, source: &str) -> (AtomTable, Release) {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let module = assemble(source, DEFAULT_MAX_MODULE_BYTES)
        .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind));
    let loaded = LoadedModule::load(&module, id, &mut atoms).expect("loads");
    release.add(loaded).expect("a new name");
    // What the release 1 has is held in every life, as a host gives a
    // shard its modules before it opens it: an actor that went there
    // has frames of it.
    if let Some(next) = next_of(source) {
        let loaded = LoadedModule::load(&next, id, &mut atoms).expect("loads");
        release.hold(loaded);
    }
    (atoms, release)
}

/// A shard that holds the world.
pub fn shard(config: Config) -> Shard {
    let (atoms, release) = world();
    let mut shard = Shard::new(SHARD, config, atoms, release);
    equip(&mut shard);
    shard
}

/// The same, activated over `store`.
pub fn shard_over(config: Config, store: &MemoryStore) -> Shard {
    shard_on(config, Box::new(store.clone())).expect("activates")
}

/// The same, over any store.
pub fn shard_on(config: Config, store: Box<dyn Store>) -> Result<Shard, OpenError> {
    let (atoms, release) = world();
    let mut shard = Shard::open(SHARD, config, atoms, release, store)?;
    equip(&mut shard);
    Ok(shard)
}

/// Every row of the tables a shard writes, by table and key.
pub fn stored(store: &dyn Store) -> Vec<TableRow> {
    let mut all = Vec::new();
    let mut tables = rows::ALL;
    tables.sort_unstable();
    for table in tables {
        let mut from = Vec::new();
        while let Some((key, value)) = store.next(table, &from).expect("reads") {
            from.clone_from(&key);
            from.push(0);
            all.push((String::from(table), key, value));
        }
    }
    all
}

/// The actors the rows know: the durable ones, and the volatile ones
/// that a recovery ends.
pub fn known(rows: &[TableRow]) -> BTreeSet<Id> {
    known_of(SHARD, rows)
}

/// The same, of the rows of the shard `id`.
pub fn known_of(id: u32, rows: &[TableRow]) -> BTreeSet<Id> {
    rows.iter()
        .filter(|(table, _, _)| table == "actor" || table == "volatile")
        .filter_map(|(_, key, _)| rows::split(key))
        .map(|(serial, _)| Id::new(id, serial).expect("a serial"))
        .collect()
}

/// How many writes and commits a [`Fused`] store still lets through, and
/// what it has let through: in the hand of whoever makes it fail.
#[derive(Debug, Clone, Default)]
pub struct Fuse(Rc<Meter>);

#[derive(Debug, Default)]
struct Meter {
    left: Cell<Option<u64>>,
    late: Cell<bool>,
    writes: Cell<u64>,
    commits: Cell<u64>,
    open: Cell<bool>,
}

impl Fuse {
    /// Lets `writes` more writes and commits succeed. Every one after
    /// them fails. Reads go on.
    pub fn fail_after(&self, writes: u64) {
        self.0.left.set(Some(writes));
    }

    /// Lets every write and commit succeed from here on.
    pub fn mend(&self) {
        self.0.left.set(None);
    }

    /// If the operation that burns the fuse is a commit, it is made, and
    /// then said to have failed: the loss of the process while `commit`
    /// returns (contract 06 §6.4, step 2).
    pub fn late(&self, late: bool) {
        self.0.late.set(late);
    }

    /// How many writes and commits have succeeded since the last reset.
    pub fn writes(&self) -> u64 {
        self.0.writes.get()
    }

    /// How many commits have, since the last reset.
    pub fn commits(&self) -> u64 {
        self.0.commits.get()
    }

    /// Whether something was written since the last commit.
    pub fn is_open(&self) -> bool {
        self.0.open.get()
    }

    /// For the next store: nothing counted, and failing after `writes`,
    /// if that is a number.
    fn reset(&self, writes: Option<u64>) {
        self.0.left.set(writes);
        self.0.late.set(false);
        self.0.writes.set(0);
        self.0.commits.set(0);
        self.0.open.set(false);
    }

    fn burn(&self) -> Result<(), StoreError> {
        match self.0.left.get() {
            Some(0) => return Err(StoreError::Failed),
            Some(left) => self.0.left.set(Some(left - 1)),
            None => {}
        }
        self.0.writes.set(self.0.writes.get() + 1);
        Ok(())
    }

    fn write(&self) -> Result<(), StoreError> {
        self.burn()?;
        self.0.open.set(true);
        Ok(())
    }
}

/// Any store, with a fuse: it fails when its [`Fuse`] has burnt down,
/// whatever the store below would have done.
#[derive(Debug)]
pub struct Fused {
    inner: Box<dyn Store>,
    fuse: Fuse,
}

impl Fused {
    pub fn new(inner: Box<dyn Store>, fuse: &Fuse) -> Self {
        Self {
            inner,
            fuse: fuse.clone(),
        }
    }
}

impl Store for Fused {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get(table, key)
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.fuse.write()?;
        self.inner.put(table, key, value)
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        self.fuse.write()?;
        self.inner.delete(table, key)
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        self.fuse.write()?;
        self.inner.delete_range(table, from, to)
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.inner.next(table, from)
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.inner.prev(table, before)
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        let burnt = self.fuse.burn();
        if burnt.is_ok() || self.fuse.0.late.get() {
            self.inner.commit()?;
            self.fuse.0.commits.set(self.fuse.0.commits.get() + 1);
            self.fuse.0.open.set(false);
        }
        burnt
    }
}

/// What the loss of a shard left, as the next life found it.
#[derive(Debug, Clone)]
pub struct Loss {
    /// The rows of the store.
    pub rows: Vec<TableRow>,
    /// How many transactions the lost life had committed, as far as it
    /// was told.
    pub commits: u64,
    /// How long the commit sequence was, and how many exits there were.
    pub sequence: usize,
    pub exits: usize,
}

/// Builds the shard of a world over a store.
type Build = Box<dyn Fn(Box<dyn Store>) -> Result<Shard, OpenError>>;

/// What a replay needs to go on after its shard is lost.
pub struct Lives {
    /// Opens the store as the next life finds it, with what was not
    /// committed gone. The shard of the last life is dropped before.
    open: Box<dyn FnMut() -> Box<dyn Store>>,
    /// The world over a store.
    build: Build,
    pub fuse: Fuse,
    /// After how many writes each of the next lives fails, the first of
    /// them first. A life beyond these does not fail by itself.
    pub fuses: VecDeque<u64>,
    /// Whether the last of the fuses is late ([`Fuse::late`]).
    pub late: bool,
    /// Every loss so far.
    pub losses: Vec<Loss>,
}

/// The store in memory, as each life of a replay finds it.
pub fn memory(store: &MemoryStore) -> impl FnMut() -> Box<dyn Store> + use<> {
    let store = store.clone();
    move || {
        store.lose();
        Box::new(store.clone())
    }
}

/// Spawns `w:function` on `arguments` from outside.
pub fn spawn(shard: &mut Shard, function: &str, arguments: &[Term]) -> Result<Id, SpawnError> {
    if GRANTED.contains(&function) {
        return start(shard, function, arguments, false);
    }
    let module = shard.atoms().lookup("w").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard.spawn(module, function, arguments, Priority::Normal)
}

/// The functions of the world that are started with resources granted
/// (contract 09 §2.6), and what they are granted.
pub const GRANTED: [&str; 3] = ["stamp", "asker", "writer"];
const RESOURCES: [(&str, Kind, u8); 5] = [
    ("clock", Kind::Clock, 0),
    ("random", Kind::Random, 0),
    ("log", Kind::Log, 0),
    ("bucket", Kind::R2, 3),
    ("base", Kind::D1, 2),
];

/// Gives `shard` the resources of the world, as a host does at every
/// activation (contract 09 §2.6), with a host whose bytes follow from
/// nothing but their order: what an actor draws is no part of a commit
/// sequence.
pub fn equip(shard: &mut Shard) {
    let (host, _) = Seeded::new(0);
    shard
        .resources(resources(), Box::new(host))
        .expect("resources");
}

/// The resources of the world, as a deployment declares them.
pub fn resources() -> Vec<Resource> {
    RESOURCES
        .iter()
        .map(|(name, kind, rights)| Resource {
            rights: *rights,
            ..Resource::plain(name, *kind)
        })
        .collect()
}

/// Starts `w:function` with the resources of the world granted, which
/// the shard is given here too, whoever made it.
fn start(
    shard: &mut Shard,
    function: &str,
    arguments: &[Term],
    durable: bool,
) -> Result<Id, SpawnError> {
    equip(shard);
    let module = shard.atoms().lookup("w").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    let names: Vec<&str> = RESOURCES.iter().map(|(name, _, _)| *name).collect();
    shard
        .start(
            module,
            function,
            arguments,
            Priority::Normal,
            durable,
            &names,
        )
        .map(|(pid, _)| pid)
}

/// Spawns `w:function` on `arguments` from outside, as a durable actor.
pub fn adopt(shard: &mut Shard, function: &str, arguments: &[Term]) -> Result<Id, SpawnError> {
    if GRANTED.contains(&function) {
        return start(shard, function, arguments, true);
    }
    let module = shard.atoms().lookup("w").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard.spawn_durable(module, function, arguments, Priority::Normal, true)
}

/// Numbers from a seed, the same on every platform (SplitMix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `bound`, which is not 0.
    pub fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    pub fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[usize::try_from(self.below(of.len() as u64)).expect("an index")]
    }
}

/// What a host does to a shard.
#[derive(Debug, Clone)]
pub enum Event {
    /// Spawn `w:function` on the arguments.
    Spawn(&'static str, Vec<Term>),
    /// Spawn `w:function` on the arguments from outside, as a durable
    /// actor (contract 06 §6.2).
    Adopt(&'static str, Vec<Term>),
    /// Send a message to the actor with this serial.
    Send(u64, Term),
    /// Kill the actor with this serial.
    Kill(u64),
    /// Ask the actor with this serial to collect.
    Collect(u64),
    /// Give the actor with this serial a name.
    Register(&'static str, u64),
    /// Let this much time pass.
    Advance(u64),
    /// Run this many shard slices.
    Run(u32),
    /// Give the shard this batch of another shard (contract 08 §6.1).
    Deliver(Vec<u8>),
    /// Give the shard the answer of this shard: it has applied the
    /// channel up to this position (contract 08 §2.2).
    Acked(u32, (u64, u64)),
    /// Lose the process: the shard's memory and the open transaction. The
    /// next shard is activated over the store.
    Crash,
    /// Let the store fail after this many more writes and commits. The
    /// shard stops there, and the next is activated.
    Fail(u64),
    /// The host says it is about to make one of the requests it was
    /// given (contract 09 §5.3): the one at this place among them, in
    /// the order of their References.
    Begin(u64),
    /// The host gives the result of one of them, chosen in the same
    /// way, after it said it would make it if that is asked of its
    /// class: `{ok, N}` of this number, or `{error, not_found}` for 0.
    Answer(u64, i64),
    /// Declare the shard the release 1, if it has it not, and ask the
    /// actor with this serial to go there (specification §11); with 0,
    /// the actor that was started by an event last.
    Upgrade(u64),
}

/// A configuration and what is done to a shard that has it.
#[derive(Debug, Clone)]
pub struct Log {
    pub config: Config,
    pub events: Vec<Event>,
}

/// The serials events are about: those of the first actors of a run, so
/// that an event often finds one, also one that an actor spawned.
const SERIALS: u64 = 24;
pub const NAMES: [&str; 3] = ["door", "window", "gate"];

/// What an argument of a function of the world is.
#[derive(Clone, Copy)]
pub enum Arg {
    Pid,
    Count,
    /// A count that is too much for a small actor.
    Large,
    Time,
    Name,
    Any,
}

/// The functions a log spawns, with their arguments.
pub const FUNCTIONS: [(&str, &[Arg]); 21] = [
    ("sink", &[]),
    ("echo", &[]),
    ("hold", &[Arg::Count]),
    ("timer", &[Arg::Time]),
    ("linker", &[Arg::Pid]),
    ("trapper", &[Arg::Pid]),
    ("watcher", &[Arg::Pid]),
    ("worker", &[Arg::Count]),
    ("parent", &[Arg::Count]),
    ("namer", &[Arg::Name]),
    ("caller", &[Arg::Name, Arg::Any]),
    ("unnamer", &[Arg::Name]),
    ("spinner", &[]),
    ("grower", &[Arg::Large]),
    ("thrower", &[Arg::Any]),
    ("killer", &[Arg::Pid, Arg::Any]),
    ("chain", &[Arg::Count]),
    ("relay", &[Arg::Pid, Arg::Count]),
    ("fickle", &[Arg::Pid]),
    ("sum", &[Arg::Count]),
    ("keeper", &[Arg::Count]),
];

fn pid(serial: u64) -> Id {
    Id::new(SHARD, serial).expect("a serial")
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

fn any(rng: &mut Rng) -> Term {
    match rng.below(8) {
        0 => atom("kill"),
        1 => atom("normal"),
        2 => atom(rng.pick(&["boom", "hello", "stop"])),
        3 => Term::Integer(rng.below(100).cast_signed() - 50),
        4 => Term::tuple(vec![Term::Pid(pid(1 + rng.below(SERIALS))), atom("ping")])
            .expect("a tuple"),
        5 => Term::list(
            (0..rng.below(6))
                .map(|n| Term::Integer(n.cast_signed()))
                .collect(),
        ),
        6 => Term::binary(vec![7; usize::try_from(rng.below(200)).expect("a length")])
            .expect("a binary"),
        _ => Term::Pid(pid(1 + rng.below(SERIALS))),
    }
}

fn argument(rng: &mut Rng, arg: Arg) -> Term {
    match arg {
        Arg::Pid => Term::Pid(pid(1 + rng.below(SERIALS))),
        Arg::Count => Term::Integer(rng.below(40).cast_signed()),
        Arg::Large => Term::Integer(rng.below(3_000).cast_signed()),
        Arg::Time => Term::Integer(rng.below(60).cast_signed()),
        Arg::Name => atom(rng.pick(&NAMES)),
        Arg::Any => any(rng),
    }
}

/// The log of `seed`.
pub fn generate(seed: u64) -> Log {
    log(seed, false)
}

/// The log of `seed` with two in five of its spawns made durable: an
/// actor of the world spawns them, since one from outside is volatile.
/// Which they are is drawn apart from the rest, so that the events are
/// otherwise those of [`generate`].
pub fn generate_durable(seed: u64) -> Log {
    log(seed, true)
}

/// The log of [`generate_durable`] with the loss of the process, and a
/// store that fails, after some of its events. Where is drawn apart from
/// the rest again.
pub fn generate_crashing(seed: u64) -> Log {
    let mut log = log(seed, true);
    let mut faults = Rng::new(seed ^ 0x6372_6173_6865_7321);
    log.events = log
        .events
        .into_iter()
        .flat_map(|event| {
            let fault = match faults.below(24) {
                0 | 1 => Some(Event::Crash),
                2 | 3 => Some(Event::Fail(faults.below(30))),
                _ => None,
            };
            [Some(event), fault]
        })
        .flatten()
        .collect();
    log
}

/// A log with channels (contract 08), for the tests that lose a shard at
/// every write: durable and volatile actors send to another shard, whose
/// batches and answers come in between, some of them twice. The shard
/// slice is so short that a batch is applied over several.
pub fn channels() -> Log {
    use ravm_core::channel;
    let far = |serial| Term::Pid(Id::new(SHARD + 1, serial).expect("a serial"));
    let document = |term: &Term| {
        ravm_format::rtf::encode_document(term, ravm_format::rtf::Context::Channel, usize::MAX)
            .expect("encodes")
    };
    // Records of the other shard from `first` on: to the first actor,
    // to the second and to nobody in turn.
    let batch = |first: u64, count: u64| {
        let mut batch = channel::head(SHARD + 1, SHARD, usize::try_from(count).expect("few"));
        for number in first..first + count {
            let message = Term::Integer(i64::try_from(number).expect("small"));
            let body = channel::message(1 + number % 3, &document(&message));
            channel::push(&mut batch, (1, number), &body);
        }
        batch
    };
    let run = |slices: usize| vec![Event::Run(1); slices];
    let events = [
        vec![
            Event::Adopt("sink", vec![]),
            Event::Adopt("hold", vec![Term::Integer(4)]),
            // Four records with rows.
            Event::Adopt("relay", vec![far(5), Term::Integer(4)]),
        ],
        run(3),
        // Three in memory only, which the next that has a row stores.
        vec![Event::Spawn("relay", vec![far(5), Term::Integer(3)])],
        run(3),
        vec![
            Event::Adopt("relay", vec![far(6), Term::Integer(2)]),
            Event::Deliver(batch(1, 6)),
        ],
        run(4),
        vec![Event::Acked(SHARD + 1, (1, 3))],
        run(2),
        // The same again, with more behind it.
        vec![Event::Deliver(batch(1, 9))],
        run(6),
        vec![Event::Acked(SHARD + 1, (1, 9)), Event::Deliver(batch(4, 8))],
        run(6),
    ]
    .concat();
    let config = Config {
        shard_slice: 30,
        // No actor that waits is kept in memory.
        max_loaded: 0,
        passivate_after: 0,
        ..Config::default()
    };
    Log { config, events }
}

/// A log with requests to the host (contract 09 §3.4), for the tests
/// that lose a shard at every write: durable and volatile actors ask,
/// and their requests are answered, time out, are begun and left, and
/// end with their actors.
pub fn requests() -> Log {
    let run = |slices| vec![Event::Run(1); slices];
    let events = [
        // A durable one that asks three times, and a volatile one.
        vec![
            Event::Adopt("asker", vec![Term::Integer(3)]),
            Event::Spawn("asker", vec![Term::Integer(1)]),
        ],
        run(6),
        // The first of them is answered, and asks again; that request
        // is left until its time has come.
        vec![Event::Answer(0, 41)],
        run(6),
        vec![Event::Advance(30)],
        run(6),
        // Statements: one that is begun and answered, one that is begun
        // and left, and one whose actor is killed.
        vec![
            Event::Adopt("writer", vec![]),
            Event::Adopt("writer", vec![]),
            Event::Adopt("writer", vec![]),
        ],
        // A host is given a request when it is committed, some slices
        // after its turn.
        run(14),
        vec![Event::Begin(1)],
        run(2),
        vec![Event::Answer(1, 5), Event::Begin(2)],
        run(4),
        vec![Event::Kill(5)],
        run(4),
        // A result for a statement that is not begun begins it, and is
        // given when that is committed.
        vec![Event::Answer(1, 0)],
        run(2),
        vec![Event::Answer(1, 9)],
        run(8),
        vec![Event::Advance(40)],
        run(6),
    ]
    .concat();
    let config = Config {
        shard_slice: 40,
        // No actor that waits is kept in memory.
        max_loaded: 0,
        passivate_after: 0,
        ..Config::default()
    };
    Log { config, events }
}

/// A log with upgrades (specification §11), for the tests that lose a
/// shard at every write: a durable actor and a volatile one count
/// their steps, are asked to go to the release 1 between them, and say
/// at the end how many they counted in each release: the durable one
/// [`UPGRADED`]. Its first [`UPGRADES_BEGIN`] events start the two: a
/// shard that is lost before them gives its actors other serials.
pub fn upgrades() -> Log {
    let run = |slices| vec![Event::Run(1); slices];
    let step = |serial| Event::Send(serial, atom("step"));
    let zeros = || vec![Term::Integer(0), Term::Integer(0)];
    let events = [
        vec![
            Event::Adopt("turner", zeros()),
            Event::Spawn("turner", zeros()),
        ],
        run(2),
        vec![step(1), step(1), step(2)],
        run(3),
        // Asked with a step before it in the mailbox and two behind.
        vec![step(1), Event::Upgrade(1), step(1), step(1)],
        run(2),
        vec![Event::Upgrade(2), step(2)],
        run(6),
        // Asked again, it is where it is asked to go.
        vec![Event::Upgrade(1), step(1)],
        run(4),
        // More of them, a slice for each, for the losses between.
        vec![step(1)],
        run(2),
        vec![step(1)],
        run(2),
        vec![step(1), step(2)],
        run(4),
        vec![step(1)],
        run(2),
        vec![step(1)],
        run(2),
        vec![step(1)],
        run(2),
        // What is no step and no upgrade ends them; a number, which a
        // host of the boundary can say without an atom of the shard.
        vec![
            Event::Send(1, Term::Integer(0)),
            Event::Send(2, Term::Integer(0)),
        ],
        run(6),
    ]
    .concat();
    let config = Config {
        shard_slice: 40,
        // No actor that waits is kept in memory.
        max_loaded: 0,
        passivate_after: 0,
        ..Config::default()
    };
    Log { config, events }
}

/// What the durable actor of [`upgrades`], the first, ends with: the
/// steps it counted in the release 0 and in the release 1.
pub const UPGRADED: (i64, i64) = (3, 9);
pub const UPGRADES_BEGIN: usize = 4;

/// A log with links, monitors and exit signals between shards (contract
/// 08 §4), for the tests that lose a shard at every write: durable and
/// volatile actors link, monitor and signal actors of another shard,
/// whose records of every kind come in between, some of them twice.
pub fn signals() -> Log {
    use ravm_core::channel::{self, Body};
    let far = |serial| Term::Pid(Id::new(SHARD + 1, serial).expect("a serial"));
    let boom = ravm_format::rtf::encode_document(
        &Term::atom("boom").expect("an atom"),
        ravm_format::rtf::Context::Channel,
        usize::MAX,
    )
    .expect("encodes");
    let batch = |first: u64, bodies: &[Body]| {
        let mut batch = channel::head(SHARD + 1, SHARD, bodies.len());
        for (number, body) in (first..).zip(bodies) {
            channel::push(&mut batch, (1, number), &body.encode());
        }
        batch
    };
    // What the other shard asks of the two sinks, and of nobody.
    let asked = [
        Body::Link { from: 5, to: 1 },
        Body::Link { from: 5, to: 2 },
        Body::Monitor {
            reference: 77,
            from: 6,
            to: 1,
        },
        Body::Monitor {
            reference: 78,
            from: 6,
            to: 2,
        },
        Body::Monitor {
            reference: 79,
            from: 6,
            to: 900,
        },
        Body::Link { from: 7, to: 900 },
        Body::Unlink { from: 7, to: 900 },
        Body::Signal {
            from: 8,
            to: 2,
            reason: &boom,
        },
    ];
    // The ends of its actors, for those that are linked with them, and
    // what it takes back.
    let ended = [
        Body::Exit {
            from: 5,
            to: 3,
            reason: &boom,
        },
        Body::Exit {
            from: 5,
            to: 4,
            reason: &[1, 0xFF],
        },
        Body::Exit {
            from: 5,
            to: 1,
            reason: &boom,
        },
        Body::Demonitor {
            reference: 77,
            from: 6,
            to: 1,
        },
        Body::Unlinked { from: 7, to: 7 },
        Body::Down {
            reference: 1,
            from: 6,
            to: 5,
            reason: &boom,
        },
    ];
    let run = |slices: usize| vec![Event::Run(1); slices];
    let events = [
        vec![
            Event::Adopt("sink", vec![]),
            Event::Spawn("sink", vec![]),
            Event::Adopt("trapper", vec![far(5)]),
            Event::Spawn("linker", vec![far(5)]),
            Event::Adopt("watcher", vec![far(6)]),
            Event::Spawn("watcher", vec![far(6)]),
            Event::Adopt("fickle", vec![far(7)]),
            Event::Adopt("killer", vec![far(8), Term::atom("boom").expect("an atom")]),
            Event::Spawn("fickle", vec![far(7)]),
        ],
        run(6),
        vec![Event::Deliver(batch(1, &asked))],
        run(6),
        vec![Event::Acked(SHARD + 1, (1, 4))],
        run(2),
        // The same again, with the rest behind it.
        vec![Event::Deliver(batch(1, &[&asked[..], &ended[..]].concat()))],
        run(8),
        vec![Event::Acked(SHARD + 1, (1, 12))],
        run(2),
    ]
    .concat();
    let config = Config {
        shard_slice: 40,
        // No actor that waits is kept in memory.
        max_loaded: 0,
        passivate_after: 0,
        ..Config::default()
    };
    Log { config, events }
}

/// The events of `log` with every run of shard slices as single slices:
/// so that something can be done between any two.
pub fn steps(log: &Log) -> Vec<Event> {
    log.events
        .iter()
        .flat_map(|event| match event {
            Event::Run(slices) => vec![Event::Run(1); *slices as usize],
            other => vec![other.clone()],
        })
        .collect()
}

fn log(seed: u64, durable: bool) -> Log {
    let mut rng = Rng::new(seed);
    let mut kept = Rng::new(seed ^ 0x6475_7261_626c_6521);
    let config = Config {
        level: 1,
        actor_slice: rng.pick(&[1, 3, 17, 100, 2_000]),
        shard_slice: rng.pick(&[1, 50, 1_000, 150_000]),
        max_actors: rng.pick(&[6, 40, 1_024]),
        actor_words: rng.pick(&[512, 4_096, 1 << 15]),
        max_turn_reductions: rng.pick(&[250, 4_000, 100_000]),
        max_message_bytes: rng.pick(&[48, 1 << 20]),
        max_mailbox_messages: rng.pick(&[2, 16, 10_000]),
        max_mailbox_bytes: rng.pick(&[256, 8 << 20]),
        max_turn_messages: rng.pick(&[3, 100_000]),
        max_turn_message_bytes: rng.pick(&[128, 8 << 20]),
        max_monitors: rng.pick(&[1, 4, 10_000]),
        // Not drawn either: a log sends to no other shard.
        max_outbox_messages: 10_000,
        max_outbox_bytes: 8 << 20,
        max_state_bytes: rng.pick(&[96, 8 << 20]),
        // What is dropped from memory and when cannot be seen (contract
        // 06 §8.3), so these are not drawn: a log is what it was before
        // there were any. They follow the seed all the same: no actor
        // kept that waits, a few, or all of them; dropped at once, after
        // a while, or never.
        max_loaded: [0, 3, usize::MAX][(seed % 3) as usize],
        passivate_after: [0, 40, u64::MAX][(seed / 3 % 3) as usize],
        // What the actors may hold together: so little that spawns and
        // sends are refused, enough that few are, or no limit. Not drawn
        // either, so that the events are what they were.
        shard_bytes: [4 << 10, 32 << 10, usize::MAX][(seed / 9 % 3) as usize],
        // Not drawn: a trace changes nothing (contract 10 §5.3).
        max_trace_records: 1 << 12,
        // Not drawn either: few logs ask the host.
        max_actor_requests: 16,
        max_requests: 1024,
        max_request_bytes: 8 << 20,
    };
    let count = 20 + rng.below(100);
    let events = (0..count)
        .map(|_| match rng.below(100) {
            0..30 => {
                let (function, arguments) = rng.pick(&FUNCTIONS);
                let arguments: Vec<Term> = arguments
                    .iter()
                    .map(|arg| argument(&mut rng, *arg))
                    .collect();
                if durable && kept.below(5) < 2 {
                    Event::Adopt(function, arguments)
                } else {
                    Event::Spawn(function, arguments)
                }
            }
            30..55 => Event::Send(1 + rng.below(SERIALS), any(&mut rng)),
            55..80 => Event::Run(1 + u32::try_from(rng.below(20)).expect("a count")),
            80..88 => Event::Advance(rng.below(40)),
            88..93 => Event::Kill(1 + rng.below(SERIALS)),
            93..97 => Event::Collect(1 + rng.below(SERIALS)),
            _ => Event::Register(rng.pick(&NAMES), 1 + rng.below(SERIALS)),
        })
        .collect();
    // Actors that call the host (contract 09), in two logs of three.
    // They come after the events that are drawn, and are not drawn
    // with them, so that a log is what it was before there were any up
    // to here.
    let mut events: Vec<Event> = events;
    for _ in 0..seed % 3 {
        events.push(Event::Spawn("stamp", vec![]));
        events.push(Event::Advance(3));
        events.push(Event::Run(2));
    }
    // And in one log of five, actors that go to the release 1
    // (specification §11) between their steps, and others that are
    // asked to and know nothing of it.
    if seed % 5 == 2 {
        let start = |function, arguments| match durable {
            true => Event::Adopt(function, arguments),
            false => Event::Spawn(function, arguments),
        };
        let zeros = || vec![Term::Integer(0), Term::Integer(0)];
        events.extend([
            start("turner", zeros()),
            Event::Run(2),
            Event::Upgrade(1 + seed % SERIALS),
            Event::Run(2),
            Event::Upgrade(0),
            Event::Run(3),
            start("turner", zeros()),
            Event::Upgrade(2 + seed % SERIALS),
            Event::Run(3),
        ]);
    }
    // And in one log of four, actors that ask the host and wait for
    // its replies: one is answered, one times out, and a statement is
    // begun and answered.
    if seed % 4 == 3 {
        let start = |function, arguments| match durable {
            true => Event::Adopt(function, arguments),
            false => Event::Spawn(function, arguments),
        };
        events.extend([
            start("asker", vec![Term::Integer(2)]),
            Event::Run(3),
            Event::Answer(0, 7),
            Event::Run(3),
            Event::Advance(30),
            Event::Run(3),
            start("writer", vec![]),
            Event::Run(3),
            Event::Begin(0),
            Event::Run(1),
            Event::Answer(0, 0),
            Event::Run(3),
        ]);
    }
    Log { config, events }
}

/// Shard slices a replay runs after its last event, at most.
const SETTLE: usize = 20_000;

/// A replay: the shard, and the commit sequence so far.
pub struct Replay {
    pub shard: Shard,
    pub sequence: Vec<u8>,
    /// How many actors ended in each way: `normal`, the three classes of
    /// an exception, `heap_limit`, `turn_limit`, `mailbox_full`,
    /// `name_conflict`, by a signal, `system_limit`, a fault of the
    /// program, and `outbox_full`.
    pub ends: [u64; 11],
    /// The actors that ended, in order, with the reason of an exception
    /// or a signal. Whoever reads them may take them away.
    pub exits: Vec<(Id, Option<Term>)>,
    /// The shard's store, if it has one.
    pub store: Option<MemoryStore>,
    /// What it takes to go on after the shard is lost, if the replay can.
    pub lives: Option<Lives>,
    /// Whether, after a loss, an event about a serial is about one of
    /// the actors there are then: the serials of a log are those of the
    /// first actors of a run, and a later life issues far larger ones
    /// (contract 06 §6.3), so that its events would find none of the
    /// actors it spawned.
    pub follow: bool,
    /// Whether every actor there is is loaded after each step, whatever
    /// it is needed for: a recovery then finds all of them in memory,
    /// and none stays out of it for long (contract 06 §8.3).
    pub eager: bool,
    /// Whether every life of the shard has a trace of every kind on
    /// (contract 10 §5.3): it does what it does without. The kinds of
    /// record that were made, as a set, and how many records.
    pub traced: bool,
    pub kinds: (u16, usize),
    /// The answers the shard has recorded to batches, oldest first:
    /// the sender and the mark ([`Record::Applied`]). Whoever carries
    /// them takes them away, once the shard has committed.
    pub applied: Vec<(u32, (u64, u64))>,
    /// The requests the shard has given its host and that are neither
    /// answered nor unwanted (contract 09 §9.3), by the serial of the
    /// Reference of each. A host loses them with its shard, and is
    /// given those of durable actors again.
    pub asked: BTreeMap<u64, Request>,
    /// The requests the shard has recorded in a transaction that is
    /// still open: a host makes nothing of one before its commit.
    fresh: Vec<Request>,
    /// The requests the host said it would make, in a transaction that
    /// is still open: it makes none before that is committed (contract
    /// 09 §5.3). One of [`Replay::asked`] is `begun` when it is.
    marked: BTreeSet<u64>,
    /// The shard's index, which the next life has too.
    id: u32,
    /// Whether this is not the first life.
    again: bool,
    pub spawned: BTreeSet<Id>,
    exited: BTreeSet<Id>,
    /// The modules of the release 1, for [`Event::Upgrade`]: those of
    /// the world, unless whoever made the shard says others.
    pub next: Vec<[u8; 32]>,
    /// Whether the shard was declared the release 1: its host declares
    /// it to every life from then on.
    upgraded: bool,
    /// The actor that was started by an event last (the helpers of a test start their own).
    started: Option<Id>,
}

impl Replay {
    /// A replay over a new store. After every step what the store holds is
    /// compared with the shard.
    pub fn new(config: Config) -> Self {
        let store = MemoryStore::new();
        Self::over(shard_over(config, &store), store)
    }

    /// A replay of what is done to `shard`, which holds any world and was
    /// activated over `store`.
    pub fn over(shard: Shard, store: MemoryStore) -> Self {
        let mut replay = Self::bare(shard);
        replay.store = Some(store);
        replay
    }

    /// A replay of the next life of a shard, activated over the `store`
    /// an earlier life left. The actors it knows are those of the rows:
    /// the durable ones, and the lost volatile ones that a recovery ends.
    pub fn recovering(shard: Shard, store: MemoryStore) -> Self {
        let known = known_of(shard.id(), &store.rows());
        let mut replay = Self::over(shard, store);
        replay.spawned = known;
        replay
    }

    /// A replay with lives, of the world over a new store in memory.
    pub fn with_lives(config: Config) -> Self {
        let store = MemoryStore::new();
        let mut replay = Self::living(memory(&store), move |store| shard_on(config, store));
        replay.store = Some(store);
        replay.follow = true;
        replay
    }

    /// A replay with lives: `open` gives the store as each life finds
    /// it, and `build` a shard over it, which holds any world.
    pub fn living(
        mut open: impl FnMut() -> Box<dyn Store> + 'static,
        build: impl Fn(Box<dyn Store>) -> Result<Shard, OpenError> + 'static,
    ) -> Self {
        let fuse = Fuse::default();
        let store = Fused::new(open(), &fuse);
        let mut replay = Self::bare(build(Box::new(store)).expect("activates"));
        replay.lives = Some(Lives {
            open: Box::new(open),
            build: Box::new(build),
            fuse,
            fuses: VecDeque::new(),
            late: false,
            losses: Vec::new(),
        });
        replay
    }

    /// How many shards the replay has lost.
    pub fn lost(&self) -> usize {
        self.lives.as_ref().map_or(0, |lives| lives.losses.len())
    }

    /// Loses the shard: its memory, and what it had not committed. The
    /// next is activated over the store and has recovered nothing yet.
    /// The actors of the replay are those of the rows from here on.
    pub fn crash(&mut self) {
        let lives = self.lives.as_mut().expect("a replay with lives");
        // Dropped before the store is opened again: a file is the store
        // of one shard at a time.
        self.shard = Shard::new(
            self.id,
            Config::default(),
            AtomTable::default(),
            Release::new(),
        );
        loop {
            // Of the life that is lost here: the last shard, or an
            // activation that was cut off.
            let commits = lives.fuse.commits();
            let fuse = lives.fuses.pop_front();
            lives.fuse.reset(fuse);
            lives
                .fuse
                .late(lives.late && fuse.is_some() && lives.fuses.is_empty());
            let store = (lives.open)();
            let rows = stored(&*store);
            let actors = known_of(self.id, &rows);
            lives.losses.push(Loss {
                rows,
                commits,
                sequence: self.sequence.len(),
                exits: self.exits.len(),
            });
            match (lives.build)(Box::new(Fused::new(store, &lives.fuse))) {
                Ok(mut shard) => {
                    // A host declares its releases to every life.
                    if self.upgraded {
                        shard.declare(1, &self.next).expect("declared before");
                    }
                    self.shard = shard;
                    self.spawned = actors;
                    break;
                }
                // The activation is a transaction too, and was cut off.
                Err(OpenError::Store(StoreError::Failed)) if fuse.is_some() => {}
                Err(error) => panic!("the store a life left is not activated: {error}"),
            }
        }
        self.shard.trace_slices(true);
        if self.traced {
            assert!(self.shard.tracing(trace::ALL, &[]));
        }
        self.exited.clear();
        self.again = true;
        // The host has lost what it was asked with its shard.
        self.asked.clear();
        self.fresh.clear();
        self.marked.clear();
        self.sequence.push(4);
        let incarnation = self.shard.incarnation();
        self.number(incarnation);
        self.record();
    }

    /// The same replay with a trace of every kind on, in every life.
    #[must_use]
    pub fn trace(mut self) -> Self {
        self.traced = true;
        assert!(self.shard.tracing(trace::ALL, &[]));
        self
    }

    /// Goes on with another shard if this one has stopped and the replay
    /// has lives.
    pub fn revive(&mut self) -> bool {
        let stopped = self.shard.stopped().is_some() && self.lives.is_some();
        if stopped {
            self.crash();
        }
        stopped
    }

    /// The rows the replay leaves: what the next life would find.
    pub fn into_rows(mut self) -> Vec<TableRow> {
        let mut lives = self.lives.take().expect("a replay with lives");
        drop(self);
        stored(&*(lives.open)())
    }

    /// The same, of a shard without a store.
    pub fn bare(mut shard: Shard) -> Self {
        shard.trace_slices(true);
        Self {
            id: shard.id(),
            applied: Vec::new(),
            asked: BTreeMap::new(),
            fresh: Vec::new(),
            marked: BTreeSet::new(),
            shard,
            store: None,
            lives: None,
            follow: false,
            eager: false,
            traced: false,
            kinds: (0, 0),
            again: false,
            sequence: Vec::new(),
            ends: [0; 11],
            exits: Vec::new(),
            spawned: BTreeSet::new(),
            exited: BTreeSet::new(),
            next: next_of(WORLD).iter().map(|module| *module.hash()).collect(),
            upgraded: false,
            started: None,
        }
    }

    fn number(&mut self, value: u64) {
        self.sequence.extend_from_slice(&value.to_le_bytes());
    }

    fn term(&mut self, term: &Term) {
        let bytes = encode_document(term, Context::Storage, usize::MAX).expect("encodes");
        self.number(bytes.len() as u64);
        self.sequence.extend_from_slice(&bytes);
    }

    /// Adds what the shard has recorded to the sequence, and checks that
    /// the shard agrees with itself and with what it has recorded.
    fn record(&mut self) {
        // A host takes the trace when it likes: here after every step.
        for record in self.shard.traced().1 {
            self.kinds.0 |= 1
                << match record {
                    Traced::Time(_) => 1,
                    Traced::Slice { .. } => 2,
                    Traced::Turn { .. } => 3,
                    Traced::Sent { .. } => 4,
                    Traced::Taken { .. } => 5,
                    Traced::Arrived { .. } => 6,
                    Traced::Call { .. } => 7,
                    Traced::Reply { .. } => 8,
                    Traced::Exit { .. } => 9,
                };
            self.kinds.1 += 1;
        }
        for record in self.shard.take_records() {
            match record {
                Record::Spawned {
                    pid,
                    parent,
                    priority,
                    durable,
                } => {
                    assert!(self.spawned.insert(pid), "{pid:?} began twice");
                    self.sequence.push(1);
                    self.number(pid.serial.get());
                    self.number(parent.map_or(0, |parent| parent.serial.get()));
                    self.sequence.extend([priority as u8, u8::from(durable)]);
                }
                Record::Exited { pid, exit, remains } => {
                    assert!(self.spawned.contains(&pid), "{pid:?} ended and never began");
                    assert!(self.exited.insert(pid), "{pid:?} ended twice");
                    self.sequence.push(2);
                    self.number(pid.serial.get());
                    let kind = match &exit {
                        Exit::Normal => 0,
                        Exit::Raised { class, .. } => match class {
                            Class::Error => 1,
                            Class::Exit => 2,
                            Class::Throw => 3,
                        },
                        Exit::HeapLimit => 4,
                        Exit::TurnLimit => 5,
                        Exit::MailboxFull => 6,
                        Exit::NameConflict => 7,
                        Exit::Signal(_) => 8,
                        Exit::SystemLimit => 9,
                        Exit::OutboxFull => 10,
                        // The world is valid code that uses what exists.
                        Exit::Unsupported(_) | Exit::Fault(_) => {
                            panic!("{pid:?} ended with {exit:?}")
                        }
                    };
                    self.sequence.push(kind);
                    self.ends[usize::from(kind)] += 1;
                    let reason = match &exit {
                        Exit::Raised { reason, .. } => Some(
                            remains
                                .arena()
                                .export(*reason, self.shard.atoms())
                                .expect("a reason is a term"),
                        ),
                        Exit::Signal(reason) => Some(reason.term().expect("a reason is a term")),
                        _ => None,
                    };
                    if let Some(term) = &reason {
                        self.term(term);
                    }
                    self.exits.push((pid, reason));
                }
                Record::Slice {
                    pid,
                    reductions,
                    beyond,
                } => {
                    self.sequence.push(3);
                    self.number(pid.serial.get());
                    self.number(reductions);
                    self.number(beyond);
                }
                Record::Wanted { .. } => panic!("no host of the simulation gives a module"),
                Record::Applied { peer, mark } => {
                    self.sequence.push(4);
                    self.number(u64::from(peer));
                    self.number(mark.0);
                    self.number(mark.1);
                    self.applied.push((peer, mark));
                }
                Record::Requested(request) => {
                    self.sequence.push(5);
                    self.number(request.reference.serial.get());
                    self.number(request.actor.serial.get());
                    self.number(request.turn);
                    self.number(u64::from(request.index));
                    self.sequence
                        .extend([request.function, request.class as u8]);
                    self.number(request.until);
                    self.number(request.arguments.len() as u64);
                    self.sequence.extend_from_slice(request.name.as_bytes());
                    self.sequence.extend_from_slice(&request.arguments);
                    assert_eq!(request.key().matches('.').count(), 3);
                    self.fresh.push(*request);
                }
                Record::Unwanted { reference } => {
                    self.sequence.push(6);
                    self.number(reference.serial.get());
                    let before = self.fresh.len();
                    self.fresh.retain(|request| request.reference != reference);
                    assert!(
                        self.asked.remove(&reference.serial.get()).is_some()
                            != (self.fresh.len() < before),
                        "a request that was not given is not wanted"
                    );
                }
            }
        }
        // A shard that has stopped is to be dropped: nothing of it holds.
        if self.shard.stopped().is_some() {
            return;
        }
        if self.eager {
            // Asking for its continuation loads an actor, and does
            // nothing else: those the step began among them.
            for pid in self.spawned.difference(&self.exited) {
                let _ = self.shard.continuation(*pid);
            }
            if self.shard.stopped().is_some() {
                return;
            }
        }
        if let Err(what) = self.shard.check() {
            panic!("the shard does not agree with itself: {what}");
        }
        if let Err(what) = self.shard.check_stored() {
            panic!("the store does not hold the shard: {what}");
        }
        // While the last turn of an actor commits, the records of what it
        // did are kept back, and so is that of its exit. While a recovery
        // is under way, not every actor is in memory.
        if !self.shard.is_settled() || self.shard.is_recovering() {
            return;
        }
        // The actors are those that began and did not end: as many, and
        // each of them is there.
        assert_eq!(
            self.shard.actors(),
            self.spawned.len() - self.exited.len(),
            "the actors are not as many as began and did not end"
        );
        for pid in self.spawned.difference(&self.exited) {
            assert!(
                self.shard.mailbox(*pid).is_some(),
                "{pid:?} is gone and did not end"
            );
        }
        // What admission counts is the same whatever is in memory, with
        // a store or without one (specification §7.6).
        self.number(self.shard.memory().0);
        // And so is what the shard says of its load (contract 10 §3.1).
        let busy = self.shard.busy();
        self.number(busy.runnable as u64);
        self.number(busy.since.map_or(0, |since| since + 1));
        self.number(busy.requests as u64);
        // And what it says of itself and of one of its actors, which is
        // read for it if it is in the store only (contract 10 §4.2,
        // §4.3). Which one follows from what the shard is, and not from
        // how many steps led there: a run with a loss has others.
        let whole = self.shard.whole();
        for count in [whole.actors, whole.admitted, whole.runnable, whole.requests] {
            self.number(count);
        }
        let alive = self.spawned.difference(&self.exited);
        let count = alive.clone().count().max(1);
        let which = usize::try_from(whole.admitted % count as u64).unwrap_or(0);
        if let Some(pid) = alive.clone().nth(which) {
            let seen = self.shard.inspect(pid.serial).expect("it is alive");
            self.number(seen.status as u64);
            self.number(u64::from(seen.durable) + 2 * u64::from(seen.trap_exit));
            for count in [
                u64::from(seen.release),
                seen.mailbox,
                seen.mailbox_bytes,
                seen.words,
                seen.links,
                seen.monitors,
                seen.requests,
                seen.name.map_or(0, |name| u64::from(name) + 1),
            ] {
                self.number(count);
            }
        }
    }

    /// The actors that began and have not ended, in the order of their
    /// serials.
    pub fn alive(&self) -> impl Iterator<Item = Id> + '_ {
        self.spawned.difference(&self.exited).copied()
    }

    /// Spawns `module:function` on `arguments` from outside, as an event.
    pub fn spawn(&mut self, module: &str, function: &str, arguments: &[Term]) -> Id {
        let atom = |name| {
            self.shard
                .atoms()
                .lookup(name)
                .expect("an atom of the world")
        };
        let (module, function) = (atom(module), atom(function));
        let pid = self
            .shard
            .spawn(module, function, arguments, Priority::Normal)
            .expect("spawns");
        self.sequence.push(0);
        self.number(pid.serial.get());
        self.record();
        self.revive();
        pid
    }

    /// The actor an event about `serial` is about.
    fn about(&self, serial: u64) -> Id {
        if self.follow && self.again {
            let alive = self.spawned.difference(&self.exited);
            let count = alive.clone().count();
            if count > 0 {
                let nth = usize::try_from(serial).expect("a small serial") % count;
                return *alive.clone().nth(nth).expect("one of them");
            }
        }
        Id::new(self.id, serial).expect("a serial")
    }

    /// After a run: what the shard recorded is the host's to act on
    /// once nothing is left open, which a run that leaves the shard
    /// settled has seen to ([`Shard::persist`]).
    fn committed(&mut self) {
        if self.shard.stopped().is_some() || !self.shard.is_settled() {
            return;
        }
        for serial in core::mem::take(&mut self.marked) {
            if let Some(request) = self.asked.get_mut(&serial) {
                request.begun = request.class == host::Class::Once;
            }
        }
        for request in self.fresh.drain(..) {
            let reference = request.reference.serial.get();
            assert!(
                self.asked.insert(reference, request).is_none(),
                "a request was given twice"
            );
        }
    }

    /// The request at `place` among those the host holds.
    fn asked_at(&self, place: u64) -> Option<Id> {
        let place = usize::try_from(place).ok()? % self.asked.len().max(1);
        self.asked
            .values()
            .nth(place)
            .map(|request| request.reference)
    }

    /// Does `event` to the shard.
    pub fn apply(&mut self, event: &Event) {
        self.come_to(event);
    }

    /// Does `event` to the shard, and gives what it came to, as the
    /// commit sequence has it.
    pub fn come_to(&mut self, event: &Event) -> u64 {
        let came_to = match event {
            Event::Spawn(function, arguments) => {
                match spawn(&mut self.shard, function, arguments) {
                    Ok(pid) => {
                        self.started = Some(pid);
                        pid.serial.get()
                    }
                    Err(SpawnError::Undefined) => panic!("the world has no {function}"),
                    Err(SpawnError::BadArg) => u64::MAX,
                    Err(SpawnError::SystemLimit) => u64::MAX - 1,
                    Err(SpawnError::Stopped) => u64::MAX - 2,
                }
            }
            Event::Adopt(function, arguments) => {
                match adopt(&mut self.shard, function, arguments) {
                    Ok(pid) => {
                        self.started = Some(pid);
                        pid.serial.get()
                    }
                    Err(SpawnError::Undefined) => panic!("the world has no {function}"),
                    Err(SpawnError::BadArg) => u64::MAX,
                    Err(SpawnError::SystemLimit) => u64::MAX - 1,
                    Err(SpawnError::Stopped) => u64::MAX - 2,
                }
            }
            Event::Send(serial, message) => match self.shard.send(self.about(*serial), message) {
                Ok(()) => 0,
                Err(SendError::SystemLimit) => 1,
                Err(SendError::MailboxFull) => 2,
                Err(SendError::NoActor) => 3,
                Err(SendError::Stopped) => 4,
            },
            Event::Kill(serial) => u64::from(self.shard.kill(self.about(*serial))),
            Event::Collect(serial) => u64::from(self.shard.request_collection(self.about(*serial))),
            Event::Register(name, serial) => {
                u64::from(self.shard.register(name, self.about(*serial)))
            }
            Event::Advance(by) => {
                let now = self.shard.now() + by;
                self.shard.advance(now) as u64
            }
            Event::Run(slices) => {
                let mut ran = 0;
                for _ in 0..*slices {
                    ran += 1;
                    let progress = self.shard.run();
                    self.record();
                    self.committed();
                    if progress != Progress::More {
                        break;
                    }
                }
                ran
            }
            Event::Deliver(batch) => match self.shard.deliver(batch) {
                Ok(()) => 0,
                Err(DeliverError::Busy) => 1,
                Err(DeliverError::BadBatch) => 2,
                Err(DeliverError::BadVersion) => 3,
                Err(DeliverError::Stopped) => 4,
            },
            Event::Acked(peer, mark) => match self.shard.acked(*peer, *mark) {
                Ok(()) => 0,
                Err(AckError::BadInput) => 1,
                Err(AckError::Stopped) => 2,
            },
            Event::Crash => {
                self.crash();
                self.lost() as u64
            }
            Event::Begin(place) => match self.asked_at(*place) {
                Some(reference) => {
                    let begun = self.shard.begun(reference);
                    if begun {
                        self.marked.insert(reference.serial.get());
                    }
                    1 + u64::from(begun)
                }
                None => 0,
            },
            Event::Answer(place, value) => match self.asked_at(*place) {
                Some(reference) => {
                    // A host says first that it makes a request that is
                    // made once at most, and makes it when that is
                    // committed: until then it has no result to give.
                    let serial = reference.serial.get();
                    let waits = self.asked.get(&serial).is_some_and(|request| {
                        request.class == host::Class::Once && !request.begun
                    });
                    if waits {
                        let begun = self.shard.begun(reference);
                        if begun {
                            self.marked.insert(serial);
                        }
                        return self.came_to(4 + u64::from(begun));
                    }
                    let begun = self.shard.begun(reference);
                    let atom = |name: &str| Term::atom(name).expect("an atom");
                    let result = match value {
                        0 => vec![atom("error"), atom("not_found")],
                        value => vec![atom("ok"), Term::Integer(*value)],
                    };
                    let result = Term::tuple(result).expect("a tuple");
                    let given = self.shard.result(reference, &result);
                    self.asked.remove(&reference.serial.get());
                    match (begun, given) {
                        (true, Ok(true)) => 1,
                        (_, Ok(false)) => 2,
                        (_, Err(ResultError::Stopped)) | (false, _) => 3,
                        (true, Err(ResultError::BadInput)) => panic!("a result was refused"),
                    }
                }
                None => 0,
            },
            Event::Upgrade(serial) => {
                let to = match serial {
                    0 => self.started,
                    serial => Some(self.about(*serial)),
                };
                // A shard that has stopped is declared nothing: its
                // next life is.
                let declared = self.upgraded
                    || (self.shard.stopped().is_none()
                        && self.shard.declare(1, &self.next).is_ok());
                // What a host knows of its releases is not the shard's
                // to lose, and no part of what the event came to.
                self.upgraded = declared;
                let message =
                    Term::tuple(vec![atom("upgrade"), Term::Integer(1)]).expect("a tuple");
                match to {
                    Some(to) if declared => match self.shard.send(to, &message) {
                        Ok(()) => 0,
                        Err(SendError::SystemLimit) => 1,
                        Err(SendError::MailboxFull) => 2,
                        Err(SendError::NoActor) => 3,
                        Err(SendError::Stopped) => 4,
                    },
                    _ => 5,
                }
            }
            Event::Fail(writes) => {
                let lives = self.lives.as_ref().expect("a replay with lives");
                lives.fuse.fail_after(*writes);
                0
            }
        };
        self.came_to(came_to)
    }

    /// Records what an event came to, and what the shard did of it.
    fn came_to(&mut self, came_to: u64) -> u64 {
        self.sequence.push(0);
        self.number(came_to);
        self.record();
        // A shard whose store failed is dropped, and the next activated
        // (contract 06 §9.1).
        self.revive();
        came_to
    }

    /// Runs until nothing is runnable and no timeout is left, or
    /// [`SETTLE`] shard slices have been run. Returns whether it came to
    /// rest.
    pub fn settle(&mut self) -> bool {
        for _ in 0..SETTLE {
            let progress = self.shard.run();
            self.record();
            self.committed();
            match progress {
                Progress::More => continue,
                Progress::Stopped if self.revive() => continue,
                Progress::Stopped => return false,
                Progress::Idle => {}
            }
            let Some(time) = self.shard.next_timer() else {
                return true;
            };
            self.shard.advance(time);
            self.record();
            self.revive();
        }
        false
    }
}

/// Replays `log` to its end, over a store.
pub fn run(log: &Log) -> Replay {
    finish(Replay::new(log.config), log)
}

/// Replays `log` to its end with a shard that has no store.
pub fn run_bare(log: &Log) -> Replay {
    run_in(shard(log.config), log)
}

/// Replays `log` to its end with `shard`, over whatever store it has.
pub fn run_in(shard: Shard, log: &Log) -> Replay {
    finish(Replay::bare(shard), log)
}

/// Replays `log` to its end over a store in memory, with a shard after
/// each that is lost.
pub fn run_lives(log: &Log) -> Replay {
    finish(Replay::with_lives(log.config), log)
}

/// Replays `log` to its end with `replay`.
pub fn run_in_replay(replay: Replay, log: &Log) -> Replay {
    finish(replay, log)
}

/// Replays `events` as a host that gives again what was not committed
/// when a shard is lost (contract 06 §6.1): the events since the last one
/// after which something had been committed and no transaction was open.
/// An event that wrote nothing is so given again too: a spawn from
/// outside, whose actor is volatile. Then to rest, in the same way. The
/// first shard fails after `fuses[0]` more writes, the next after
/// `fuses[1]` of its own, its activation among them, and so on. A run of
/// shard slices must be of one: with more, a slice could commit and the
/// next be lost in one event.
///
/// An event that is given again is about the actor it was about: the
/// replay does not follow the actors of a later life here.
///
/// Returns the replay with only the exits that were committed, and
/// whether it came to rest.
pub fn drive(mut replay: Replay, events: &[Event], fuses: &[u64]) -> (Replay, bool) {
    replay.follow = false;
    let fuse = {
        let lives = replay.lives.as_mut().expect("a replay with lives");
        lives.fuses = fuses.iter().skip(1).copied().collect();
        lives.fuse.late(lives.late && fuses.len() == 1);
        lives.fuse.clone()
    };
    if let Some(first) = fuses.first() {
        fuse.fail_after(*first);
    }
    // The events before `durable` are committed, and so are the first
    // `exits` exits: as of commit number `commits` of this life.
    let (mut at, mut durable, mut exits, mut past) = (0, 0, 0, 0);
    let mut commits = fuse.commits();
    let rested = loop {
        let lost = replay.lost();
        if let Some(event) = events.get(at) {
            assert!(
                !matches!(event, Event::Crash | Event::Fail(_)),
                "what is given again would be lost again"
            );
            assert!(!matches!(event, Event::Run(slices) if *slices != 1));
            replay.apply(event);
            at += 1;
        } else if !replay.shard.is_runnable() {
            // Past the log, time goes on to the next timeout.
            let Some(time) = replay.shard.next_timer() else {
                break true;
            };
            replay.apply(&Event::Advance(time.saturating_sub(replay.shard.now())));
        } else if past == SETTLE {
            break false;
        } else {
            past += 1;
            replay.apply(&Event::Run(1));
        }
        if replay.lost() != lost {
            // What the lost life said and did not commit was not said.
            let lives = replay.lives.as_ref().expect("lives");
            let until = lives.losses[lost].exits;
            replay.exits.drain(exits..until);
            at = durable;
            commits = fuse.commits();
        } else if !fuse.is_open() && fuse.commits() != commits {
            durable = at;
            exits = replay.exits.len();
            commits = fuse.commits();
        }
    };
    (replay, rested)
}

/// What the loss of a shard at one write led to.
pub struct Lost {
    /// What the loss left.
    pub loss: Loss,
    /// The commit sequence from the loss on.
    pub tail: Vec<u8>,
    /// The rows at the end.
    pub end: Vec<TableRow>,
}

/// Replays `events` with [`drive`], by the replay of `make`, and loses
/// the shards as `fuses` say. `None` if the last of them never burnt:
/// that life did not write as much.
pub fn lose(make: &dyn Fn() -> Replay, events: &[Event], fuses: &[u64]) -> Option<Lost> {
    let (replay, _) = drive(make(), events, fuses);
    let loss = replay.lives.as_ref()?.losses.get(fuses.len() - 1)?.clone();
    let tail = replay.sequence[loss.sequence..].to_vec();
    let end = replay.into_rows();
    Some(Lost { loss, tail, end })
}

/// How many shards a [`sweep`] lost; between how many pairs of commits;
/// and how many commits it also lost as they returned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    pub losses: usize,
    pub between: usize,
    pub late: usize,
}

/// Loses a shard at each of `writes`, in the life after those that
/// `before` ends, and holds the losses against each other (contract 06
/// §6.4): what a loss leaves is the last transaction that was committed,
/// so every loss between the same two commits must leave the same rows
/// and lead to the same commit sequence and the same rows at the end.
/// With `commits`, each commit is also made and said to have failed,
/// which must leave the rows of a loss after it; `writes` must then be
/// every write from 0 up.
///
/// This holds of any shard over a store whose transactions are whole
/// and whose recovery is the same each time: it is what catches a store
/// that keeps half a transaction. That the state a loss leaves is one
/// the shard can go on from is for the checks of the replay, which
/// every life of every loss here is under, and for what the actors come
/// to (`tests/crash.rs`).
///
/// Returns what was lost, or what differed.
pub fn sweep(
    make: &dyn Fn() -> Replay,
    events: &[Event],
    before: &[u64],
    writes: impl Iterator<Item = u64>,
    commits: bool,
) -> Result<Swept, String> {
    let at = |write: u64| -> Vec<u64> { before.iter().copied().chain([write]).collect() };
    // The first loss after each number of commits, and the last write
    // that was one: the commit itself.
    let mut firsts: BTreeMap<u64, (Lost, u64)> = BTreeMap::new();
    let mut losses = 0;
    for write in writes {
        let Some(lost) = lose(make, events, &at(write)) else {
            break;
        };
        losses += 1;
        let commits = lost.loss.commits;
        let Some((first, last)) = firsts.get_mut(&commits) else {
            firsts.insert(commits, (lost, write));
            continue;
        };
        *last = write;
        let differs = if first.loss.rows != lost.loss.rows {
            "leaves other rows than"
        } else if first.tail != lost.tail {
            "leads to another commit sequence than"
        } else if first.end != lost.end {
            "ends with other rows than"
        } else {
            continue;
        };
        return Err(format!(
            "a loss at write {write}, after {commits} commits, {differs} the first after them"
        ));
    }
    let mut late = 0;
    if commits {
        for (commits, (_, last)) in &firsts {
            let Some((next, _)) = firsts.get(&(commits + 1)) else {
                continue;
            };
            // The same replay, but the commit at this write is made. Its
            // host does not know that, and gives again what the commit
            // held: only the rows are compared.
            let made = || {
                let mut replay = make();
                replay.lives.as_mut().expect("lives").late = true;
                replay
            };
            let lost = lose(&made, events, &at(*last)).expect("it burnt before");
            if lost.loss.commits != commits + 1 {
                return Err(format!(
                    "write {last} is the last after {commits} commits and is no commit"
                ));
            }
            late += 1;
            if lost.loss.rows != next.loss.rows {
                return Err(format!(
                    "commit {} was made, and the loss as it returned does not leave its rows",
                    commits + 1
                ));
            }
        }
    }
    Ok(Swept {
        losses,
        between: firsts.len(),
        late,
    })
}

/// Loses the shard of `log` after every event of the run that committed
/// something, to its rest: each time a second shard is activated over a
/// store that holds what was committed then, recovers, and takes the
/// events that were still to come. Every other time it takes them while
/// it recovers (contract 06 §7.3). All of it under the checks of a
/// replay.
///
/// Returns the digest of the commit sequences of the second lives, and
/// how many there were.
pub fn lose_at_every_commit(log: &Log) -> (u64, u64) {
    let events = steps(log);
    let mut first = Replay::new(log.config);
    let store = first.store.clone().expect("a store");
    store.keep_committed();
    let (mut commits, mut lives, mut all) = (store.commits(), 0, Vec::new());
    let (mut at, mut past) = (0, 0);
    loop {
        if let Some(event) = events.get(at) {
            first.apply(event);
            at += 1;
        } else if !first.shard.is_runnable() {
            let Some(time) = first.shard.next_timer() else {
                break;
            };
            first.apply(&Event::Advance(time.saturating_sub(first.shard.now())));
        } else if past == SETTLE {
            break;
        } else {
            past += 1;
            first.apply(&Event::Run(1));
        }
        if store.commits() == commits {
            continue;
        }
        commits = store.commits();
        let mut left = MemoryStore::new();
        for (table, key, value) in store.committed().expect("kept") {
            left.put(&table, &key, &value).expect("puts");
        }
        left.commit().expect("commits");
        let mut second = Replay::recovering(shard_over(log.config, &left), left);
        (second.follow, second.again) = (true, true);
        lives += 1;
        if lives % 2 == 0 {
            while second.shard.is_recovering() {
                second.apply(&Event::Run(1));
            }
        }
        for event in &events[at..] {
            second.apply(event);
        }
        while second.shard.is_recovering() {
            second.apply(&Event::Run(1));
        }
        all.extend_from_slice(&digest(&second.sequence).to_le_bytes());
    }
    (digest(&all), lives)
}

fn finish(mut replay: Replay, log: &Log) -> Replay {
    for event in &log.events {
        replay.apply(event);
    }
    let rested = replay.settle();
    // What is left: whether it came to rest, the actors, and the time.
    replay.sequence.push(u8::from(rested));
    let (actors, now) = (replay.shard.actors() as u64, replay.shard.now());
    replay.number(actors);
    replay.number(now);
    replay
}

/// Replays `log` and gives its commit sequence.
pub fn replay(log: &Log) -> Vec<u8> {
    run(log).sequence
}

/// A short name for a commit sequence (FNV-1a, 64 bits).
pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}
