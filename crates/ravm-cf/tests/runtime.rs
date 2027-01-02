//! What is behind the exports of the module (contract 07 §3 to §5), run
//! natively over a host that keeps its store in memory: the layouts of
//! the calls, what is refused, what leaves the shard and when, and that
//! the rows are those a shard writes without the boundary.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ravm_cf::host::{DELETE, DELETE_FROM, DELETE_RANGE, FAILED, Host, HostStore, NONE, PUT};
use ravm_cf::runtime::{APPLIED, BEGAN, ENDED, REQUESTED, Refusal, Runtime, UNWANTED};
use ravm_core::atoms::AtomTable;
use ravm_core::channel;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::pending::Pending;
use ravm_core::shard::{Config, Priority, Progress, Shard};
use ravm_core::store::{MemoryStore, Store};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, DecodeOptions, decode_document, encode_document};
use ravm_format::term::{Id, Term};
use ravm_format::wire::{Reader, write_uleb};

const COUNTER: &str = include_str!("../../ravm-host/examples/durable_counter.rasm");

/// Actors for what the counter does not show.
const PROGRAM: &str = "
module t abi 1

; Waits Wait for a message and ends with it, or with `timed_out`.
func timed/1 export locals 1 stack 2
    LOAD_LOCAL 0
    RECEIVE @late
    RAISE exit
late:
    ATOM timed_out
    RAISE exit
end

; Sends the Pid it is sent the atom `hello`, and ends.
func greet/0 export locals 0 stack 2
    ATOM infinity
    RECEIVE @none
    ATOM hello
    SEND
    NIL
    RETURN
none:
    NIL
    RETURN
end

; Ends with itself as the reason of an error.
func own/0 export locals 0 stack 1
    SELF
    RAISE error
end

; Sends the Pid it is given what it is given with it, and ends.
func tell/2 export locals 2 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    SEND
    NIL
    RETURN
end

; Returns what it is given.
func same/1 export locals 1 stack 1
    LOAD_LOCAL 0
    RETURN
end

; Each ends with a closure in the reason of an error: the reason itself,
; and in a tuple, a list and a map.
func closure/0 export locals 0 stack 1
    MAKE_CLOSURE same/1 0
    RAISE error
end

func in_tuple/0 export locals 0 stack 2
    ATOM a
    MAKE_CLOSURE same/1 0
    MAKE_TUPLE 2
    RAISE error
end

func in_list/0 export locals 0 stack 2
    MAKE_CLOSURE same/1 0
    NIL
    CONS
    RAISE error
end

func in_map/0 export locals 0 stack 2
    ATOM a
    MAKE_CLOSURE same/1 0
    MAKE_MAP 1
    RAISE error
end
";

/// Actors that call the host (contract 09), each started with a map of
/// capabilities.
const CALLERS: &str = "
module h abi 1
const <<98,97,115,101>>             ; base
const <<114,97,110,100,111,109>>    ; random
const <<108,111,103>>               ; log
const <<115,101,108,101,99,116,32,49>>  ; a statement
const #{}
const <<97,32,108,105,110,101>>     ; a line
const <<98,117,99,107,101,116>>     ; bucket
const <<107>>                       ; a key
const #{timeout => 50}

; Draws four bytes and writes a line: ends with {drew, Bytes}.
func draw/1 export locals 1 stack 4
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    INT 4
    HOST_CALL random.bytes 2
    STORE_LOCAL 1
    LOAD_LOCAL 0
    CONST 2
    MAP_GET @none
    ATOM warn
    CONST 5
    HOST_CALL log.write 3
    POP
    ATOM drew
    LOAD_LOCAL 1
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Runs a statement, which is made once at most: ends with {wrote, Result}.
func write/1 export locals 0 stack 5
    LOAD_LOCAL 0
    CONST 0
    MAP_GET @none
    CONST 3
    NIL
    CONST 4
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

; Asks for an object, with 50 ms for it: ends with {got, Result}.
func get/1 export locals 0 stack 5
    LOAD_LOCAL 0
    CONST 6
    MAP_GET @none
    CONST 7
    CONST 8
    HOST_CALL r2.get 3
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    ATOM got
    SWAP
    MAKE_TUPLE 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Sends the Pid it is about what it is given, if it has a database.
func tell/3 export locals 0 stack 2
    LOAD_LOCAL 1
    CONST 0
    MAP_GET @none
    POP
    LOAD_LOCAL 0
    LOAD_LOCAL 2
    SEND
    NIL
    RETURN
none:
    ATOM none
    RAISE exit
end

; Ends with how many resources it was granted.
func count/1 export locals 0 stack 2
    ATOM granted
    LOAD_LOCAL 0
    SIZE
    MAKE_TUPLE 2
    RAISE exit
end
";

/// A host whose store is in memory: the imports of contract 07 §4.
#[derive(Debug, Clone, Default)]
struct Fake {
    store: MemoryStore,
    /// What the last read found, until it is taken.
    found: Rc<RefCell<Option<Vec<u8>>>>,
    /// Whether reads and commits fail.
    fails: Rc<Cell<bool>>,
    /// The transactions it was given, as they came.
    given: Rc<RefCell<Vec<Vec<u8>>>>,
    /// How many random bytes it gave, and the lines of the log.
    drawn: Rc<Cell<u8>>,
    lines: Rc<RefCell<Vec<(u8, String)>>>,
}

impl Fake {
    /// Keeps a row for `take`, and gives its lengths as a search does.
    fn keep(&self, row: Option<(Vec<u8>, Vec<u8>)>) -> i64 {
        let Some((key, value)) = row else {
            return NONE;
        };
        let lengths = (key.len() as i64) << 32 | value.len() as i64;
        *self.found.borrow_mut() = Some([key, value].concat());
        lengths
    }

    /// Does the writes of a transaction, in their order.
    fn write(&self, writes: &[u8]) -> Option<()> {
        let mut store = self.store.clone();
        let mut input = Reader::new(writes);
        let part = |input: &mut Reader<'_>| -> Option<Vec<u8>> {
            let length = usize::try_from(input.uleb64().ok()?).ok()?;
            input.bytes(length).ok().map(<[u8]>::to_vec)
        };
        while input.remaining() > 0 {
            let tag = input.u8().ok()?;
            let table = String::from_utf8(part(&mut input)?).ok()?;
            let first = part(&mut input)?;
            match tag {
                PUT => store.put(&table, &first, &part(&mut input)?).ok()?,
                DELETE => store.delete(&table, &first).ok()?,
                DELETE_RANGE => {
                    let to = part(&mut input)?;
                    store.delete_range(&table, &first, Some(&to)).ok()?;
                }
                DELETE_FROM => store.delete_range(&table, &first, None).ok()?,
                _ => return None,
            }
        }
        store.commit().ok()
    }
}

impl Host for Fake {
    fn get(&self, table: &str, key: &[u8]) -> i64 {
        if self.fails.get() {
            return FAILED;
        }
        match self.store.get(table, key) {
            Ok(Some(value)) => {
                let length = value.len() as i64;
                *self.found.borrow_mut() = Some(value);
                length
            }
            Ok(None) => NONE,
            Err(_) => FAILED,
        }
    }

    fn next(&self, table: &str, from: &[u8]) -> i64 {
        if self.fails.get() {
            return FAILED;
        }
        self.store
            .next(table, from)
            .map_or(FAILED, |row| self.keep(row))
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> i64 {
        if self.fails.get() {
            return FAILED;
        }
        self.store
            .prev(table, before)
            .map_or(FAILED, |row| self.keep(row))
    }

    fn take(&self, into: &mut [u8]) -> i32 {
        match self.found.borrow_mut().take() {
            Some(found) if found.len() == into.len() => {
                into.copy_from_slice(&found);
                0
            }
            _ => -1,
        }
    }

    fn commit(&self, writes: &[u8]) -> i32 {
        if self.fails.get() {
            return -2;
        }
        self.given.borrow_mut().push(writes.to_vec());
        if self.write(writes).is_some() {
            0
        } else {
            self.store.lose();
            -2
        }
    }

    // The bytes count up, so that a test knows them.
    fn random(&self, into: &mut [u8]) {
        for byte in into {
            self.drawn.set(self.drawn.get() + 1);
            *byte = self.drawn.get();
        }
    }

    fn log(&self, level: u8, line: &[u8]) {
        let line = String::from_utf8(line.to_vec()).expect("a line is text");
        self.lines.borrow_mut().push((level, line));
    }
}

fn module(source: &str) -> Module {
    assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles")
}

/// `bytes`: a length and the bytes.
fn bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    write_uleb(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn document(term: &Term) -> Vec<u8> {
    encode_document(term, Context::Storage, usize::MAX).expect("encodes")
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

/// The input of `ravm_open`.
fn opening(shard: u32, now: u64, config: &[(u8, u64)]) -> Vec<u8> {
    let mut input = shard.to_le_bytes().to_vec();
    input.extend_from_slice(&now.to_le_bytes());
    write_uleb(&mut input, config.len() as u64);
    for (id, value) in config {
        input.push(*id);
        write_uleb(&mut input, *value);
    }
    input
}

/// The input of `ravm_spawn`.
fn spawning(module: &str, function: &str, arguments: &[Term]) -> Vec<u8> {
    spawning_as(module, function, arguments, false)
}

/// The input of `ravm_spawn`, for a durable actor when `durable`.
fn spawning_as(module: &str, function: &str, arguments: &[Term], durable: bool) -> Vec<u8> {
    let mut input = Vec::new();
    bytes(&mut input, module.as_bytes());
    bytes(&mut input, function.as_bytes());
    input.push(2);
    input.push(u8::from(durable));
    write_uleb(&mut input, arguments.len() as u64);
    for argument in arguments {
        bytes(&mut input, &document(argument));
    }
    input
}

/// The input of `ravm_send`.
fn sending(serial: u64, message: &Term) -> Vec<u8> {
    let mut input = serial.to_le_bytes().to_vec();
    bytes(&mut input, &document(message));
    input
}

/// An instance over `host` with the two programs loaded and the shard 1
/// activated; and what `ravm_open` gave.
fn opened(host: &Fake, config: &[(u8, u64)]) -> (Runtime<Fake>, Vec<u8>) {
    opened_as(host, 1, config)
}

/// The same, with the shard `shard` activated.
fn opened_as(host: &Fake, shard: u32, config: &[(u8, u64)]) -> (Runtime<Fake>, Vec<u8>) {
    let mut runtime = Runtime::new(host.clone());
    for source in [COUNTER, PROGRAM] {
        let module = module(source);
        let identity = runtime.load(module.as_bytes()).expect("loads");
        assert_eq!(identity, module.hash());
    }
    let output = runtime.open(&opening(shard, 0, config)).expect("opens");
    (runtime, output)
}

fn spawn(runtime: &mut Runtime<Fake>, module: &str, function: &str, arguments: &[Term]) -> u64 {
    let output = runtime
        .spawn(&spawning(module, function, arguments))
        .expect("spawns");
    u64::from_le_bytes(output.try_into().expect("a serial"))
}

fn whereis(runtime: &mut Runtime<Fake>, name: &str) -> u64 {
    let mut input = Vec::new();
    bytes(&mut input, name.as_bytes());
    let output = runtime.whereis(&input).expect("answers");
    u64::from_le_bytes(output.try_into().expect("a serial"))
}

/// `ravm_status`: the counts and flags, whose last is what the actors in
/// memory hold, and after them the part of it that spawning is held
/// against, the two caps and the shard's number.
fn status(runtime: &mut Runtime<Fake>) -> (Vec<u8>, [u64; 4]) {
    let (counts, rest, _) = status_of(runtime);
    (counts, rest)
}

/// The same, with the volatile actors that are alive.
fn status_of(runtime: &mut Runtime<Fake>) -> (Vec<u8>, [u64; 4], u64) {
    let output = runtime.status().expect("a status");
    let mut input = Reader::new(&output);
    let mut counts = Vec::new();
    for field in 0..6 {
        counts.push(if (2..5).contains(&field) {
            input.u8().expect("a flag")
        } else {
            u8::try_from(input.uleb64().expect("a count")).expect("a small count")
        });
    }
    let rest = [(); 4].map(|()| input.uleb64().expect("a count"));
    let volatile = input.uleb64().expect("a count");
    assert_eq!(input.remaining(), 0);
    (counts, rest, volatile)
}

/// Runs the shard until no actor is runnable.
fn rest(runtime: &mut Runtime<Fake>) {
    while runtime.run().expect("runs") == 1 {}
}

/// A record of `ravm_take`.
#[derive(Debug, PartialEq)]
enum News {
    Began {
        serial: u64,
        parent: u64,
        priority: u8,
        durable: bool,
    },
    Ended {
        serial: u64,
        how: u8,
        reason: Option<Term>,
    },
    Applied {
        peer: u32,
        mark: (u64, u64),
    },
    Requested {
        reference: u64,
        actor: u64,
        /// The turn and the index in it.
        key: (u64, u64),
        function: u8,
        class: u8,
        until: i64,
        name: String,
        /// How many arguments, and their bytes.
        arguments: (u64, Vec<u8>),
    },
    Unwanted {
        reference: u64,
    },
}

/// The records `ravm_take` gives now.
fn news(runtime: &mut Runtime<Fake>) -> Vec<News> {
    let output = runtime.take().expect("gives");
    let mut input = Reader::new(&output);
    let serial = |input: &mut Reader<'_>| u64::from_le_bytes(input.array().expect("a serial"));
    let mut news = Vec::new();
    while input.remaining() > 0 {
        match input.u8().expect("a tag") {
            BEGAN => news.push(News::Began {
                serial: serial(&mut input),
                parent: serial(&mut input),
                priority: input.u8().expect("a priority"),
                durable: input.u8().expect("a flag") == 1,
            }),
            ENDED => {
                let serial = serial(&mut input);
                let how = input.u8().expect("how");
                let reason = matches!(how, 1..=3 | 8).then(|| {
                    let length = usize::try_from(input.uleb64().expect("a length")).expect("fits");
                    let document = input.bytes(length).expect("a document");
                    let options = DecodeOptions::new(Context::Storage, usize::MAX);
                    decode_document(document, &options).expect("a term")
                });
                news.push(News::Ended {
                    serial,
                    how,
                    reason,
                });
            }
            APPLIED => news.push(News::Applied {
                peer: u32::from_le_bytes(input.array().expect("a shard")),
                mark: (
                    input.uleb64().expect("an incarnation"),
                    input.uleb64().expect("a number"),
                ),
            }),
            REQUESTED => news.push(News::Requested {
                reference: serial(&mut input),
                actor: serial(&mut input),
                key: (
                    input.uleb64().expect("a turn"),
                    input.uleb64().expect("an index"),
                ),
                function: input.u8().expect("a function"),
                class: input.u8().expect("a class"),
                until: i64::from_le_bytes(input.array().expect("a time")),
                name: {
                    let length = usize::try_from(input.uleb64().expect("a length")).expect("fits");
                    String::from_utf8(input.bytes(length).expect("a name").to_vec()).expect("text")
                },
                arguments: {
                    let count = input.uleb64().expect("a count");
                    let length = usize::try_from(input.uleb64().expect("a length")).expect("fits");
                    (count, input.bytes(length).expect("arguments").to_vec())
                },
            }),
            UNWANTED => news.push(News::Unwanted {
                reference: serial(&mut input),
            }),
            other => panic!("a record with the tag {other}"),
        }
    }
    news
}

#[test]
fn the_store_behind_the_imports_does_what_every_store_must() {
    let host = Fake::default();
    let mut runtime = Runtime::new(host.clone());
    let said = runtime.check_store().expect("checks");
    assert_eq!(String::from_utf8(said), Ok(String::new()));
    // Each transaction came whole, and nothing is left open below.
    assert!(!host.store.is_open());
    assert!(host.given.borrow().len() > 1);
    // The instance has no life after it.
    assert_eq!(runtime.check_store(), Err(Refusal::BadState));
    assert_eq!(runtime.open(&opening(1, 0, &[])), Err(Refusal::BadState));
    // A store that does not do it is told, in words.
    let host = Fake::default();
    host.fails.set(true);
    let said = Runtime::new(host).check_store().expect("checks");
    assert!(!said.is_empty());
    assert_ne!(said, b"a check does not hold");
}

#[test]
fn a_shard_behind_the_boundary_writes_the_rows_of_one_without_it() {
    // Through the boundary: a durable counter that is counted up.
    let host = Fake::default();
    let (mut runtime, output) = opened(&host, &[]);
    assert_eq!(output, [1, 0], "the first incarnation, and no recovery");
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    let counter = whereis(&mut runtime, "counter");
    assert_ne!(counter, 0);
    for _ in 0..3 {
        assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
        assert_eq!(runtime.advance(5), Ok(0));
        rest(&mut runtime);
    }

    // Without it: the same inputs to a shard over a store of its own.
    let store = MemoryStore::new();
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let library = ravm_std::MODULES
        .iter()
        .map(|module| Module::decode(module.bytes, DEFAULT_MAX_MODULE_BYTES).expect("decodes"));
    for module in library.chain([module(COUNTER), module(PROGRAM)]) {
        let loaded = LoadedModule::load(&module, 1, &mut atoms).expect("loads");
        release.add(loaded).expect("is new");
    }
    let below = Box::new(Pending::new(store.clone()));
    let mut shard = Shard::open(1, Config::default(), atoms, release, below).expect("opens");
    shard.advance(0);
    shard.persist();
    let names = (
        shard.atoms().lookup("durable_counter").expect("known"),
        shard.atoms().lookup("main").expect("known"),
    );
    shard
        .spawn(names.0, names.1, &[], Priority::Normal)
        .expect("spawns");
    while shard.run() == Progress::More {}
    let to = shard.whereis("counter").expect("is there");
    for _ in 0..3 {
        shard.send(to, &atom("inc")).expect("sent");
        shard.advance(5);
        while shard.run() == Progress::More {}
    }
    assert_eq!(to.serial.get(), counter);
    assert!(!host.store.rows().is_empty());
    assert_eq!(host.store.rows(), store.rows());
    assert_eq!(host.store.commits(), store.commits());
}

#[test]
fn a_shard_says_how_many_of_its_actors_the_loss_of_its_memory_would_end() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    assert_eq!(status_of(&mut runtime).2, 0);
    // `main` is volatile, and the counter it spawns durable.
    spawn(&mut runtime, "durable_counter", "main", &[]);
    assert_eq!(status_of(&mut runtime).2, 1);
    rest(&mut runtime);
    news(&mut runtime);
    let (counts, _, volatile) = status_of(&mut runtime);
    assert_eq!((counts[0], volatile), (1, 0), "the counter alone is alive");
    // One that asks the counter is counted until it has ended.
    spawn(&mut runtime, "durable_counter", "ask", &[]);
    assert_eq!(status_of(&mut runtime).2, 1);
    rest(&mut runtime);
    news(&mut runtime);
    assert_eq!(status_of(&mut runtime).2, 0);
    assert!(runtime.persist().is_ok());
    drop(runtime);
    let (mut runtime, _) = opened(&host, &[]);
    let (counts, _, volatile) = status_of(&mut runtime);
    assert_eq!((counts[0], volatile), (1, 0));
}

#[test]
fn a_build_says_its_levels_and_opens_a_shard_at_one_of_them() {
    let host = Fake::default();
    // Before the opening and after it.
    let mut runtime = Runtime::new(host.clone());
    let levels = runtime.levels().expect("levels");
    let newest = if cfg!(feature = "rehearsal") { 2 } else { 1 };
    assert_eq!(levels, [1, newest]);
    let (mut runtime, _) = opened(&host, &[(18, 1)]);
    assert_eq!(runtime.levels(), Ok(levels));
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    assert!(runtime.persist().is_ok());
    drop(runtime);
    // Without the parameter a shard is opened at the oldest.
    let (runtime, _) = opened(&host, &[]);
    drop(runtime);
    #[cfg(feature = "rehearsal")]
    {
        // A store that was committed at a level is of it for good: a
        // host that forgets the level is refused, and loses nothing.
        let (mut runtime, _) = opened(&host, &[(18, 2)]);
        rest(&mut runtime);
        assert!(runtime.persist().is_ok());
        drop(runtime);
        for config in [&[][..], &[(18, 1)]] {
            let mut runtime = Runtime::new(host.clone());
            for source in [COUNTER, PROGRAM] {
                runtime.load(module(source).as_bytes()).expect("loads");
            }
            assert_eq!(runtime.open(&opening(1, 0, config)), Err(Refusal::BadInput));
        }
        let (mut runtime, _) = opened(&host, &[(18, 2)]);
        assert_ne!(whereis(&mut runtime, "counter"), 0);
    }
}

#[test]
fn a_shard_is_there_again_in_the_next_instance() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    let counter = whereis(&mut runtime, "counter");
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
    rest(&mut runtime);
    // The last is what the actors in memory hold, in bytes.
    assert_eq!(
        status(&mut runtime),
        (vec![1, 1, 0, 1, 0, 80], [0, 1 << 14, 48 << 20, 1])
    );
    drop(runtime);

    let (mut runtime, output) = opened(&host, &[]);
    assert_eq!(output, [2, 1], "the second incarnation, which recovers");
    assert_eq!(status(&mut runtime).0, [1, 0, 1, 1, 1, 0]);
    rest(&mut runtime);
    // The counter was loaded by nothing: it waits, in the store.
    assert_eq!(status(&mut runtime).0, [1, 0, 0, 1, 0, 0]);
    assert_eq!(whereis(&mut runtime, "counter"), counter);
    assert_eq!(runtime.send(&sending(counter, &atom("stop"))), Ok(vec![]));
    rest(&mut runtime);
    let count = Term::tuple(vec![atom("count"), Term::Integer(1)]).expect("a tuple");
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial: counter,
            how: 2,
            reason: Some(count),
        }]
    );
    assert_eq!(status(&mut runtime).0, [0, 0, 0, 1, 0, 0]);

    // Another shard's store is not opened, and the instance is over.
    let mut runtime = Runtime::new(host.clone());
    assert_eq!(runtime.open(&opening(2, 0, &[])), Err(Refusal::Shard));
    assert_eq!(runtime.status(), Err(Refusal::BadState));
}

#[test]
fn nothing_leaves_the_shard_before_its_transaction_is_committed() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    let commits = host.store.commits();
    let first = spawn(&mut runtime, "t", "same", &[Term::Integer(7)]);
    // The actor is there, in a transaction that is open.
    assert_eq!(news(&mut runtime), []);
    assert_eq!(host.store.commits(), commits);
    assert_eq!(runtime.persist(), Ok(1));
    assert_eq!(
        news(&mut runtime),
        [News::Began {
            serial: first,
            parent: 0,
            priority: 2,
            durable: false,
        }]
    );
    assert_eq!(news(&mut runtime), [], "what was given is forgotten");
    rest(&mut runtime);
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial: first,
            how: 0,
            reason: None,
        }]
    );

    // A durable actor begins, and the commit of that fails: it has not
    // happened, and the instance is over.
    let main = spawn(&mut runtime, "durable_counter", "main", &[]);
    assert_eq!(runtime.persist(), Ok(1));
    host.fails.set(true);
    assert_eq!(runtime.run(), Err(Refusal::Stopped));
    // What was committed before is still given: that the actor began,
    // and nothing of what it did in the transaction that was lost.
    assert!(matches!(news(&mut runtime)[..], [News::Began { serial, .. }] if serial == main));
    assert_eq!(runtime.take(), Ok(vec![]));
    assert_eq!(runtime.status(), Err(Refusal::Stopped));
    assert_eq!(runtime.persist(), Err(Refusal::Stopped));
    assert_eq!(runtime.next_timer(), -1);
    host.fails.set(false);
    assert_eq!(runtime.run(), Err(Refusal::Stopped), "nothing is repaired");
}

#[test]
fn the_time_is_the_hosts() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    assert_eq!(runtime.next_timer(), -1);
    let timed = spawn(&mut runtime, "t", "timed", &[Term::Integer(100)]);
    rest(&mut runtime);
    assert_eq!(runtime.next_timer(), 100);
    assert_eq!(runtime.advance(99), Ok(0));
    // A time before the one the shard has is the one it has.
    assert_eq!(runtime.advance(-5), Ok(0));
    assert_eq!(runtime.advance(100), Ok(1));
    rest(&mut runtime);
    assert_eq!(runtime.next_timer(), -1);
    let ended = news(&mut runtime).pop();
    assert_eq!(
        ended,
        Some(News::Ended {
            serial: timed,
            how: 2,
            reason: Some(atom("timed_out")),
        })
    );
    // An instance that is opened at a time has that time.
    let (mut runtime, _) = {
        let mut runtime = Runtime::new(Fake::default());
        let module = module(PROGRAM);
        runtime.load(module.as_bytes()).expect("loads");
        let output = runtime.open(&opening(1, 1_000, &[])).expect("opens");
        (runtime, output)
    };
    spawn(&mut runtime, "t", "timed", &[Term::Integer(100)]);
    rest(&mut runtime);
    assert_eq!(runtime.next_timer(), 1_100);
}

#[test]
fn a_reason_leaves_as_a_term() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    let own = spawn(&mut runtime, "t", "own", &[]);
    rest(&mut runtime);
    let pid = Term::Pid(Id::new(1, own).expect("an identity"));
    assert_eq!(
        news(&mut runtime).pop(),
        Some(News::Ended {
            serial: own,
            how: 1,
            reason: Some(pid),
        })
    );
}

#[test]
fn a_reason_that_cannot_leave_the_shard_leaves_as_undefined() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    for function in ["closure", "in_tuple", "in_list", "in_map"] {
        let serial = spawn(&mut runtime, "t", function, &[]);
        rest(&mut runtime);
        assert_eq!(
            news(&mut runtime).pop(),
            Some(News::Ended {
                serial,
                how: 1,
                reason: Some(atom("undefined")),
            }),
            "{function}"
        );
    }
}

#[test]
fn the_numbers_of_the_boundary_are_those_of_the_contract() {
    // Contract 07 §4.1: what a read gives when no row is there, and when
    // it failed.
    assert_eq!((NONE, FAILED), (-1, -2));
    // §3.7: what an export returns when it refuses.
    let codes = [
        (Refusal::Stopped, -1),
        (Refusal::BadState, -2),
        (Refusal::BadInput, -3),
        (Refusal::Undef, -4),
        (Refusal::SystemLimit, -5),
        (Refusal::NoProc, -6),
        (Refusal::MailboxFull, -7),
        (Refusal::BadTerm, -8),
        (Refusal::BadModule, -9),
        (Refusal::Busy, -10),
        (Refusal::BadBatch, -11),
        (Refusal::BadVersion, -12),
        (Refusal::BadRelease, -13),
        (Refusal::Format, -16),
        (Refusal::Shard, -17),
        (Refusal::Meta, -18),
        (Refusal::Atom, -19),
        (Refusal::Atoms, -20),
        (Refusal::Capability, -21),
    ];
    for (refusal, code) in codes {
        assert_eq!(refusal.code(), code, "{refusal:?}");
    }
}

#[test]
fn an_actor_from_outside_has_the_priority_it_is_given_and_255_arguments_at_most() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    let input = |priority: u8, arguments: usize| {
        let mut input = Vec::new();
        bytes(&mut input, b"t");
        bytes(&mut input, b"same");
        input.push(priority);
        input.push(0);
        write_uleb(&mut input, arguments as u64);
        for _ in 0..arguments {
            bytes(&mut input, &document(&Term::Nil));
        }
        input
    };
    // Each priority of contract 07 §3.4, and no other.
    for priority in 0..3 {
        let output = runtime.spawn(&input(priority, 1)).expect("spawns");
        let serial = u64::from_le_bytes(output.try_into().expect("a serial"));
        rest(&mut runtime);
        let began = news(&mut runtime).into_iter().find_map(|news| match news {
            News::Began {
                serial: began,
                priority,
                ..
            } if began == serial => Some(priority),
            _ => None,
        });
        assert_eq!(began, Some(priority));
    }
    assert_eq!(runtime.spawn(&input(3, 1)), Err(Refusal::BadInput));
    // A function can have 255 arguments: this one has not. More are no
    // call at all.
    assert_eq!(runtime.spawn(&input(2, 255)), Err(Refusal::Undef));
    assert_eq!(runtime.spawn(&input(2, 256)), Err(Refusal::BadInput));
}

/// The output of `ravm_busy` (contract 10 §3.1): the runnable actors,
/// since when, the unanswered requests, what was refused, and the two
/// counts of what was dropped.
fn busy(runtime: &mut Runtime<Fake>) -> (u64, i64, [u64; 4]) {
    let output = runtime.busy().expect("gives");
    let mut input = Reader::new(&output);
    let runnable = input.uleb64().expect("a count");
    let since = i64::from_le_bytes(input.array().expect("a time"));
    let rest = [(); 4].map(|()| input.uleb64().expect("a count"));
    assert_eq!(input.remaining(), 0, "the layout has no more");
    (runnable, since, rest)
}

#[test]
fn a_shard_says_its_load_and_what_it_refused() {
    let (mut runtime, _) = opened(&Fake::default(), &[(15, 4_096)]);
    assert_eq!(busy(&mut runtime), (0, -1, [0; 4]));
    assert_eq!(runtime.advance(40), Ok(0));
    spawn(&mut runtime, "durable_counter", "main", &[]);
    // Runnable since the time the shard was told last.
    assert_eq!(busy(&mut runtime), (1, 40, [0; 4]));
    rest(&mut runtime);
    assert_eq!(busy(&mut runtime), (0, -1, [0; 4]));
    // An input that is refused for the budget is counted, and one that
    // is refused for what it is, is not.
    let counter = whereis(&mut runtime, "counter");
    let large = Term::binary(vec![0; 8_192]).expect("a binary");
    assert_eq!(
        runtime.send(&sending(counter, &large)),
        Err(Refusal::SystemLimit)
    );
    assert_eq!(
        runtime.send(&sending(99, &atom("inc"))),
        Err(Refusal::NoProc)
    );
    assert_eq!(busy(&mut runtime), (0, -1, [0, 1, 0, 0]));
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
    assert_eq!(busy(&mut runtime), (1, 40, [0, 1, 0, 0]));
    // A spawn that the budget refuses, in a shard with no room.
    let (mut runtime, _) = opened(&Fake::default(), &[(15, 1)]);
    assert_eq!(
        runtime.spawn(&spawning("durable_counter", "main", &[])),
        Err(Refusal::SystemLimit)
    );
    assert_eq!(busy(&mut runtime), (0, -1, [0, 1, 0, 0]));
}

/// What `ravm_inspect` says of an actor (contract 10 §4.5): its status,
/// priority and durability, six counts, its name, its requests, and
/// whether it traps exits.
fn seen(runtime: &mut Runtime<Fake>, serial: u64) -> ([u8; 3], [u64; 6], Option<String>, u64, u8) {
    let output = runtime.inspect(&serial.to_le_bytes()).expect("answers");
    let mut input = Reader::new(&output);
    let head = input.array().expect("three");
    let counts = [(); 6].map(|()| input.uleb64().expect("a count"));
    let name = (input.u8().expect("a flag") == 1).then(|| {
        let length = usize::try_from(input.uleb64().expect("a length")).expect("small");
        String::from_utf8(input.bytes(length).expect("a name").to_vec()).expect("text")
    });
    let requests = input.uleb64().expect("a count");
    let traps = input.u8().expect("a flag");
    assert_eq!(input.remaining(), 0, "the layout has no more");
    (head, counts, name, requests, traps)
}

#[test]
fn a_shard_says_what_an_actor_and_what_itself_is() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    let whole = |runtime: &mut Runtime<Fake>| {
        let output = runtime.inspect(&[0; 8]).expect("answers");
        let mut input = Reader::new(&output);
        let counts = [(); 8].map(|()| input.uleb64().expect("a count"));
        assert_eq!(input.remaining(), 0, "the layout has no more");
        counts
    };
    // The shard: its number, its actors and the most, what is admitted
    // and the most, the runnable, the requests, and the release.
    let [
        shard,
        actors,
        max_actors,
        admitted,
        shard_bytes,
        runnable,
        requests,
        release,
    ] = whole(&mut runtime);
    let rest_of = status(&mut runtime).1;
    assert_eq!([admitted, max_actors, shard_bytes, shard], rest_of);
    assert_eq!([actors, runnable, requests, release], [0; 4]);

    // An actor that was spawned and has not run, and one that waits.
    spawn(&mut runtime, "durable_counter", "main", &[]);
    assert_eq!(whole(&mut runtime)[1], 1);
    assert_eq!(whole(&mut runtime)[5], 1);
    let fresh = seen(&mut runtime, 1);
    assert_eq!(
        (fresh.0, fresh.2),
        ([1, 2, 0], None),
        "runnable, normal, volatile"
    );
    rest(&mut runtime);
    news(&mut runtime);
    let counter = whereis(&mut runtime, "counter");
    let waits = seen(&mut runtime, counter);
    let [release, mailbox, mailbox_bytes, words, links, monitors] = waits.1;
    assert_eq!(waits.0, [2, 2, 1], "waiting, normal, durable");
    assert_eq!([release, mailbox, mailbox_bytes, links, monitors], [0; 5]);
    assert!(words > 0);
    assert_eq!(
        (waits.2.as_deref(), waits.3, waits.4),
        (Some("counter"), 0, 0)
    );
    // A message that no turn has taken is in its mailbox.
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
    let sent = seen(&mut runtime, counter);
    assert_eq!((sent.0[0], sent.1[1]), (1, 1));
    assert!(sent.1[2] > 0);
    rest(&mut runtime);
    news(&mut runtime);

    // It changes nothing, and is the same of an actor that is in the
    // store only, which it loads.
    let before = status(&mut runtime);
    let waits = seen(&mut runtime, counter);
    assert_eq!(status(&mut runtime), before);
    assert_eq!(runtime.persist(), Ok(1));
    assert_eq!(news(&mut runtime), []);
    drop(runtime);
    let (mut runtime, _) = opened(&host, &[]);
    rest(&mut runtime);
    news(&mut runtime);
    assert_eq!(status(&mut runtime).0[1], 0, "nothing is in memory");
    assert_eq!(seen(&mut runtime, counter), waits);
    assert_eq!(status(&mut runtime).0[1], 1);

    // No such actor, and what is no input.
    for none in [counter + 1, u64::MAX] {
        assert_eq!(runtime.inspect(&none.to_le_bytes()), Err(Refusal::NoProc));
    }
    assert_eq!(runtime.inspect(&[0; 7]), Err(Refusal::BadInput));
    assert_eq!(runtime.inspect(&[0; 9]), Err(Refusal::BadInput));
    assert_eq!(runtime.inspect(&[]), Err(Refusal::BadInput));
}

/// The records of a trace as `ravm_trace` gives them: how many were
/// dropped, and each record as its tag and its numbers in the order of
/// its layout (contract 10 §5.2).
fn traced(runtime: &mut Runtime<Fake>) -> (u64, Vec<(u8, Vec<u64>)>) {
    let output = runtime.trace().expect("answers");
    let mut input = Reader::new(&output);
    let lost = input.uleb64().expect("a count");
    let mut records = Vec::new();
    while input.remaining() > 0 {
        let tag = input.u8().expect("a tag");
        let wide = |input: &mut Reader<'_>| u64::from_le_bytes(input.array().expect("eight"));
        let narrow =
            |input: &mut Reader<'_>| u64::from(u32::from_le_bytes(input.array().expect("four")));
        let byte = |input: &mut Reader<'_>| u64::from(input.u8().expect("a byte"));
        let count = |input: &mut Reader<'_>| input.uleb64().expect("a count");
        let numbers = match tag {
            0x01 => vec![wide(&mut input)],
            0x02 => vec![wide(&mut input), count(&mut input), count(&mut input)],
            0x03 => vec![
                wide(&mut input),
                count(&mut input),
                byte(&mut input),
                count(&mut input),
            ],
            0x04 => vec![
                wide(&mut input),
                narrow(&mut input),
                wide(&mut input),
                count(&mut input),
            ],
            0x05 => vec![wide(&mut input), count(&mut input)],
            0x06 => vec![
                narrow(&mut input),
                wide(&mut input),
                count(&mut input),
                byte(&mut input),
            ],
            0x07 => vec![wide(&mut input), byte(&mut input), wide(&mut input)],
            0x08 => vec![wide(&mut input), wide(&mut input), byte(&mut input)],
            0x09 => vec![wide(&mut input), byte(&mut input)],
            other => panic!("no record has the tag {other}"),
        };
        records.push((tag, numbers));
    }
    (lost, records)
}

#[test]
fn a_shard_gives_the_trace_it_was_asked_for_and_no_more_than_it_holds() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    // Off until it is asked for.
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    news(&mut runtime);
    assert_eq!(traced(&mut runtime), (0, vec![]));
    let counter = whereis(&mut runtime, "counter");

    // Of every kind, of every actor.
    assert_eq!(runtime.tracing(&[31, 0]), Ok(vec![]));
    let before = status(&mut runtime);
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
    rest(&mut runtime);
    news(&mut runtime);
    let (lost, records) = traced(&mut runtime);
    assert_eq!(lost, 0);
    let tags: Vec<u8> = records.iter().map(|(tag, _)| *tag).collect();
    // The time first, then the message taken, slices, and the turn that
    // committed: the second of the counter.
    assert_eq!(tags.first(), Some(&0x01));
    assert!(tags.contains(&0x02), "{tags:?}");
    let taken = records
        .iter()
        .find(|(tag, _)| *tag == 0x05)
        .expect("a message taken");
    assert_eq!(taken.1[0], counter);
    let turn = records
        .iter()
        .find(|(tag, _)| *tag == 0x03)
        .expect("a turn");
    assert_eq!((turn.1[0], turn.1[2]), (counter, 0), "committed");
    assert!(turn.1[3] > 0);
    // It is given once.
    assert_eq!(traced(&mut runtime), (0, vec![]));
    // And it was no input: nothing is written for it.
    assert_eq!(status(&mut runtime).0[0], before.0[0]);

    // Of another actor alone: nothing of the counter.
    let mut only = vec![31, 1];
    only.extend_from_slice(&(counter + 1_000).to_le_bytes());
    assert_eq!(runtime.tracing(&only), Ok(vec![]));
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
    rest(&mut runtime);
    news(&mut runtime);
    assert_eq!(traced(&mut runtime), (0, vec![]));

    // What is no layout is refused, and the trace stays as it was.
    for bad in [
        &[][..],
        &[32, 0],
        &[31],
        &[31, 1],
        &[31, 1, 0, 0, 0, 0, 0, 0, 0, 0],
        &[31, 65],
        &[31, 0, 0],
    ] {
        assert_eq!(runtime.tracing(bad), Err(Refusal::BadInput), "{bad:?}");
    }

    // The flag is of the instance: the next has none.
    assert_eq!(runtime.tracing(&[31, 0]), Ok(vec![]));
    assert_eq!(runtime.persist(), Ok(1));
    drop(runtime);
    let (mut runtime, _) = opened(&host, &[]);
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
    rest(&mut runtime);
    news(&mut runtime);
    assert_eq!(traced(&mut runtime), (0, vec![]));

    // A shard that holds two records drops the older and says how many.
    drop(runtime);
    let (mut runtime, _) = opened(&host, &[(19, 2)]);
    assert_eq!(runtime.tracing(&[31, 0]), Ok(vec![]));
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
    rest(&mut runtime);
    news(&mut runtime);
    let (lost, records) = traced(&mut runtime);
    assert!(lost > 0);
    assert_eq!(records.len(), 2);
}

#[test]
fn what_is_not_the_call_is_refused_and_changes_nothing() {
    let host = Fake::default();
    let mut runtime = Runtime::new(host.clone());
    // Before the shard.
    assert_eq!(runtime.run(), Err(Refusal::BadState));
    assert_eq!(runtime.persist(), Err(Refusal::BadState));
    assert_eq!(runtime.advance(1), Err(Refusal::BadState));
    assert_eq!(runtime.status(), Err(Refusal::BadState));
    assert_eq!(runtime.take(), Err(Refusal::BadState));
    assert_eq!(runtime.spawn(&[]), Err(Refusal::BadState));
    assert_eq!(runtime.send(&[]), Err(Refusal::BadState));
    assert_eq!(runtime.whereis(&[]), Err(Refusal::BadState));
    assert_eq!(runtime.channels(), Err(Refusal::BadState));
    assert_eq!(runtime.busy(), Err(Refusal::BadState));
    assert_eq!(runtime.inspect(&[0; 8]), Err(Refusal::BadState));
    assert_eq!(runtime.tracing(&[31, 0]), Err(Refusal::BadState));
    assert_eq!(runtime.trace(), Err(Refusal::BadState));
    assert_eq!(runtime.batch(2), Err(Refusal::BadState));
    assert_eq!(runtime.acked(&[]), Err(Refusal::BadState));
    assert_eq!(runtime.deliver(&[]), Err(Refusal::BadState));
    assert_eq!(runtime.next_timer(), -1);
    // Modules.
    assert_eq!(runtime.load(b"RAVM"), Err(Refusal::BadModule));
    let program = module(PROGRAM);
    assert!(runtime.load(program.as_bytes()).is_ok());
    assert_eq!(runtime.load(program.as_bytes()), Err(Refusal::BadModule));
    let lists =
        module("module lists abi 1\nfunc f/0 export locals 0 stack 1\n    NIL\n    RETURN\nend\n");
    assert_eq!(runtime.load(lists.as_bytes()), Err(Refusal::BadModule));
    // The opening.
    let refused = |input: Vec<u8>| {
        let mut runtime = Runtime::new(Fake::default());
        runtime.open(&input)
    };
    assert_eq!(refused(vec![1, 0, 0]), Err(Refusal::BadInput));
    assert_eq!(refused(opening(1, 0, &[(20, 1)])), Err(Refusal::BadInput));
    // The level is one the build runs at (contract 10 §6.2).
    assert!(refused(opening(1, 0, &[(18, 1)])).is_ok());
    for level in [0, 3, 1 << 32] {
        assert_eq!(
            refused(opening(1, 0, &[(18, level)])),
            Err(Refusal::BadInput)
        );
    }
    // The limits of a channel are parameters (contract 08 §8).
    assert!(refused(opening(1, 0, &[(16, 1), (17, 1)])).is_ok());
    assert_eq!(
        refused(opening(1, 0, &[(17, 1 << 32)])),
        Err(Refusal::BadInput)
    );
    assert_eq!(
        refused(opening(1, 0, &[(15, 1 << 32)])),
        Err(Refusal::BadInput)
    );
    assert_eq!(refused(opening(1, 0, &[(0, 1)])), Err(Refusal::BadInput));
    assert_eq!(
        refused(opening(1, 0, &[(2, 1), (1, 1)])),
        Err(Refusal::BadInput)
    );
    assert_eq!(
        refused(opening(1, 0, &[(2, 1), (2, 1)])),
        Err(Refusal::BadInput)
    );
    assert_eq!(
        refused(opening(1, 0, &[(6, (1 << 20) + 1)])),
        Err(Refusal::BadInput)
    );
    assert_eq!(refused(opening(1, 0, &[(5, 0)])), Err(Refusal::BadInput));
    let mut over = opening(1, 0, &[]);
    over.push(0);
    assert_eq!(refused(over), Err(Refusal::BadInput));
    // Every parameter is taken.
    let all: Vec<(u8, u64)> = (1..=15).map(|id| (id, 1_000)).collect();
    assert!(refused(opening(1, 0, &all)).is_ok());

    // After it.
    assert!(runtime.open(&opening(1, 0, &[(3, 2)])).is_ok());
    assert_eq!(runtime.open(&opening(1, 0, &[])), Err(Refusal::BadState));
    assert_eq!(
        status(&mut runtime),
        (vec![0, 0, 0, 1, 0, 0], [0, 2, 48 << 20, 1]),
        "and it runs on, with the caps it was opened with"
    );
    // A module of a name the release has is refused after it too.
    assert_eq!(runtime.load(program.as_bytes()), Err(Refusal::BadModule));
    assert_eq!(runtime.load(lists.as_bytes()), Err(Refusal::BadModule));
    assert_eq!(runtime.check_store(), Err(Refusal::BadState));
    let rows = host.store.rows();
    let spawned = |runtime: &mut Runtime<Fake>, input: Vec<u8>| runtime.spawn(&input);
    assert_eq!(
        spawned(&mut runtime, spawning("t", "absent", &[])),
        Err(Refusal::Undef)
    );
    assert_eq!(
        spawned(&mut runtime, spawning("nowhere", "same", &[])),
        Err(Refusal::Undef)
    );
    assert_eq!(
        spawned(&mut runtime, spawning("t", "same", &[])),
        Err(Refusal::Undef),
        "no function of that name takes nothing"
    );
    let mut priority = spawning("t", "own", &[]);
    priority[6] = 3;
    assert_eq!(spawned(&mut runtime, priority), Err(Refusal::BadInput));
    let mut over = spawning("t", "own", &[]);
    over.push(0);
    assert_eq!(spawned(&mut runtime, over), Err(Refusal::BadInput));
    // A term from outside holds no Pid, and no atom the shard does not
    // know.
    let pid = Term::Pid(Id::new(1, 1).expect("an identity"));
    assert_eq!(
        spawned(
            &mut runtime,
            spawning("t", "same", std::slice::from_ref(&pid))
        ),
        Err(Refusal::BadTerm)
    );
    assert_eq!(
        spawned(&mut runtime, spawning("t", "same", &[atom("never_seen")])),
        Err(Refusal::BadTerm)
    );
    assert_eq!(runtime.send(&sending(0, &Term::Nil)), Err(Refusal::NoProc));
    assert_eq!(runtime.send(&sending(99, &Term::Nil)), Err(Refusal::NoProc));
    assert_eq!(runtime.send(&sending(1, &pid)), Err(Refusal::BadTerm));
    assert_eq!(runtime.send(&[1, 2, 3]), Err(Refusal::BadInput));
    assert_eq!(runtime.whereis(&[2, 0xff, 0xfe]), Err(Refusal::BadInput));
    assert_eq!(whereis(&mut runtime, "nobody"), 0);
    assert_eq!(runtime.persist(), Ok(1));
    assert_eq!(host.store.rows(), rows, "nothing was written for them");
    assert_eq!(news(&mut runtime), []);
    // The shard admits two actors.
    let waits = [Term::Integer(1_000)];
    spawn(&mut runtime, "t", "timed", &waits);
    spawn(&mut runtime, "t", "timed", &waits);
    assert_eq!(
        spawned(&mut runtime, spawning("t", "timed", &waits)),
        Err(Refusal::SystemLimit)
    );
}

#[test]
fn an_actor_from_outside_is_given_the_pid_of_the_one_it_is_about() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    let waits = spawn(&mut runtime, "t", "timed", &[atom("infinity")]);
    rest(&mut runtime);
    news(&mut runtime);
    // The serial after the arguments is the first argument, as a Pid.
    let about = |serial: u64| {
        let mut input = spawning("t", "tell", &[atom("hello")]);
        input.extend(serial.to_le_bytes());
        input
    };
    // What is held against the shard is counted as it is spawned.
    let before = status(&mut runtime).1[0];
    assert!(runtime.spawn(&about(waits)).is_ok());
    assert!(status(&mut runtime).1[0] > before);
    rest(&mut runtime);
    assert!(news(&mut runtime).contains(&News::Ended {
        serial: waits,
        how: 2,
        reason: Some(atom("hello")),
    }));
    // The actor has ended, one with the next serial never was, and 0 is
    // no serial: nothing is spawned for any.
    let actors = status(&mut runtime).0[0];
    for none in [waits, waits + 100, 0] {
        assert_eq!(runtime.spawn(&about(none)), Err(Refusal::NoProc));
    }
    assert_eq!(status(&mut runtime).0[0], actors);
    assert_eq!(runtime.persist(), Ok(1));
    assert_eq!(news(&mut runtime), []);
    // A serial that is cut short is no input.
    let mut short = about(waits);
    short.pop();
    assert_eq!(runtime.spawn(&short), Err(Refusal::BadInput));

    // An actor that waits in the store only is found, and loaded.
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    let counter = whereis(&mut runtime, "counter");
    drop(runtime);
    let (mut runtime, _) = opened(&host, &[]);
    rest(&mut runtime);
    news(&mut runtime);
    assert_eq!(status(&mut runtime).0[1], 0, "nothing is in memory");
    let mut input = spawning("t", "tell", &[atom("stop")]);
    input.extend(counter.to_le_bytes());
    assert!(runtime.spawn(&input).is_ok());
    rest(&mut runtime);
    assert!(
        news(&mut runtime)
            .iter()
            .any(|news| matches!(news, News::Ended { serial, .. } if *serial == counter))
    );
}

#[test]
fn a_shard_refuses_what_its_budget_has_no_room_for() {
    // No room for any actor.
    let (mut runtime, _) = opened(&Fake::default(), &[(15, 1)]);
    assert_eq!(
        runtime.spawn(&spawning("durable_counter", "main", &[])),
        Err(Refusal::SystemLimit)
    );
    assert_eq!(
        status(&mut runtime),
        (vec![0, 0, 0, 1, 0, 0], [0, 1 << 14, 1, 1])
    );
    // Room for the counter, which holds nothing that is counted once it
    // waits as its continuation has it, and not for a large message.
    let (mut runtime, _) = opened(&Fake::default(), &[(15, 4_096)]);
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    let counter = whereis(&mut runtime, "counter");
    let large = Term::binary(vec![0; 8_192]).expect("a binary");
    assert_eq!(
        runtime.send(&sending(counter, &large)),
        Err(Refusal::SystemLimit)
    );
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
}

#[test]
fn a_module_loaded_into_the_shard_that_runs_is_there_in_the_next_instance() {
    let host = Fake::default();
    let mut runtime = Runtime::new(host.clone());
    runtime.open(&opening(1, 0, &[])).expect("opens");
    let spawning_counter = spawning("durable_counter", "main", &[]);
    assert_eq!(runtime.spawn(&spawning_counter), Err(Refusal::Undef));
    // Loaded after the opening, the counter runs.
    let counter = module(COUNTER);
    assert_eq!(
        runtime.load(counter.as_bytes()),
        Ok(counter.hash().to_vec())
    );
    assert_eq!(runtime.load(counter.as_bytes()), Err(Refusal::BadModule));
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    let serial = whereis(&mut runtime, "counter");
    assert_eq!(runtime.send(&sending(serial, &atom("inc"))), Ok(vec![]));
    rest(&mut runtime);
    drop(runtime);

    // The next instance loads it before the opening, as a host does
    // with every module it loaded (contract 07 §6.3).
    let (mut runtime, output) = opened(&host, &[]);
    assert_eq!(output, [2, 1]);
    rest(&mut runtime);
    assert_eq!(runtime.send(&sending(serial, &atom("stop"))), Ok(vec![]));
    rest(&mut runtime);
    let count = Term::tuple(vec![atom("count"), Term::Integer(1)]).expect("a tuple");
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial,
            how: 2,
            reason: Some(count),
        }]
    );
}

/// The input of `ravm_release`.
fn releasing(number: u32, modules: &[&Module]) -> Vec<u8> {
    let mut input = Vec::new();
    write_uleb(&mut input, u64::from(number));
    write_uleb(&mut input, modules.len() as u64);
    for module in modules {
        input.extend_from_slice(module.hash());
    }
    input
}

/// A module `lib` whose `which/0` gives `number`.
fn lib(number: i64) -> Module {
    module(&format!(
        "module lib abi 1\nfunc which/0 export locals 0 stack 1\n    INT {number}\n    RETURN\nend\n"
    ))
}

/// A module whose `ask/0` ends with what the `lib` of its release
/// says, after a call of the standard library.
const ASKS: &str = "module asks abi 1
func ask/0 export locals 0 stack 1
    NIL
    CALL_EXT lists:reverse/1
    POP
    CALL_EXT lib:which/0
    RAISE exit
end
";

#[test]
fn a_release_is_declared_before_the_opening_and_into_the_shard_that_runs() {
    let host = Fake::default();
    let mut runtime = Runtime::new(host.clone());
    let (asks, one, two) = (module(ASKS), lib(1), lib(2));
    assert_eq!(runtime.load(asks.as_bytes()), Ok(asks.hash().to_vec()));
    // A module that is held is in no release, so two of one name are.
    assert_eq!(runtime.hold(one.as_bytes()), Ok(one.hash().to_vec()));
    assert_eq!(runtime.hold(two.as_bytes()), Ok(two.hash().to_vec()));
    assert_eq!(runtime.hold(two.as_bytes()), Ok(two.hash().to_vec()));
    assert_eq!(runtime.hold(b"RAVM"), Err(Refusal::BadModule));
    // What is no release changes nothing: the number 0, a module the
    // instance has not, two of a name, and bytes that are not the call.
    for (input, refusal) in [
        (releasing(0, &[&asks, &one]), Refusal::BadRelease),
        (releasing(1, &[&asks, &lib(3)]), Refusal::BadRelease),
        (releasing(1, &[&asks, &one, &two]), Refusal::BadRelease),
        (releasing(1, &[&asks, &asks]), Refusal::BadRelease),
        (vec![1, 1], Refusal::BadInput),
        (vec![1, 0, 0], Refusal::BadInput),
        (vec![], Refusal::BadInput),
    ] {
        assert_eq!(runtime.release(&input), Err(refusal), "{input:?}");
    }
    assert_eq!(runtime.release(&releasing(1, &[&asks, &one])), Ok(vec![]));
    assert_eq!(runtime.release(&releasing(1, &[&one, &asks])), Ok(vec![]));
    assert_eq!(
        runtime.release(&releasing(1, &[&asks, &two])),
        Err(Refusal::BadRelease),
        "a release is not changed"
    );
    runtime.open(&opening(1, 0, &[])).expect("opens");
    let ends = |runtime: &mut Runtime<Fake>, with: i64| {
        let serial = spawn(runtime, "asks", "ask", &[]);
        rest(runtime);
        assert_eq!(
            news(runtime).last(),
            Some(&News::Ended {
                serial,
                how: 2,
                reason: Some(Term::Integer(with)),
            })
        );
    };
    // An actor from outside is of the release declared last, whose
    // `lib` it calls; the standard library is of every release.
    ends(&mut runtime, 1);
    for (input, refusal) in [
        (releasing(0, &[&asks, &one]), Refusal::BadRelease),
        (releasing(2, &[&asks, &lib(3)]), Refusal::BadRelease),
        (releasing(2, &[&asks, &one, &two]), Refusal::BadRelease),
        (releasing(1, &[&asks, &two]), Refusal::BadRelease),
        (vec![2, 1], Refusal::BadInput),
    ] {
        assert_eq!(runtime.release(&input), Err(refusal), "{input:?}");
    }
    ends(&mut runtime, 1);
    assert_eq!(runtime.release(&releasing(2, &[&asks, &two])), Ok(vec![]));
    ends(&mut runtime, 2);
    // A module is held by the shard that runs, too.
    let three = lib(3);
    assert_eq!(runtime.hold(three.as_bytes()), Ok(three.hash().to_vec()));
    assert_eq!(runtime.release(&releasing(3, &[&asks, &three])), Ok(vec![]));
    ends(&mut runtime, 3);
}

/// The calls for a module that is asked for and for what is taken away
/// (contract 07 §3.10) are refused before the opening and for what is
/// not their input, and a release no actor is of goes, with the module
/// that no release names then.
#[test]
fn a_release_no_actor_is_of_is_taken_away_and_its_calls_are_refused_before_the_opening() {
    let host = Fake::default();
    let mut runtime = Runtime::new(host.clone());
    let (asks, one, two) = (module(ASKS), lib(1), lib(2));
    for refused in [
        runtime.fetching(&[1]),
        runtime.absent(&[0; 32]),
        runtime.retire(&[0]),
    ] {
        assert_eq!(refused, Err(Refusal::BadState));
    }
    runtime.load(asks.as_bytes()).expect("loads");
    runtime.hold(one.as_bytes()).expect("is held");
    runtime.hold(two.as_bytes()).expect("is held");
    assert_eq!(runtime.release(&releasing(1, &[&asks, &one])), Ok(vec![]));
    runtime.open(&opening(1, 0, &[])).expect("opens");
    for input in [&[][..], &[2], &[1, 1]] {
        assert_eq!(runtime.fetching(input), Err(Refusal::BadInput));
    }
    for input in [&[0; 31][..], &[0; 33]] {
        assert_eq!(runtime.absent(input), Err(Refusal::BadInput));
    }
    for input in [&[][..], &[1, 1], &[0x80]] {
        assert_eq!(runtime.retire(input), Err(Refusal::BadInput));
    }
    assert_eq!(runtime.fetching(&[1]), Ok(vec![]));
    assert_eq!(runtime.fetching(&[0]), Ok(vec![]));
    assert_eq!(runtime.absent(&[0; 32]), Ok(vec![]));
    // The release 1 is the one new root actors are of: it stays, and
    // the module that no release names goes.
    let gone = |releases: &[u32], module: &Module| {
        let mut output = vec![1, u8::try_from(releases.len()).expect("few")];
        for number in releases {
            output.extend(number.to_le_bytes());
        }
        output.push(1);
        output.extend(module.hash());
        output
    };
    assert_eq!(runtime.retire(&[10]), Ok(gone(&[], &two)));
    assert_eq!(runtime.retire(&[10]), Ok(vec![1, 0, 0]));
    // A module that was forgotten is none a release can name, until it
    // is held again.
    assert_eq!(
        runtime.release(&releasing(2, &[&asks, &two])),
        Err(Refusal::BadRelease)
    );
    assert_eq!(runtime.hold(two.as_bytes()), Ok(two.hash().to_vec()));
    assert_eq!(runtime.release(&releasing(2, &[&asks, &two])), Ok(vec![]));
    // No actor is of the release 1.
    assert_eq!(runtime.retire(&[10]), Ok(gone(&[1], &one)));
    let serial = spawn(&mut runtime, "asks", "ask", &[]);
    rest(&mut runtime);
    assert_eq!(
        news(&mut runtime).last(),
        Some(&News::Ended {
            serial,
            how: 2,
            reason: Some(Term::Integer(2)),
        })
    );
}

#[test]
fn an_actor_whose_module_is_not_loaded_ends_with_undef() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    let serial = whereis(&mut runtime, "counter");
    news(&mut runtime);
    drop(runtime);

    // Without the counter's module, the counter cannot be loaded: it
    // ends when it is first looked for (contract 06 §9.3), and the
    // message finds nobody.
    let mut runtime = Runtime::new(host.clone());
    runtime.load(module(PROGRAM).as_bytes()).expect("loads");
    runtime.open(&opening(1, 0, &[])).expect("opens");
    rest(&mut runtime);
    assert_eq!(
        runtime.send(&sending(serial, &atom("inc"))),
        Err(Refusal::NoProc)
    );
    rest(&mut runtime);
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial,
            how: 8,
            reason: Some(atom("undef")),
        }]
    );
}

#[test]
fn a_durable_actor_started_from_outside_is_taken_as_begun() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    let output = runtime
        .spawn(&spawning_as("durable_counter", "start", &[], true))
        .expect("spawns");
    let counter = u64::from_le_bytes(output.try_into().expect("a serial"));
    // Committed with its Pid, so the record is there before any `ravm_run`.
    assert!(news(&mut runtime).iter().any(|record| matches!(
        record,
        News::Began { serial, durable: true, .. } if *serial == counter
    )));
}

#[test]
fn a_durable_actor_started_from_outside_is_there_in_the_next_instance() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[]);
    // `start` registers the counter and counts from 0: started from
    // outside, as durable, it is stored before the Pid is given.
    let output = runtime
        .spawn(&spawning_as("durable_counter", "start", &[], true))
        .expect("spawns");
    let counter = u64::from_le_bytes(output.try_into().expect("a serial"));
    rest(&mut runtime);
    assert_eq!(runtime.send(&sending(counter, &atom("inc"))), Ok(vec![]));
    rest(&mut runtime);
    drop(runtime);

    let (mut runtime, output) = opened(&host, &[]);
    assert_eq!(output, [2, 1], "the second incarnation, which recovers");
    rest(&mut runtime);
    assert_eq!(whereis(&mut runtime, "counter"), counter);
    assert_eq!(runtime.send(&sending(counter, &atom("stop"))), Ok(vec![]));
    rest(&mut runtime);
    let count = Term::tuple(vec![atom("count"), Term::Integer(1)]).expect("a tuple");
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial: counter,
            how: 2,
            reason: Some(count),
        }]
    );
}

#[test]
fn a_read_that_fails_ends_the_instance() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[(13, 0)]);
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    rest(&mut runtime);
    host.fails.set(true);
    // The counter is in the store only: who has the name is read.
    let mut input = Vec::new();
    bytes(&mut input, b"counter");
    assert_eq!(runtime.whereis(&input), Err(Refusal::Stopped));
    assert_eq!(runtime.run(), Err(Refusal::Stopped));
    // And an opening over a store that cannot be read is none.
    let mut runtime = Runtime::new(host.clone());
    assert_eq!(runtime.open(&opening(1, 0, &[])), Err(Refusal::Stopped));
    assert_eq!(runtime.run(), Err(Refusal::Stopped));
}

#[test]
fn no_timeout_is_told_of_a_shard_whose_store_cannot_be_read() {
    let host = Fake::default();
    let (mut runtime, _) = opened(&host, &[(13, 0)]);
    spawn(&mut runtime, "durable_counter", "main", &[]);
    rest(&mut runtime);
    rest(&mut runtime);
    host.fails.set(true);
    // The first that could be earlier is read from the store.
    assert_eq!(runtime.next_timer(), -1);
    assert_eq!(runtime.run(), Err(Refusal::Stopped));
}

/// A host that answers every search with the same lengths, and fills
/// what is taken with one byte. It counts what was taken of it.
#[derive(Debug)]
struct Says(i64, Rc<Cell<u32>>);

impl Host for Says {
    fn get(&self, _: &str, _: &[u8]) -> i64 {
        NONE
    }

    fn next(&self, _: &str, _: &[u8]) -> i64 {
        self.0
    }

    fn prev(&self, _: &str, _: Option<&[u8]>) -> i64 {
        self.0
    }

    fn take(&self, into: &mut [u8]) -> i32 {
        into.fill(7);
        self.1.set(self.1.get() + 1);
        0
    }

    fn commit(&self, _: &[u8]) -> i32 {
        0
    }

    fn random(&self, _: &mut [u8]) {}

    fn log(&self, _: u8, _: &[u8]) {}
}

#[test]
fn a_row_with_lengths_no_row_has_is_a_read_that_failed() {
    use ravm_core::store::{MAX_KEY_BYTES, MAX_VALUE_BYTES, StoreError};
    let lengths = |key: usize, value: usize| (key as i64) << 32 | value as i64;
    let searches = |answer: i64| {
        let takes = Rc::new(Cell::new(0));
        let store = HostStore::new(Says(answer, takes.clone()));
        let next = store.next("t", b"a");
        assert_eq!(store.prev("t", Some(b"a")), next);
        assert_eq!(store.prev("t", None), next);
        // A row is taken once, and what is no row is not taken at all.
        let taken = if matches!(next, Ok(Some(_))) { 3 } else { 0 };
        assert_eq!(takes.get(), taken);
        next
    };
    // A key has at least one byte (contract 06 §2.1): the answer 0 is
    // no row, and neither is a value alone.
    assert_eq!(searches(0), Err(StoreError::Failed));
    assert_eq!(searches(lengths(0, 3)), Err(StoreError::Failed));
    assert_eq!(searches(lengths(1, 0)), Ok(Some((vec![7], vec![]))));
    assert_eq!(searches(lengths(2, 1)), Ok(Some((vec![7, 7], vec![7]))));
    // And at most 512, with a value of at most 1,049,600.
    let most = searches(lengths(MAX_KEY_BYTES, MAX_VALUE_BYTES)).expect("a row");
    let (key, value) = most.expect("a row");
    assert_eq!((key.len(), value.len()), (MAX_KEY_BYTES, MAX_VALUE_BYTES));
    for beyond in [
        lengths(MAX_KEY_BYTES + 1, 0),
        lengths(1, MAX_VALUE_BYTES + 1),
    ] {
        assert_eq!(searches(beyond), Err(StoreError::Failed));
    }
    assert_eq!(searches(NONE), Ok(None));
    assert_eq!(searches(FAILED), Err(StoreError::Failed));
    assert_eq!(searches(i64::MIN), Err(StoreError::Failed));
}

#[test]
fn a_store_gives_the_host_whole_transactions_in_the_layout_of_the_contract() {
    let host = Fake::default();
    let mut store = Pending::new(HostStore::new(host.clone()));
    store.put("b", &[2], &[20]).expect("put");
    store.put("b", &[1], &[10, 11]).expect("put");
    store.delete("b", &[9]).expect("delete");
    store.delete_range("a", &[3], Some(&[5])).expect("range");
    store.delete_range("a", &[7], None).expect("range");
    assert_eq!(store.get("b", &[1]), Ok(Some(vec![10, 11])));
    assert!(host.given.borrow().is_empty(), "nothing before the commit");
    store.commit().expect("commit");
    // Of each table the ranges, then the deletes, then the puts, each in
    // the order of their keys (§4.3).
    let expected: Vec<u8> = [
        &[DELETE_RANGE, 1, b'a', 1, 3, 1, 5][..],
        &[DELETE_FROM, 1, b'a', 1, 7],
        &[DELETE, 1, b'b', 1, 9],
        &[PUT, 1, b'b', 1, 1, 2, 10, 11],
        &[PUT, 1, b'b', 1, 2, 1, 20],
    ]
    .concat();
    assert_eq!(*host.given.borrow(), [expected]);
    assert_eq!(store.next("b", &[]), Ok(Some((vec![1], vec![10, 11]))));
    assert_eq!(store.prev("b", None), Ok(Some((vec![2], vec![20]))));
    assert_eq!(
        store.prev("b", Some(&[2])),
        Ok(Some((vec![1], vec![10, 11])))
    );
    // A commit of nothing is a commit, of length 0.
    store.commit().expect("commit");
    assert_eq!(host.given.borrow().last(), Some(&Vec::new()));
}

/// A batch of one message, as the shard `from` gives it to `to`.
fn batch_of(from: u32, to: u32, position: (u64, u64), serial: u64, document: &[u8]) -> Vec<u8> {
    let mut batch = channel::head(from, to, 1);
    channel::push(&mut batch, position, &channel::message(serial, document));
    batch
}

/// The input of `ravm_acked`.
fn answering(peer: u32, mark: (u64, u64)) -> Vec<u8> {
    let mut input = peer.to_le_bytes().to_vec();
    write_uleb(&mut input, mark.0);
    write_uleb(&mut input, mark.1);
    input
}

/// The output of `ravm_channels`: the two counts, and the peers.
fn channels(runtime: &mut Runtime<Fake>) -> ((u64, u64), Vec<u32>) {
    let output = runtime.channels().expect("gives");
    let mut input = Reader::new(&output);
    let counts = (
        input.uleb64().expect("a count"),
        input.uleb64().expect("a count"),
    );
    let mut peers = Vec::new();
    while input.remaining() > 0 {
        peers.push(u32::from_le_bytes(input.array().expect("a shard")));
    }
    (counts, peers)
}

/// Contract 08 §10: a message goes from a shard behind the boundary to
/// another, by the calls a host has. The first Pid of another shard
/// comes in a batch too, of a shard that is the test's.
#[test]
fn a_message_crosses_from_one_instance_to_another() {
    let hosts = [Fake::default(), Fake::default()];
    let (mut one, _) = opened_as(&hosts[0], 1, &[]);
    let (mut two, _) = opened_as(&hosts[1], 2, &[]);
    let greeter = spawn(&mut one, "t", "greet", &[]);
    let waiter = spawn(&mut two, "t", "timed", &[atom("infinity")]);
    rest(&mut one);
    rest(&mut two);
    one.take().expect("gives");
    two.take().expect("gives");
    assert_eq!(channels(&mut one), ((0, 0), vec![]));
    assert_eq!(one.batch(2), Ok(vec![]));

    // The Pid of the waiter, from the shard 7.
    let pid = Term::Pid(Id::new(2, waiter).expect("a serial"));
    let pid = encode_document(&pid, Context::Channel, usize::MAX).expect("encodes");
    let first = batch_of(7, 1, (1, 1), greeter, &pid);
    assert_eq!(one.deliver(&first), Ok(vec![]));
    // One batch at a time, and nothing is answered before it is applied.
    assert_eq!(one.deliver(&first), Err(Refusal::Busy));
    assert_eq!(one.take(), Ok(vec![]));
    rest(&mut one);
    assert_eq!(
        news(&mut one),
        [
            News::Applied {
                peer: 7,
                mark: (1, 1)
            },
            News::Ended {
                serial: greeter,
                how: 0,
                reason: None
            },
        ]
    );

    // What the greeter sent is a batch for the shard 2, the same until
    // it is answered.
    assert_eq!(channels(&mut one), ((0, 0), vec![2]));
    let batch = one.batch(2).expect("gives");
    assert!(!batch.is_empty());
    assert_eq!(one.batch(2), Ok(batch.clone()));
    assert_eq!(one.batch(3), Ok(vec![]));
    // It is no batch for its sender, and none when its bytes are others.
    assert_eq!(one.deliver(&batch), Err(Refusal::BadBatch));
    assert_eq!(
        two.deliver(&batch[..batch.len() - 1]),
        Err(Refusal::BadBatch)
    );
    let mut other = batch.clone();
    other[0] ^= 0x40;
    assert_eq!(two.deliver(&other), Err(Refusal::BadVersion));
    assert_eq!(two.deliver(&batch), Ok(vec![]));
    rest(&mut two);
    let arrived = news(&mut two);
    let [
        News::Applied { peer: 1, mark },
        News::Ended {
            serial,
            how: 2,
            reason,
        },
    ] = &arrived[..]
    else {
        panic!("{arrived:?}");
    };
    assert_eq!((*serial, reason), (waiter, &Some(atom("hello"))));

    // An answer that the shard cannot have been given is refused.
    for input in [
        answering(1, *mark),
        answering(2, (mark.0 + 1, 1)),
        answering(2, (mark.0, mark.1 + 1)),
        [answering(2, *mark), vec![0]].concat(),
        vec![2, 0, 0],
    ] {
        assert_eq!(one.acked(&input), Err(Refusal::BadInput), "{input:?}");
    }
    assert_eq!(channels(&mut one).1, [2]);
    // The answer drops the records, in the transaction that is open.
    assert_eq!(one.acked(&answering(2, *mark)), Ok(vec![]));
    assert_eq!(one.persist(), Ok(1));
    assert_eq!(channels(&mut one), ((0, 0), vec![]));
    assert_eq!(one.batch(2), Ok(vec![]));
    assert_eq!(one.acked(&answering(2, *mark)), Ok(vec![]));

    // A message that does not decode is counted, and the mark moves.
    let second = batch_of(7, 1, (1, 2), greeter, &[0xFF]);
    assert_eq!(one.deliver(&second), Ok(vec![]));
    rest(&mut one);
    let applied = [News::Applied {
        peer: 7,
        mark: (1, 2),
    }];
    assert_eq!(news(&mut one), applied);
    assert_eq!(channels(&mut one), ((0, 1), vec![]));

    // The next instance has the mark: a batch it was given before brings
    // nothing new, and is answered with the mark there is.
    drop(one);
    let (mut one, _) = opened_as(&hosts[0], 1, &[]);
    rest(&mut one);
    one.take().expect("gives");
    assert_eq!(one.deliver(&first), Ok(vec![]));
    rest(&mut one);
    assert_eq!(news(&mut one), applied);
    assert_eq!(channels(&mut one), ((0, 0), vec![]));
}

/// A resource of the input of `ravm_resources`: its name, kind, rights,
/// whether it is keyed, its scope and the headers it adds.
type Declared<'a> = (&'a str, u8, u8, u8, &'a str, &'a [&'a str]);

/// The input of `ravm_resources` (contract 09 §9.1).
fn resourcing(resources: &[Declared<'_>]) -> Vec<u8> {
    let mut input = Vec::new();
    write_uleb(&mut input, resources.len() as u64);
    for (name, kind, rights, keyed, scope, headers) in resources {
        bytes(&mut input, name.as_bytes());
        input.extend([*kind, *rights, *keyed]);
        bytes(&mut input, scope.as_bytes());
        write_uleb(&mut input, headers.len() as u64);
        for header in *headers {
            bytes(&mut input, header.as_bytes());
        }
    }
    input
}

/// The resources of the tests: a database, a bucket of the keys that
/// begin with `k`, the log, and randomness.
const DECLARED: [Declared<'static>; 4] = [
    ("base", 6, 2, 0, "", &[]),
    ("bucket", 5, 3, 0, "k", &[]),
    ("log", 3, 0, 0, "", &[]),
    ("random", 2, 0, 0, "", &[]),
];

/// The input of `ravm_start` (contract 09 §9.1).
fn starting(function: &str, arguments: &[Term], durable: bool, names: &[&str]) -> Vec<u8> {
    let mut input = spawning_as("h", function, arguments, durable);
    write_uleb(&mut input, names.len() as u64);
    for name in names {
        bytes(&mut input, name.as_bytes());
    }
    input
}

/// An instance over `host` that was given the resources of the tests
/// and the callers, with the shard 1 activated.
fn equipped(host: &Fake) -> Runtime<Fake> {
    let mut runtime = Runtime::new(host.clone());
    for source in [PROGRAM, CALLERS] {
        runtime.load(module(source).as_bytes()).expect("loads");
    }
    assert_eq!(runtime.resources(&resourcing(&DECLARED)), Ok(vec![]));
    runtime.open(&opening(1, 0, &[])).expect("opens");
    runtime
}

/// Starts `h:function` with every resource of the tests granted: its
/// serial, and how many names were left out.
fn start(runtime: &mut Runtime<Fake>, function: &str, durable: bool) -> (u64, u64) {
    let names = ["base", "bucket", "log", "random"];
    let output = runtime
        .start(&starting(function, &[], durable, &names))
        .expect("starts");
    let mut output = Reader::new(&output);
    let serial = u64::from_le_bytes(output.array().expect("a serial"));
    let left_out = output.uleb64().expect("a count");
    assert_eq!(output.remaining(), 0);
    (serial, left_out)
}

/// The input of `ravm_result`.
fn resulting(reference: u64, result: &Term) -> Vec<u8> {
    let mut input = reference.to_le_bytes().to_vec();
    bytes(&mut input, &document(result));
    input
}

fn pair(tag: &str, value: Term) -> Term {
    Term::tuple(vec![atom(tag), value]).expect("a pair")
}

/// The one request `ravm_take` gives now.
fn requested(runtime: &mut Runtime<Fake>) -> u64 {
    match &news(runtime)[..] {
        [News::Requested { reference, .. }] => *reference,
        other => panic!("not one request: {other:?}"),
    }
}

#[test]
fn a_list_of_resources_is_taken_before_the_opening_and_only_one_that_is_well_formed() {
    let mut runtime = Runtime::new(Fake::default());
    let web: Declared<'_> = (
        "web",
        4,
        3,
        1,
        "https://api.example/v1/",
        &["authorization"],
    );
    assert_eq!(runtime.resources(&resourcing(&[web])), Ok(vec![]));
    let many = ["x"; 17];
    let refused: [&[Declared<'_>]; 12] = [
        // Not in the order of their names, and a name twice.
        &[("b", 3, 0, 0, "", &[]), ("a", 3, 0, 0, "", &[])],
        &[("a", 3, 0, 0, "", &[]), ("a", 2, 0, 0, "", &[])],
        // No name, no such kind, no such rights, a flag that is none.
        &[("", 3, 0, 0, "", &[])],
        &[("a", 10, 0, 0, "", &[])],
        &[("a", 5, 4, 0, "", &[])],
        &[("a", 4, 3, 2, "https://api.example/", &[])],
        // A key of a kind that has none, a scope of a kind that has
        // none, and a scope that is no prefix of URLs.
        &[("a", 5, 3, 1, "", &[])],
        &[("a", 1, 0, 0, "x", &[])],
        &[("a", 4, 3, 0, "https://api.example", &[])],
        // Introspection has no right, no key and no scope (10 §8).
        &[("a", 9, 1, 0, "", &[])],
        &[("a", 9, 0, 1, "", &[])],
        &[("a", 9, 0, 0, "x", &[])],
    ];
    for list in refused {
        assert_eq!(
            runtime.resources(&resourcing(list)),
            Err(Refusal::BadInput),
            "{list:?}"
        );
    }
    let inspect: Declared<'_> = ("a", 9, 0, 0, "", &[]);
    assert_eq!(runtime.resources(&resourcing(&[inspect])), Ok(vec![]));
    let headers: Declared<'_> = ("a", 4, 3, 0, "https://api.example/", &many);
    assert_eq!(
        runtime.resources(&resourcing(&[headers])),
        Err(Refusal::BadInput)
    );
    // Bytes left over, and a list that is cut short.
    let mut long = resourcing(&DECLARED);
    long.push(0);
    assert_eq!(runtime.resources(&long), Err(Refusal::BadInput));
    long.truncate(long.len() - 2);
    assert_eq!(runtime.resources(&long), Err(Refusal::BadInput));

    // A second list replaces the first: the shard has what it names.
    runtime.load(module(CALLERS).as_bytes()).expect("loads");
    assert_eq!(runtime.resources(&resourcing(&DECLARED)), Ok(vec![]));
    runtime.open(&opening(1, 0, &[])).expect("opens");
    let names = ["base", "web"];
    let output = runtime.start(&starting("count", &[], false, &names));
    assert_eq!(output.expect("starts")[8..], [1], "`web` is left out");
    // And none is taken of a shard that runs.
    assert_eq!(
        runtime.resources(&resourcing(&DECLARED)),
        Err(Refusal::BadState)
    );
}

#[test]
fn a_start_grants_the_resources_it_names() {
    let host = Fake::default();
    let mut runtime = equipped(&host);
    // A name twice is granted once, and one that is not declared is
    // left out and counted.
    let names = ["base", "absent", "log", "base", "nowhere"];
    let output = runtime
        .start(&starting("count", &[], false, &names))
        .expect("starts");
    let serial = u64::from_le_bytes(output[..8].try_into().expect("a serial"));
    assert_eq!(output[8..], [2]);
    rest(&mut runtime);
    assert!(news(&mut runtime).contains(&News::Ended {
        serial,
        how: 2,
        reason: Some(pair("granted", Term::Integer(2))),
    }));

    // What is no start: more names or more terms than there may be, a
    // name that is no text, a function with another number of
    // arguments, and bytes left over.
    let names = ["base"; 33];
    let terms = vec![Term::Nil; 254];
    for (input, refusal) in [
        (starting("count", &[], false, &names), Refusal::BadInput),
        (starting("count", &terms, false, &[]), Refusal::BadInput),
        (starting("count", &[Term::Nil], false, &[]), Refusal::Undef),
        (starting("absent", &[], false, &[]), Refusal::Undef),
    ] {
        assert_eq!(runtime.start(&input), Err(refusal));
    }
    let mut input = starting("count", &[], false, &[]);
    bytes(&mut input, &[0xff]);
    assert_eq!(runtime.start(&input), Err(Refusal::BadInput));
    let mut input = starting("count", &[], false, &["base"]);
    input.push(0);
    assert_eq!(runtime.start(&input), Err(Refusal::BadInput));
    assert_eq!(runtime.persist(), Ok(1));
    assert_eq!(news(&mut runtime), []);

    // The actor a start is about is the argument before the map.
    let waits = spawn(&mut runtime, "t", "timed", &[atom("infinity")]);
    let mut input = starting("tell", &[atom("hello")], false, &["base"]);
    input.extend(waits.to_le_bytes());
    assert!(runtime.start(&input).is_ok());
    rest(&mut runtime);
    assert!(news(&mut runtime).contains(&News::Ended {
        serial: waits,
        how: 2,
        reason: Some(atom("hello")),
    }));
    assert_eq!(runtime.start(&input), Err(Refusal::NoProc));
}

#[test]
fn an_immediate_call_reaches_the_imports_of_the_host() {
    let host = Fake::default();
    let mut runtime = equipped(&host);
    let (serial, left_out) = start(&mut runtime, "draw", false);
    assert_eq!(left_out, 0);
    rest(&mut runtime);
    let drew = Term::binary(vec![1, 2, 3, 4]).expect("a binary");
    assert!(news(&mut runtime).contains(&News::Ended {
        serial,
        how: 2,
        reason: Some(pair("drew", drew)),
    }));
    assert_eq!(*host.lines.borrow(), [(2, String::from("a line"))]);
}

#[test]
fn a_request_leaves_the_shard_when_it_is_committed_and_its_result_is_the_one_reply() {
    let host = Fake::default();
    let mut runtime = equipped(&host);
    let (serial, _) = start(&mut runtime, "write", false);
    assert_eq!(news(&mut runtime), [], "nothing before a commit");
    rest(&mut runtime);
    let taken = news(&mut runtime);
    let [
        News::Began { .. },
        News::Requested {
            reference,
            actor,
            key,
            function,
            class,
            until,
            name,
            arguments,
        },
    ] = &taken[..]
    else {
        panic!("not a request: {taken:?}");
    };
    // `d1.query` is the ninth function, of the class Once, with the
    // time of its commit and the default of 30 s.
    assert_eq!((*actor, *key, *function, *class), (serial, (0, 0), 9, 2));
    assert_eq!((*until, name.as_str()), (30_000, "base"));
    // The statement, the parameters and the options, as terms without
    // the byte of the version, one after the other.
    let terms = [
        Term::binary(b"select 1".to_vec()).expect("a binary"),
        Term::Nil,
        module("module x abi 1\nconst #{}\n").parts().constants[0].clone(),
    ];
    let expected: Vec<u8> = terms
        .iter()
        .flat_map(|term| document(term)[1..].to_vec())
        .collect();
    assert_eq!(*arguments, (3, expected));
    assert_eq!(runtime.next_timer(), 30_000);
    let reference = *reference;

    // A result that is none, one whose atom the shard does not know,
    // and one for a statement the host did not say it would make.
    let ok = pair("ok", Term::Integer(5));
    let mut input = reference.to_le_bytes().to_vec();
    bytes(&mut input, &document(&Term::Integer(5)));
    assert_eq!(runtime.result(&input), Err(Refusal::BadInput));
    let unknown = pair("ok", atom("never_heard_of"));
    assert_eq!(
        runtime.result(&resulting(reference, &unknown)),
        Err(Refusal::BadTerm)
    );
    assert_eq!(
        runtime.result(&resulting(reference, &ok)),
        Err(Refusal::BadInput)
    );
    let mut short = resulting(reference, &ok);
    short.push(0);
    assert_eq!(runtime.result(&short), Err(Refusal::BadInput));

    // Begun, and then its result: the one reply.
    assert_eq!(runtime.begun(&reference.to_le_bytes()), Ok(vec![1]));
    assert_eq!(
        runtime.begun(&reference.to_le_bytes()[..7]),
        Err(Refusal::BadInput)
    );
    assert_eq!(runtime.persist(), Ok(1));
    assert_eq!(runtime.result(&resulting(reference, &ok)), Ok(vec![1]));
    rest(&mut runtime);
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial,
            how: 2,
            reason: Some(pair("wrote", ok.clone())),
        }]
    );
    // It is not there any more, and neither is one that never was.
    for none in [reference, reference + 100, 0] {
        assert_eq!(runtime.result(&resulting(none, &ok)), Ok(vec![0]));
        assert_eq!(runtime.begun(&none.to_le_bytes()), Ok(vec![0]));
    }
    assert_eq!(runtime.next_timer(), -1);
}

#[test]
fn a_request_the_host_did_not_make_is_answered_before_it_is_begun() {
    // For a quota, and when what counts it is not reached (contract 10
    // §8): the two results a statement takes that was not begun.
    for reason in ["quota", "unavailable"] {
        let host = Fake::default();
        let mut runtime = equipped(&host);
        let (serial, _) = start(&mut runtime, "write", false);
        rest(&mut runtime);
        let reference = requested_last(&mut runtime);
        let unmade = pair("error", atom(reason));
        assert_eq!(
            runtime.result(&resulting(reference, &pair("error", atom("failed")))),
            Err(Refusal::BadInput)
        );
        assert_eq!(runtime.result(&resulting(reference, &unmade)), Ok(vec![1]));
        rest(&mut runtime);
        assert_eq!(
            news(&mut runtime),
            [News::Ended {
                serial,
                how: 2,
                reason: Some(pair("wrote", unmade)),
            }]
        );
        assert_eq!(runtime.begun(&reference.to_le_bytes()), Ok(vec![0]));
    }
}

#[test]
fn a_request_that_is_not_answered_in_its_time_is_no_longer_wanted() {
    let host = Fake::default();
    let mut runtime = equipped(&host);
    let (serial, _) = start(&mut runtime, "get", false);
    rest(&mut runtime);
    let taken = news(&mut runtime);
    let Some(News::Requested {
        reference,
        function: 5,
        class: 0,
        until: 50,
        ..
    }) = taken.last()
    else {
        panic!("not a request: {taken:?}");
    };
    let reference = *reference;
    assert_eq!(runtime.next_timer(), 50);
    assert_eq!(runtime.advance(50), Ok(1));
    rest(&mut runtime);
    assert_eq!(
        news(&mut runtime),
        [
            News::Unwanted { reference },
            News::Ended {
                serial,
                how: 2,
                reason: Some(pair("got", pair("error", atom("timeout")))),
            }
        ]
    );
    let late = pair("ok", Term::binary(vec![1]).expect("a binary"));
    assert_eq!(runtime.result(&resulting(reference, &late)), Ok(vec![0]));
}

#[test]
fn a_result_that_is_longer_than_a_message_may_be_is_too_large() {
    let host = Fake::default();
    let mut runtime = Runtime::new(host.clone());
    runtime.load(module(CALLERS).as_bytes()).expect("loads");
    runtime
        .resources(&resourcing(&DECLARED))
        .expect("resources");
    // A message of 4 KiB at most.
    runtime.open(&opening(1, 0, &[(6, 4096)])).expect("opens");
    let (serial, _) = start(&mut runtime, "get", false);
    rest(&mut runtime);
    let reference = requested_last(&mut runtime);
    let large = pair("ok", Term::binary(vec![7; 5000]).expect("a binary"));
    assert_eq!(runtime.result(&resulting(reference, &large)), Ok(vec![1]));
    rest(&mut runtime);
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial,
            how: 2,
            reason: Some(pair("got", pair("error", atom("too_large")))),
        }]
    );
}

/// The last request `ravm_take` gives now.
fn requested_last(runtime: &mut Runtime<Fake>) -> u64 {
    news(runtime)
        .iter()
        .rev()
        .find_map(|news| match news {
            News::Requested { reference, .. } => Some(*reference),
            _ => None,
        })
        .expect("a request")
}

#[test]
fn a_durable_actor_has_its_capabilities_and_its_requests_in_the_next_instance() {
    let host = Fake::default();
    let mut runtime = equipped(&host);
    let (serial, _) = start(&mut runtime, "write", true);
    rest(&mut runtime);
    let reference = requested_last(&mut runtime);
    drop(runtime);

    // The next life is given the request again, once its recovery ran.
    let mut runtime = equipped(&host);
    assert_eq!(news(&mut runtime), []);
    rest(&mut runtime);
    assert_eq!(requested(&mut runtime), reference);
    // The host says it makes the statement, and is lost before it has
    // its result: the life after that answers for it.
    assert_eq!(runtime.begun(&reference.to_le_bytes()), Ok(vec![1]));
    assert_eq!(runtime.persist(), Ok(1));
    drop(runtime);
    let mut runtime = equipped(&host);
    rest(&mut runtime);
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial,
            how: 2,
            reason: Some(pair("wrote", pair("error", atom("interrupted")))),
        }]
    );

    // A capability that was granted in one life is the same in the
    // next: a durable actor that waits with one uses it there.
    let (serial, _) = start(&mut runtime, "get", true);
    rest(&mut runtime);
    let first = requested_last(&mut runtime);
    drop(runtime);
    let mut runtime = equipped(&host);
    rest(&mut runtime);
    assert_eq!(requested(&mut runtime), first);
    let found = pair("ok", Term::binary(vec![9]).expect("a binary"));
    assert_eq!(runtime.result(&resulting(first, &found)), Ok(vec![1]));
    rest(&mut runtime);
    assert_eq!(
        news(&mut runtime),
        [News::Ended {
            serial,
            how: 2,
            reason: Some(pair("got", found)),
        }]
    );
}
