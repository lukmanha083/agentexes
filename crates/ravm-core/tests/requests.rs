//! Asynchronous host calls (contract 09 §3.4, §4, §5, §7.2): what a
//! request is held against, what the host is given and when, the one
//! reply of each, and what a shard that was lost does with those that
//! were not answered.

use std::collections::BTreeMap;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::host::{Class, Kind, Request, Resource, Seeded};
use ravm_core::interp;
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, ResultError, Shard};
use ravm_core::store::MemoryStore;
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, DecodeOptions, decode_term};
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

/// Each function takes the map of its capabilities first, asks once
/// with the rest of its arguments, and ends with the result.
const PROGRAMS: &str = "module q abi 1
const <<119,101,98>>                    ; web
const <<98,117,99,107,101,116>>         ; bucket
const <<98,97,115,101>>                 ; base
const <<107>>                           ; the key k
const #{}
const <<98,111,120>>                    ; box
const <<116,97,110,107>>                ; tank

func fetch/3 export locals 0 stack 4
    LOAD_LOCAL 0
    CONST 0
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    HOST_CALL http.fetch 3
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func get/3 export locals 0 stack 4
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    HOST_CALL r2.get 3
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func delete/3 export locals 0 stack 4
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    HOST_CALL r2.delete 3
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func list/3 export locals 0 stack 4
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    HOST_CALL r2.list 3
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func put/4 export locals 0 stack 5
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    HOST_CALL r2.put 4
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func query/4 export locals 0 stack 5
    LOAD_LOCAL 0
    CONST 2
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    HOST_CALL d1.query 4
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func exec/4 export locals 0 stack 5
    LOAD_LOCAL 0
    CONST 5
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    HOST_CALL sandbox.exec 4
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func contain/4 export locals 0 stack 5
    LOAD_LOCAL 0
    CONST 6
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    HOST_CALL container.request 4
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func read/4 export locals 0 stack 5
    LOAD_LOCAL 0
    CONST 5
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    HOST_CALL sandbox.read 4
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

func write/5 export locals 0 stack 6
    LOAD_LOCAL 0
    CONST 5
    MAP_GET @none
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    LOAD_LOCAL 3
    LOAD_LOCAL 4
    HOST_CALL sandbox.write 5
    ATOM infinity
    RECEIVE_REF @none
    GET_ELEMENT 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Asks for an object N times and waits for none of them: ends with
; whatever message comes first.
func many/2 export locals 0 stack 4
loop:
    LOAD_LOCAL 1
    INT 1
    LT
    JUMP_IF_TRUE @asked
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    CONST 3
    CONST 4
    HOST_CALL r2.get 3
    POP
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
asked:
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Asks in its last turn.
func last/1 export locals 0 stack 4
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    CONST 3
    CONST 4
    HOST_CALL r2.get 3
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Asks, takes the reply, and waits 50 for another message: ends with
; `once`, or with what came.
func twice/1 export locals 0 stack 4
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    CONST 3
    CONST 4
    HOST_CALL r2.get 3
    ATOM infinity
    RECEIVE_REF @none
    POP
    INT 50
    RECEIVE @none
    RAISE exit
none:
    ATOM once
    RAISE exit
end
";

const NAMES: [&str; 5] = ["web", "bucket", "base", "box", "tank"];

/// A service that takes reads and writes below one prefix, a bucket
/// whose keys begin with `k`, a database, and the sandboxes and the
/// Containers whose names begin with `t-`.
fn resources() -> Vec<Resource> {
    let service = Resource {
        rights: 3,
        scope: b"https://api.example/v1/".to_vec(),
        headers: vec![String::from("authorization")],
        ..Resource::plain("web", Kind::Http)
    };
    let bucket = Resource {
        rights: 3,
        scope: b"k".to_vec(),
        ..Resource::plain("bucket", Kind::R2)
    };
    let base = Resource {
        rights: 2,
        ..Resource::plain("base", Kind::D1)
    };
    let sandboxes = Resource {
        rights: 3,
        scope: b"t-".to_vec(),
        ..Resource::plain("box", Kind::Sandbox)
    };
    let containers = Resource {
        rights: 3,
        scope: b"t-".to_vec(),
        headers: vec![String::from("authorization")],
        ..Resource::plain("tank", Kind::Container)
    };
    vec![service, bucket, base, sandboxes, containers]
}

fn code() -> (AtomTable, Release) {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let module = assemble(PROGRAMS, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    release
        .add(LoadedModule::load(&module, SHARD, &mut atoms).expect("loads"))
        .expect("a new name");
    (atoms, release)
}

type End = Result<Term, (interp::Class, Term)>;

/// A shard and its host: what the host was asked and has not answered,
/// what it was told is no longer wanted, and how actors ended.
struct World {
    shard: Shard,
    store: Option<MemoryStore>,
    asked: Vec<Request>,
    unwanted: Vec<Id>,
    ends: BTreeMap<Id, End>,
    charged: u64,
}

impl World {
    fn of(mut shard: Shard, store: Option<MemoryStore>) -> Self {
        let (host, _) = Seeded::new(1);
        shard
            .resources(resources(), Box::new(host))
            .expect("resources");
        shard.trace_slices(true);
        Self {
            shard,
            store,
            asked: Vec::new(),
            unwanted: Vec::new(),
            ends: BTreeMap::new(),
            charged: 0,
        }
    }

    fn new(config: Config) -> Self {
        let (atoms, release) = code();
        Self::of(Shard::new(SHARD, config, atoms, release), None)
    }

    fn stored(config: Config) -> Self {
        Self::over(config, MemoryStore::new())
    }

    fn over(config: Config, store: MemoryStore) -> Self {
        let (atoms, release) = code();
        let shard =
            Shard::open(SHARD, config, atoms, release, Box::new(store.clone())).expect("activates");
        Self::of(shard, Some(store))
    }

    /// The next life of the shard: its memory and its host's are lost.
    fn lost(self) -> Self {
        let store = self.store.clone().expect("a store");
        drop(self);
        Self::over(Config::default(), store)
    }

    fn start(&mut self, function: &str, arguments: &[Term], durable: bool) -> Id {
        let module = self.shard.atoms().lookup("q").expect("module atom");
        let function = self.shard.atoms().lookup(function).expect("function atom");
        let (pid, left_out) = self
            .shard
            .start(
                module,
                function,
                arguments,
                Priority::Normal,
                durable,
                &NAMES,
            )
            .expect("starts");
        assert_eq!(left_out, 0);
        pid
    }

    /// Runs the shard until nothing is runnable, and takes what it
    /// recorded.
    fn run(&mut self) {
        loop {
            let progress = self.shard.run();
            self.take();
            if progress != Progress::More {
                break;
            }
        }
    }

    fn take(&mut self) {
        for record in self.shard.take_records() {
            match record {
                Record::Requested(request) => self.asked.push(*request),
                Record::Unwanted { reference } => {
                    self.asked.retain(|request| request.reference != reference);
                    self.unwanted.push(reference);
                }
                Record::Slice {
                    reductions, beyond, ..
                } => self.charged += reductions + beyond,
                Record::Wanted { .. } => panic!("no host of these tests gives a module"),
                Record::Exited { pid, exit, remains } => {
                    let term = |word| {
                        remains
                            .arena()
                            .export(word, self.shard.atoms())
                            .expect("a term")
                    };
                    let end = match exit {
                        Exit::Normal => Ok(atom("normal")),
                        Exit::Raised {
                            class: interp::Class::Exit,
                            reason,
                        } => Ok(term(reason)),
                        Exit::Raised { class, reason } => Err((class, term(reason))),
                        Exit::Signal(reason) => Ok(reason.term().expect("a term")),
                        other => panic!("{other:?}"),
                    };
                    assert!(self.ends.insert(pid, end).is_none(), "ended twice");
                }
                _ => {}
            }
        }
        self.shard.check().expect("a sound shard");
        if self.store.is_some() {
            self.shard.check_stored().expect("is what the store holds");
        }
    }

    /// Starts `q:function`, runs it, and gives what it asked of the host
    /// or how it ended.
    fn ask(&mut self, function: &str, arguments: &[Term]) -> Result<Request, End> {
        let before = self.asked.len();
        let actor = self.start(function, arguments, false);
        self.run();
        match self.ends.get(&actor) {
            Some(end) => Err(end.clone()),
            None => {
                assert_eq!(self.asked.len(), before + 1);
                Ok(self.asked[before].clone())
            }
        }
    }

    /// The host gives the result of the first request it holds.
    fn answer(&mut self, result: &Term) -> Result<bool, ResultError> {
        let request = self.asked.remove(0);
        if request.class == Class::Once {
            assert!(self.shard.begun(request.reference));
            self.shard.persist();
        }
        let given = self.shard.result(request.reference, result);
        self.shard.persist();
        self.take();
        given
    }

    fn rows(&self, table: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
        let rows = self.store.as_ref().expect("a store").rows();
        rows.into_iter()
            .filter(|(name, _, _)| name == table)
            .map(|(_, key, value)| (key, value))
            .collect()
    }
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

fn text(text: &str) -> Term {
    Term::binary(text.as_bytes().to_vec()).expect("a binary")
}

fn map(pairs: &[(&str, Term)]) -> Term {
    let pairs = pairs
        .iter()
        .map(|(key, value)| (atom(key), value.clone()))
        .collect();
    Term::map(pairs).expect("a map")
}

fn pair(tag: &str, value: Term) -> Term {
    Term::tuple(vec![atom(tag), value]).expect("a tuple")
}

fn refused(reason: &str) -> Result<Request, End> {
    Err(Err((interp::Class::Error, atom(reason))))
}

fn none() -> Term {
    map(&[])
}

/// The arguments of `request` after the capability.
fn arguments(request: &Request) -> Vec<Term> {
    let mut rest = &request.arguments[..];
    let mut terms = Vec::new();
    while !rest.is_empty() {
        let (term, read) = decode_prefix(rest);
        terms.push(term);
        rest = &rest[read..];
    }
    terms
}

/// The first document of `bytes`, and how long it is.
fn decode_prefix(bytes: &[u8]) -> (Term, usize) {
    // Any atom, as a host knows them all (the External context takes
    // only those of a table).
    let options = DecodeOptions::new(Context::Storage, usize::MAX);
    (1..=bytes.len())
        .find_map(|end| {
            decode_term(&bytes[..end], &options)
                .ok()
                .map(|term| (term, end))
        })
        .unwrap_or_else(|| panic!("no term in {bytes:02x?}"))
}

#[test]
fn a_request_is_what_was_asked_and_its_reply_is_one_message() {
    let mut world = World::new(Config::default());
    let actor = world.start("twice", &[], false);
    world.run();
    let [request] = &world.asked[..] else {
        panic!("{:?}", world.asked);
    };
    assert_eq!(request.actor, actor);
    assert_eq!(request.name, "bucket");
    assert_eq!(request.class, Class::Again);
    assert!(!request.begun);
    assert_eq!(request.until, world.shard.now() + 30_000);
    assert_eq!(
        request.key(),
        format!("s1.a{}.t{}.c0", actor.serial, request.turn)
    );
    assert_eq!(arguments(request), [text("k"), none()]);
    assert_eq!(request.arguments(), 2);
    let reference = request.reference;
    assert_eq!(world.shard.requests().count(), 1);
    // Nothing reaches the actor before the result.
    assert!(world.ends.is_empty());
    assert_eq!(world.answer(&pair("ok", Term::Integer(7))), Ok(true));
    assert_eq!(world.shard.requests().count(), 0);
    // The same result again finds no request.
    assert_eq!(
        world.shard.result(reference, &pair("ok", Term::Integer(8))),
        Ok(false)
    );
    world.run();
    world.shard.advance(world.shard.now() + 50);
    world.run();
    assert_eq!(world.ends.get(&actor), Some(&Ok(atom("once"))));
    assert!(world.unwanted.is_empty());
}

#[test]
fn the_reply_holds_the_result_as_the_host_gave_it() {
    let mut world = World::new(Config::default());
    let actor = world.start("get", &[text("key"), none()], false);
    world.run();
    let value = map(&[("body", text("bytes")), ("size", Term::Integer(5))]);
    assert_eq!(world.answer(&pair("ok", value.clone())), Ok(true));
    world.run();
    assert_eq!(world.ends.get(&actor), Some(&Ok(pair("ok", value))));

    let actor = world.start("get", &[text("key"), none()], false);
    world.run();
    let failed = pair("failed", text("the service said 503"));
    assert_eq!(world.answer(&pair("error", failed.clone())), Ok(true));
    world.run();
    assert_eq!(world.ends.get(&actor), Some(&Ok(pair("error", failed))));
}

#[test]
fn a_result_that_is_none_is_refused_and_one_too_large_is_an_error() {
    let config = Config {
        max_message_bytes: 256,
        ..Config::default()
    };
    let mut world = World::new(config);
    let actor = world.start("get", &[text("k"), none()], false);
    world.run();
    let reference = world.asked[0].reference;
    for not_one in [
        atom("ok"),
        pair("done", Term::Integer(1)),
        Term::tuple(vec![atom("ok"), Term::Integer(1), Term::Integer(2)]).expect("a tuple"),
    ] {
        assert_eq!(
            world.shard.result(reference, &not_one),
            Err(ResultError::BadInput)
        );
    }
    assert_eq!(world.shard.requests().count(), 1);
    // A Reference of another shard, and one nothing was asked under.
    let other = Id::new(SHARD + 1, reference.serial.get()).expect("a serial");
    let result = pair("ok", Term::Integer(1));
    assert_eq!(world.shard.result(other, &result), Ok(false));
    assert!(!world.shard.begun(other));
    let unknown = Id::new(SHARD, 999).expect("a serial");
    assert_eq!(world.shard.result(unknown, &result), Ok(false));
    assert!(!world.shard.begun(unknown));
    // Larger than a message may be.
    let large = pair("ok", Term::binary(vec![7; 300]).expect("a binary"));
    assert_eq!(world.answer(&large), Ok(true));
    world.run();
    assert_eq!(
        world.ends.get(&actor),
        Some(&Ok(pair("error", atom("too_large"))))
    );
}

#[test]
fn a_result_with_more_atoms_than_the_table_takes_is_a_failure() {
    // A table with room for one atom more than the code has.
    let needed = code().0.len() + 1;
    let mut atoms = AtomTable::new(needed);
    let mut release = Release::new();
    let module = assemble(PROGRAMS, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    release
        .add(LoadedModule::load(&module, SHARD, &mut atoms).expect("loads"))
        .expect("a new name");
    let shard = Shard::new(SHARD, Config::default(), atoms, release);
    let mut world = World::of(shard, None);
    let actor = world.start("get", &[text("k"), none()], false);
    world.run();
    let two = Term::list(vec![atom("new_one"), atom("new_two")]);
    assert_eq!(world.answer(&pair("ok", two)), Ok(true));
    world.run();
    let failed = pair("failed", text("atom_limit"));
    assert_eq!(world.ends.get(&actor), Some(&Ok(pair("error", failed))));
}

#[test]
fn a_request_that_is_not_answered_in_its_time_times_out() {
    let mut world = World::new(Config::default());
    let options = map(&[("timeout", Term::Integer(40))]);
    let actor = world.start("get", &[text("k"), options], false);
    world.run();
    let reference = world.asked[0].reference;
    let until = world.shard.now() + 40;
    assert_eq!(world.asked[0].until, until);
    assert_eq!(world.shard.next_timer(), Some(until));
    world.shard.advance(until - 1);
    world.run();
    assert!(world.ends.is_empty() && world.unwanted.is_empty());
    // A request that times out counts among the timeouts that fired.
    assert_eq!(world.shard.advance(until), 1);
    world.run();
    assert_eq!(
        world.ends.get(&actor),
        Some(&Ok(pair("error", atom("timeout"))))
    );
    // The host is told, and its result comes to nothing.
    assert_eq!(world.unwanted, [reference]);
    assert_eq!(
        world.shard.result(reference, &pair("ok", Term::Integer(1))),
        Ok(false)
    );
    assert_eq!(world.shard.next_timer(), None);
}

#[test]
fn the_requests_of_an_actor_end_with_it() {
    let mut world = World::stored(Config::default());
    let volatile = world.start("many", &[Term::Integer(3)], false);
    let durable = world.start("many", &[Term::Integer(2)], true);
    world.run();
    assert_eq!(world.asked.len(), 5);
    assert_eq!(world.rows("host_call").len(), 2);
    let references: Vec<Id> = world.asked.iter().map(|asked| asked.reference).collect();
    assert!(world.shard.kill(volatile));
    assert!(world.shard.kill(durable));
    world.run();
    assert_eq!(world.ends.len(), 2);
    let mut unwanted = world.unwanted.clone();
    unwanted.sort();
    assert_eq!(unwanted, references);
    assert!(world.asked.is_empty());
    assert_eq!(world.shard.requests().count(), 0);
    assert!(world.rows("host_call").is_empty());
    for reference in references {
        assert_eq!(
            world.shard.result(reference, &pair("ok", Term::Integer(1))),
            Ok(false)
        );
    }
    // And what an actor asks in its last turn is not asked.
    let actor = world.start("last", &[], true);
    world.run();
    assert!(world.ends.contains_key(&actor));
    assert!(world.asked.is_empty() && world.rows("host_call").is_empty());
}

#[test]
fn http_fetch_is_held_against_its_resource() {
    let mut world = World::new(Config::default());
    let url = "https://api.example/v1/items";
    let request = |pairs: &[(&str, Term)]| {
        let mut all = vec![("url", text(url))];
        all.extend(pairs.iter().cloned());
        all.retain(|(key, _)| *key != "url" || !pairs.iter().any(|(other, _)| *other == "url"));
        if let Some(found) = pairs.iter().find(|(key, _)| *key == "url") {
            all.push(found.clone());
        }
        map(&all)
    };
    let mut fetch = |request: Term, options: Term| world.ask("fetch", &[request, options]);

    // A read by default, which may be made again.
    let asked = fetch(request(&[]), none()).expect("asked");
    assert_eq!((asked.class, asked.name.as_str()), (Class::Again, "web"));
    let head = fetch(request(&[("method", text("HEAD"))]), none()).expect("asked");
    assert_eq!(head.class, Class::Again);
    // Any other method is made once at most of a service that takes no
    // key.
    let header = Term::tuple(vec![text("content-type"), text("text/plain")]).expect("a tuple");
    let post = request(&[
        ("method", text("POST")),
        ("headers", Term::list(vec![header])),
        ("body", text("hello")),
    ]);
    let asked = fetch(post, map(&[("timeout", Term::Integer(300_000))])).expect("asked");
    assert_eq!(asked.class, Class::Once);
    assert_eq!(asked.until, 300_000);

    // What is no request.
    let header = |name: &str, value: &str| {
        let header = Term::tuple(vec![text(name), text(value)]).expect("a tuple");
        request(&[("headers", Term::list(vec![header]))])
    };
    for bad in [
        text(url),
        map(&[]),
        request(&[("url", text("http://api.example/v1/items"))]),
        request(&[("url", text("https://api.example/v1/a b"))]),
        request(&[("url", text("https://:443/v1/items"))]),
        request(&[("url", text("https:///v1/items"))]),
        request(&[("url", text(&format!("{url}/{}", "a".repeat(8192))))]),
        request(&[("method", text("get"))]),
        request(&[("method", text(""))]),
        request(&[("method", atom("get"))]),
        request(&[("body", Term::Integer(1))]),
        request(&[("headers", text("none"))]),
        request(&[("other", Term::Integer(1))]),
        // The key is the host's to give, and so is what the resource
        // adds.
        header("Idempotency-Key", "mine"),
        header("idempotency-key", "mine"),
        header("Authorization", "mine"),
        header("x\nb", "v"),
        header("x", "a\r\nb"),
        header("", "v"),
        // A name is a token: nothing a host could trim into another.
        header("Idempotency-Key ", "mine"),
        header("authorization:", "mine"),
        header("x a", "v"),
        header("x\u{e9}", "v"),
    ] {
        assert_eq!(fetch(bad.clone(), none()), refused("badarg"), "{bad:?}");
    }
    for bad in [
        atom("none"),
        map(&[("timeout", Term::Integer(0))]),
        map(&[("timeout", Term::Integer(300_001))]),
        map(&[("timeout", atom("infinity"))]),
        map(&[("limit", Term::Integer(1))]),
    ] {
        assert_eq!(
            fetch(request(&[]), bad.clone()),
            refused("badarg"),
            "{bad:?}"
        );
    }
    // Outside the prefix of the resource.
    for outside in [
        "https://api.example/v2/items",
        "https://api.example.evil/v1/items",
        "https://api.example/v1",
    ] {
        assert_eq!(
            fetch(request(&[("url", text(outside))]), none()),
            refused("denied"),
            "{outside}"
        );
    }
}

#[test]
fn a_write_needs_the_right_and_a_keyed_service_may_be_asked_again() {
    let (atoms, release) = code();
    let mut world = World::of(Shard::new(SHARD, Config::default(), atoms, release), None);
    let mut resources = resources();
    resources[0].rights = 1;
    resources[1].rights = 1;
    let (host, _) = Seeded::new(2);
    world
        .shard
        .resources(resources.clone(), Box::new(host))
        .expect("resources");
    let url = text("https://api.example/v1/items");
    let post = map(&[("url", url.clone()), ("method", text("POST"))]);
    assert_eq!(
        world.ask("fetch", &[post.clone(), none()]),
        refused("denied")
    );
    assert!(world.ask("fetch", &[map(&[("url", url)]), none()]).is_ok());
    assert_eq!(
        world.ask("put", &[text("k1"), text("body"), none()]),
        refused("denied")
    );
    assert_eq!(
        world.ask("delete", &[text("k1"), none()]),
        refused("denied")
    );
    assert!(world.ask("get", &[text("k1"), none()]).is_ok());
    // A badly made request is that before it is one that is not
    // allowed.
    assert_eq!(
        world.ask("put", &[text("k1"), Term::Integer(1), none()]),
        refused("badarg")
    );

    resources[0].rights = 2;
    resources[0].keyed = true;
    resources[1].rights = 2;
    let (host, _) = Seeded::new(3);
    world
        .shard
        .resources(resources, Box::new(host))
        .expect("resources");
    let asked = world.ask("fetch", &[post, none()]).expect("asked");
    assert_eq!(asked.class, Class::Keyed);
    let get = map(&[("url", text("https://api.example/v1/items"))]);
    assert_eq!(world.ask("fetch", &[get, none()]), refused("denied"));
    assert_eq!(world.ask("get", &[text("k1"), none()]), refused("denied"));
    assert!(world.ask("delete", &[text("k1"), none()]).is_ok());
}

#[test]
fn the_objects_of_a_bucket_are_asked_for_by_keys_below_its_prefix() {
    let mut world = World::new(Config::default());
    let get = world.ask("get", &[text("key"), none()]).expect("asked");
    assert_eq!((get.class, get.name.as_str()), (Class::Again, "bucket"));
    let range = map(&[
        ("offset", Term::Integer(0)),
        ("length", Term::Integer(16)),
        ("timeout", Term::Integer(1)),
    ]);
    let ranged = world
        .ask("get", &[text("key"), range.clone()])
        .expect("asked");
    assert_eq!(arguments(&ranged), [text("key"), range]);
    let put = world
        .ask("put", &[text("key"), text("body"), none()])
        .expect("asked");
    assert_eq!(put.class, Class::Again);
    assert_eq!(arguments(&put), [text("key"), text("body"), none()]);
    assert!(world.ask("delete", &[text("key"), none()]).is_ok());
    let page = map(&[("from", text("key5")), ("limit", Term::Integer(1000))]);
    assert!(world.ask("list", &[text("k"), page]).is_ok());

    assert_eq!(
        world.ask("get", &[text("other"), none()]),
        refused("denied")
    );
    assert_eq!(world.ask("list", &[text(""), none()]), refused("denied"));
    let long = "k".repeat(1025);
    for (function, arguments) in [
        ("get", vec![atom("key"), none()]),
        ("get", vec![text(&long), none()]),
        (
            "get",
            vec![text("key"), map(&[("offset", Term::Integer(-1))])],
        ),
        (
            "get",
            vec![text("key"), map(&[("limit", Term::Integer(1))])],
        ),
        ("list", vec![text("k"), map(&[("limit", Term::Integer(0))])]),
        (
            "list",
            vec![text("k"), map(&[("limit", Term::Integer(1001))])],
        ),
        ("list", vec![text("k"), map(&[("from", atom("a"))])]),
        (
            "list",
            vec![text("k"), map(&[("offset", Term::Integer(1))])],
        ),
        (
            "delete",
            vec![text("key"), map(&[("length", Term::Integer(1))])],
        ),
        ("put", vec![text("key"), atom("body"), none()]),
        ("put", vec![text("key"), text("body"), Term::Nil]),
    ] {
        assert_eq!(
            world.ask(function, &arguments),
            refused("badarg"),
            "{function} {arguments:?}"
        );
    }
}

#[test]
fn a_container_is_asked_by_a_name_and_a_path() {
    let mut world = World::new(Config::default());
    let get = map(&[("path", text("/items?n=1"))]);
    let read = world
        .ask("contain", &[text("t-1"), get.clone(), none()])
        .expect("asked");
    assert_eq!((read.class, read.name.as_str()), (Class::Again, "tank"));
    assert_eq!(arguments(&read), [text("t-1"), get.clone(), none()]);
    let post = map(&[
        ("method", text("POST")),
        ("path", text("/run")),
        ("body", text("work")),
    ]);
    let made = world
        .ask("contain", &[text("t-1"), post.clone(), none()])
        .expect("asked");
    // Made once at most while the Container knows no key, and with a
    // minute where a service of `http` has half of one.
    assert_eq!(made.class, Class::Once);
    let file = world
        .ask("read", &[text("t-1"), text("/work/a"), none()])
        .expect("asked");
    assert_eq!(made.until - file.until, 30_000);
    let long = map(&[("timeout", Term::Integer(900_000))]);
    assert!(
        world
            .ask("contain", &[text("t-1"), get.clone(), long])
            .is_ok()
    );

    for name in ["other", "t", "T-1"] {
        assert_eq!(
            world.ask("contain", &[text(name), get.clone(), none()]),
            refused("denied"),
            "{name}"
        );
    }
    let long = format!("/{}", "a".repeat(8192));
    let header = |name: &str| {
        map(&[
            ("path", text("/run")),
            (
                "headers",
                Term::list(vec![
                    Term::tuple(vec![text(name), text("v")]).expect("a tuple"),
                ]),
            ),
        ])
    };
    for (request, options) in [
        (none(), none()),
        (map(&[("path", atom("run"))]), none()),
        (map(&[("path", text("run"))]), none()),
        (map(&[("path", text("/a/../b"))]), none()),
        (map(&[("path", text("/a/%2e%2e/b"))]), none()),
        (map(&[("path", text("/a b"))]), none()),
        (map(&[("path", text("/a#b"))]), none()),
        (map(&[("path", text(&long))]), none()),
        (map(&[("path", text("/run")), ("url", text("a"))]), none()),
        (
            map(&[("path", text("/run")), ("method", text("get"))]),
            none(),
        ),
        (map(&[("path", text("/run")), ("body", atom("a"))]), none()),
        // A header the host adds is not the program's to send.
        (header("Authorization"), none()),
        (get.clone(), map(&[("timeout", Term::Integer(900_001))])),
    ] {
        assert_eq!(
            world.ask("contain", &[text("t-1"), request.clone(), options]),
            refused("badarg"),
            "{request:?}"
        );
    }
    for name in ["", "t-1/x", "t 1"] {
        assert_eq!(
            world.ask("contain", &[text(name), get.clone(), none()]),
            refused("badarg"),
            "{name}"
        );
    }
    assert!(
        world
            .ask("contain", &[text("t-1"), header("x-a"), none()])
            .is_ok()
    );

    // Without the right to write a Container is asked by `GET` and
    // `HEAD` alone, and one that knows a key may be asked again with it.
    let mut resources = resources();
    resources[4].rights = 1;
    let (host, _) = Seeded::new(2);
    world
        .shard
        .resources(resources.clone(), Box::new(host))
        .expect("resources");
    assert_eq!(
        world.ask("contain", &[text("t-1"), post.clone(), none()]),
        refused("denied")
    );
    assert!(
        world
            .ask("contain", &[text("t-1"), get.clone(), none()])
            .is_ok()
    );
    resources[4].rights = 2;
    resources[4].keyed = true;
    let (host, _) = Seeded::new(3);
    world
        .shard
        .resources(resources, Box::new(host))
        .expect("resources");
    let keyed = world
        .ask("contain", &[text("t-1"), post, none()])
        .expect("asked");
    assert_eq!(keyed.class, Class::Keyed);
    assert_eq!(
        world.ask("contain", &[text("t-1"), get, none()]),
        refused("denied")
    );
}

#[test]
fn a_sandbox_is_asked_by_a_name_below_its_prefix() {
    let mut world = World::new(Config::default());
    let command = map(&[
        ("cmd", text("wc -c")),
        ("stdin", text("four")),
        ("limit", Term::Integer(1_000_000)),
    ]);
    let exec = world
        .ask("exec", &[text("t-1"), command.clone(), none()])
        .expect("asked");
    // A command is made once at most while its sandbox knows no key.
    assert_eq!((exec.class, exec.name.as_str()), (Class::Once, "box"));
    assert_eq!(arguments(&exec), [text("t-1"), command.clone(), none()]);
    let read = world
        .ask("read", &[text("t-1"), text("/work/a"), none()])
        .expect("asked");
    assert_eq!(read.class, Class::Again);
    // A command has twice the time of a file, and may have more.
    assert_eq!(exec.until - read.until, 30_000);
    let long = map(&[("timeout", Term::Integer(600_000))]);
    assert!(
        world
            .ask("exec", &[text("t-1"), command.clone(), long.clone()])
            .is_ok()
    );
    let write = world
        .ask(
            "write",
            &[text("t-1"), text("/work/a"), text("body"), none()],
        )
        .expect("asked");
    assert_eq!(write.class, Class::Again);
    assert_eq!(
        arguments(&write),
        [text("t-1"), text("/work/a"), text("body"), none()]
    );

    let only = map(&[("cmd", text("true"))]);
    for name in ["other", "t", "T-1"] {
        assert_eq!(
            world.ask("exec", &[text(name), only.clone(), none()]),
            refused("denied"),
            "{name}"
        );
    }
    let path = "/".repeat(1025);
    let name = format!("t-{}", "a".repeat(63));
    for (function, arguments) in [
        ("exec", vec![atom("t-1"), only.clone(), none()]),
        ("exec", vec![text(""), only.clone(), none()]),
        ("exec", vec![text("t-1/x"), only.clone(), none()]),
        ("exec", vec![text("t-1 "), only.clone(), none()]),
        ("exec", vec![text(&name), only.clone(), none()]),
        ("exec", vec![text("t-1"), none(), none()]),
        (
            "exec",
            vec![text("t-1"), map(&[("cmd", atom("true"))]), none()],
        ),
        (
            "exec",
            vec![
                text("t-1"),
                map(&[("cmd", text("true")), ("stdin", atom("a"))]),
                none(),
            ],
        ),
        (
            "exec",
            vec![
                text("t-1"),
                map(&[("cmd", text("true")), ("limit", Term::Integer(0))]),
                none(),
            ],
        ),
        (
            "exec",
            vec![
                text("t-1"),
                map(&[("cmd", text("true")), ("url", text("a"))]),
                none(),
            ],
        ),
        (
            "exec",
            vec![
                text("t-1"),
                only.clone(),
                map(&[("timeout", Term::Integer(600_001))]),
            ],
        ),
        ("read", vec![text("t-1"), text("/work/a"), long]),
        ("read", vec![text("t-1"), atom("a"), none()]),
        ("read", vec![text("t-1"), text(&path), none()]),
        (
            "read",
            vec![
                text("t-1"),
                Term::binary(vec![0xFF]).expect("a binary"),
                none(),
            ],
        ),
        (
            "write",
            vec![text("t-1"), text("/work/a"), atom("body"), none()],
        ),
        (
            "write",
            vec![text("t 1"), text("/work/a"), text("body"), none()],
        ),
    ] {
        assert_eq!(
            world.ask(function, &arguments),
            refused("badarg"),
            "{function} {arguments:?}"
        );
    }

    // Without the right to write a sandbox is read only, and one whose
    // service knows a key may be asked again with it.
    let mut resources = resources();
    resources[3].rights = 1;
    let (host, _) = Seeded::new(2);
    world
        .shard
        .resources(resources.clone(), Box::new(host))
        .expect("resources");
    assert_eq!(
        world.ask("exec", &[text("t-1"), only.clone(), none()]),
        refused("denied")
    );
    assert_eq!(
        world.ask("write", &[text("t-1"), text("/a"), text("b"), none()]),
        refused("denied")
    );
    assert!(
        world
            .ask("read", &[text("t-1"), text("/a"), none()])
            .is_ok()
    );
    resources[3].rights = 2;
    resources[3].keyed = true;
    let (host, _) = Seeded::new(3);
    world
        .shard
        .resources(resources, Box::new(host))
        .expect("resources");
    let keyed = world
        .ask("exec", &[text("t-1"), only, none()])
        .expect("asked");
    assert_eq!(keyed.class, Class::Keyed);
    assert_eq!(
        world.ask("read", &[text("t-1"), text("/a"), none()]),
        refused("denied")
    );
}

#[test]
fn a_statement_is_made_once_at_most_and_only_when_the_host_said_so() {
    let mut world = World::new(Config::default());
    let params = Term::list(vec![
        Term::Integer(1),
        text("two"),
        Term::float(3.0).expect("a float"),
        atom("undefined"),
        pair("blob", text("bytes")),
    ]);
    let sql = text("insert into t values (?, ?, ?, ?, ?)");
    let asked = world
        .ask("query", &[sql.clone(), params.clone(), none()])
        .expect("asked");
    assert_eq!((asked.class, asked.name.as_str()), (Class::Once, "base"));
    assert_eq!(arguments(&asked), [sql.clone(), params, none()]);
    // A result of a statement the host never said it would make.
    let result = pair("ok", Term::Nil);
    assert_eq!(
        world.shard.result(asked.reference, &result),
        Err(ResultError::BadInput)
    );
    assert!(world.shard.begun(asked.reference));
    assert!(world.shard.begun(asked.reference));
    assert!(world.shard.requests().all(|request| request.begun));
    assert_eq!(world.shard.result(asked.reference, &result), Ok(true));
    assert!(!world.shard.begun(asked.reference));
    // But the two that say the host did not make it (contract 10 §8),
    // and no other failure.
    for reason in ["quota", "unavailable"] {
        let asked = world
            .ask("query", &[sql.clone(), Term::Nil, none()])
            .expect("asked");
        for other in [
            pair("error", atom("failed")),
            pair("error", pair(reason, Term::Nil)),
            pair("ok", atom(reason)),
        ] {
            assert_eq!(
                world.shard.result(asked.reference, &other),
                Err(ResultError::BadInput)
            );
        }
        let unmade = pair("error", atom(reason));
        assert_eq!(world.shard.result(asked.reference, &unmade), Ok(true));
        assert!(!world.shard.begun(asked.reference));
    }

    let hundred = Term::list(vec![Term::Integer(0); 100]);
    assert!(world.ask("query", &[sql.clone(), hundred, none()]).is_ok());
    for (statement, params) in [
        (text(""), Term::Nil),
        (atom("select"), Term::Nil),
        (sql.clone(), atom("none")),
        (sql.clone(), Term::list(vec![Term::Integer(0); 101])),
        (sql.clone(), Term::list(vec![atom("null")])),
        (sql.clone(), Term::list(vec![pair("blob", atom("bytes"))])),
        (sql.clone(), Term::list(vec![Term::list(vec![])])),
    ] {
        assert_eq!(
            world.ask("query", &[statement, params.clone(), none()]),
            refused("badarg"),
            "{params:?}"
        );
    }
}

#[test]
fn an_actor_and_a_shard_hold_so_many_requests_and_no_more() {
    let mut world = World::new(Config::default());
    let sixteen = world.start("many", &[Term::Integer(16)], false);
    let more = world.start("many", &[Term::Integer(17)], false);
    world.run();
    assert!(!world.ends.contains_key(&sixteen));
    assert_eq!(
        world.ends.get(&more),
        Some(&Err((interp::Class::Error, atom("system_limit"))))
    );
    // The turn that was refused asked nothing.
    assert_eq!(world.asked.len(), 16);

    let config = Config {
        max_requests: 5,
        ..Config::default()
    };
    let mut world = World::new(config);
    let first = world.start("many", &[Term::Integer(3)], false);
    let second = world.start("many", &[Term::Integer(3)], false);
    world.run();
    assert!(!world.ends.contains_key(&first));
    assert_eq!(
        world.ends.get(&second),
        Some(&Err((interp::Class::Error, atom("system_limit"))))
    );
    // A request that is answered leaves room for another.
    assert_eq!(world.answer(&pair("ok", Term::Nil)), Ok(true));
    world.run();
    assert!(world.ends.contains_key(&first));
    let third = world.start("many", &[Term::Integer(3)], false);
    world.run();
    assert!(!world.ends.contains_key(&third));

    // And the bytes of their arguments together.
    let config = Config {
        max_request_bytes: 600,
        ..Config::default()
    };
    let mut world = World::new(config);
    let body = Term::binary(vec![1; 256]).expect("a binary");
    assert!(world.ask("put", &[text("k"), body.clone(), none()]).is_ok());
    assert!(world.ask("put", &[text("k"), body.clone(), none()]).is_ok());
    assert_eq!(
        world.ask("put", &[text("k"), body.clone(), none()]),
        refused("system_limit")
    );
    // Arguments larger than a message may be.
    let config = Config {
        max_message_bytes: 128,
        ..Config::default()
    };
    let mut world = World::new(config);
    assert_eq!(
        world.ask("put", &[text("k"), body, none()]),
        refused("system_limit")
    );
    // A term that means nothing outside the shard is no argument.
    let mut world = World::new(Config::default());
    let pid = Term::Pid(Id::new(SHARD, 1).expect("a serial"));
    let params = Term::list(vec![pid]);
    assert_eq!(
        world.ask("query", &[text("select ?"), params, none()]),
        refused("badarg")
    );
}

#[test]
fn a_durable_actor_has_a_row_for_each_request_until_its_reply() {
    let mut world = World::stored(Config::default());
    let volatile = world.start("get", &[text("k1"), none()], false);
    world.run();
    // What a volatile actor asked is in no row.
    assert!(world.rows("host_call").is_empty());
    assert_eq!(world.rows("capability").len(), NAMES.len());
    let durable = world.start("get", &[text("k2"), none()], true);
    world.run();
    let [(key, value)] = &world.rows("host_call")[..] else {
        panic!("{:?}", world.rows("host_call"));
    };
    let asked = world.asked[1].clone();
    assert_eq!(key[..], asked.reference.serial.get().to_be_bytes());
    // Its actor, turn and place in it, the function, the class, not
    // begun, its time, and the name of its resource.
    let serial = u8::try_from(durable.serial.get()).expect("small");
    let turn = u8::try_from(asked.turn).expect("small");
    let until = asked.until;
    assert_eq!(until, 30_000);
    assert_eq!(
        value[..12],
        [serial, turn, 0, 5, 0, 0, 0xb0, 0xea, 0x01, 6, b'b', b'u']
    );
    assert!(value.ends_with(&asked.arguments));
    let format = world
        .rows("meta")
        .into_iter()
        .find(|(key, _)| key == b"format")
        .expect("a format");
    assert_eq!(format.1, [3]);

    // The reply and the end of the row are one transaction.
    world.asked.remove(0);
    assert_eq!(world.answer(&pair("ok", Term::Integer(2))), Ok(true));
    assert!(world.rows("host_call").is_empty());
    world.run();
    assert_eq!(
        world.ends.get(&durable),
        Some(&Ok(pair("ok", Term::Integer(2))))
    );
    assert!(!world.ends.contains_key(&volatile));
}

#[test]
fn a_grant_alone_makes_the_store_one_of_format_three() {
    let mut world = World::stored(Config::default());
    let format = |world: &World| {
        let rows = world.rows("meta");
        let row = rows.iter().find(|(key, _)| key == b"format");
        row.expect("a format").1.clone()
    };
    assert_eq!(format(&world), [1]);
    world.start("many", &[Term::Integer(0)], false);
    world.run();
    assert_eq!(world.rows("capability").len(), NAMES.len());
    assert_eq!(format(&world), [3]);
}

#[test]
fn a_shard_that_was_lost_gives_the_requests_of_durable_actors_again() {
    let mut world = World::stored(Config::default());
    let volatile = world.start("get", &[text("k1"), none()], false);
    let durable = world.start("get", &[text("k2"), none()], true);
    world.run();
    let before = world.asked[1].clone();
    assert_eq!(before.actor, durable);

    let mut world = world.lost();
    // Before the recovery nothing is asked again.
    assert!(world.asked.is_empty());
    world.run();
    let [again] = &world.asked[..] else {
        panic!("{:?}", world.asked);
    };
    // The same request under the same key, and nothing of the volatile
    // actor, which is gone.
    assert_eq!(*again, before);
    assert_eq!(again.key(), before.key());
    let _ = volatile;
    assert_eq!(world.shard.actors(), 1);
    assert_eq!(world.answer(&pair("ok", Term::Integer(3))), Ok(true));
    world.run();
    assert_eq!(
        world.ends.get(&durable),
        Some(&Ok(pair("ok", Term::Integer(3))))
    );
    assert!(world.rows("host_call").is_empty());

    // An actor that is started in this life has the capabilities of the
    // first: the rows are read, and none is made.
    assert_eq!(world.rows("capability").len(), NAMES.len());
    let later = world.start("get", &[text("k3"), none()], true);
    world.run();
    assert_eq!(world.rows("capability").len(), NAMES.len());
    assert_eq!(world.asked[0].actor, later);
}

#[test]
fn a_statement_that_was_begun_when_the_shard_was_lost_is_interrupted() {
    let mut world = World::stored(Config::default());
    let sql = text("update t set n = n + 1");
    let begun = world.start("query", &[sql.clone(), Term::Nil, none()], true);
    let waiting = world.start("query", &[sql.clone(), Term::Nil, none()], true);
    let read = world.start("get", &[text("k"), none()], true);
    world.run();
    assert_eq!(world.asked.len(), 3);
    // The host says it makes the first, and the read: only a statement
    // is marked.
    assert!(world.shard.begun(world.asked[0].reference));
    assert!(world.shard.begun(world.asked[2].reference));
    assert!(world.shard.persist());
    world.take();

    let mut world = world.lost();
    world.run();
    // Nobody knows whether the first was made: it is not made again.
    assert_eq!(
        world.ends.get(&begun),
        Some(&Ok(pair("error", atom("interrupted"))))
    );
    let actors: Vec<Id> = world.asked.iter().map(|asked| asked.actor).collect();
    assert_eq!(actors, [waiting, read]);
    assert!(world.asked.iter().all(|asked| !asked.begun));
    assert_eq!(world.rows("host_call").len(), 2);
    assert_eq!(world.answer(&pair("ok", Term::Nil)), Ok(true));
    assert_eq!(world.answer(&pair("ok", Term::Nil)), Ok(true));
    world.run();
    assert_eq!(world.ends.len(), 3);
    assert!(world.unwanted.is_empty());
}

#[test]
fn an_actor_that_ends_while_its_statement_waits_to_be_interrupted_is_not_answered() {
    let mut world = World::stored(Config::default());
    let sql = text("update t set n = n + 1");
    let first = world.start("query", &[sql.clone(), Term::Nil, none()], true);
    let second = world.start("query", &[sql.clone(), Term::Nil, none()], true);
    world.run();
    assert!(world.shard.begun(world.asked[0].reference));
    assert!(world.shard.begun(world.asked[1].reference));
    assert!(world.shard.persist());
    // A recovery in pieces of one step: the first is answered, and the
    // second actor is killed before its request is.
    let store = world.store.clone().expect("a store");
    drop(world);
    let config = Config {
        shard_slice: 1,
        ..Config::default()
    };
    let mut world = World::over(config, store);
    world.shard.run();
    world.take();
    assert_eq!(world.shard.requests().count(), 1);
    // And a result for it is not taken: the host of this life was not
    // given the request.
    let waiting = world.shard.requests().next().expect("a request").reference;
    assert!(!world.shard.begun(waiting));
    assert_eq!(
        world.shard.result(waiting, &pair("ok", Term::Integer(7))),
        Ok(false)
    );
    assert!(world.shard.kill(second));
    world.shard.check().expect("a sound shard");
    world.run();
    assert_eq!(
        world.ends.get(&first),
        Some(&Ok(pair("error", atom("interrupted"))))
    );
    assert_eq!(world.ends.get(&second), Some(&Ok(atom("killed"))));
    assert!(world.rows("host_call").is_empty());
    assert!(world.asked.is_empty() && world.unwanted.is_empty());
}

#[test]
fn what_is_refused_is_charged_for_the_bytes_that_were_looked_at() {
    let charged = |key: usize| {
        let mut world = World::new(Config::default());
        // A key that is no text, and is found so at its end.
        let mut bytes = vec![b'k'; key];
        bytes.push(0xff);
        let key = Term::binary(bytes).expect("a binary");
        assert_eq!(world.ask("get", &[key, none()]), refused("badarg"));
        world.charged
    };
    assert_eq!(charged(639), charged(0) + 10);
    // And headers up to the one that is refused.
    let charged = |value: usize| {
        let mut world = World::new(Config::default());
        let header = |name: &str, value: Vec<u8>| {
            Term::tuple(vec![text(name), Term::binary(value).expect("a binary")]).expect("a tuple")
        };
        let headers = Term::list(vec![
            header("x-a", vec![b'v'; value]),
            header("idempotency-key", b"mine".to_vec()),
        ]);
        let request = map(&[
            ("url", text("https://api.example/v1/")),
            ("headers", headers),
        ]);
        assert_eq!(world.ask("fetch", &[request, none()]), refused("badarg"));
        world.charged
    };
    assert_eq!(charged(6400), charged(0) + 100);
}

#[test]
fn a_reply_brings_back_an_actor_that_is_not_in_memory() {
    let config = Config {
        max_loaded: 0,
        passivate_after: 0,
        ..Config::default()
    };
    let mut world = World::stored(config);
    let actor = world.start("get", &[text("k"), none()], true);
    world.run();
    assert_eq!(world.shard.in_memory(), 0);
    assert_eq!(world.shard.requests().count(), 1);
    assert_eq!(world.answer(&pair("ok", Term::Integer(1))), Ok(true));
    world.run();
    assert_eq!(
        world.ends.get(&actor),
        Some(&Ok(pair("ok", Term::Integer(1))))
    );
}

#[test]
fn a_time_that_came_while_the_shard_was_gone_is_a_timeout_in_the_next_life() {
    let mut world = World::stored(Config::default());
    let actor = world.start("get", &[text("k"), none()], true);
    world.run();
    let mut world = world.lost();
    // The shard is told the time before anything else (contract 07
    // §6.2): the request is not given to the host again, and nothing
    // is done about its time while the shard recovers.
    world.shard.advance(30_000);
    world.run();
    assert!(world.ends.is_empty() && world.asked.is_empty());
    assert_eq!(world.shard.next_timer(), Some(30_000));
    world.shard.advance(30_000);
    world.run();
    assert_eq!(
        world.ends.get(&actor),
        Some(&Ok(pair("error", atom("timeout"))))
    );
    // The host was never given it, and is not told to drop it.
    assert!(world.unwanted.is_empty());
    assert!(world.rows("host_call").is_empty());
    assert!(world.asked.is_empty());
}

/// A module whose `f/2` takes the capability of the bucket and does
/// `body` as many times as its second argument says, with the
/// capability in slot 2 and a key of `key` bytes as constant 1.
fn looping(key: usize, body: &str) -> String {
    let key = vec!["107"; key].join(",");
    format!(
        "module l abi 1
const <<98,117,99,107,101,116>>
const <<{key}>>
const #{{}}
func f/2 export locals 1 stack 4
    LOAD_LOCAL 0
    CONST 0
    MAP_GET @done
    STORE_LOCAL 2
loop:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
    LOAD_LOCAL 2
    CONST 1
    CONST 2
{body}
    LOAD_LOCAL 1
    INT 1
    SUB
    STORE_LOCAL 1
    JUMP @loop
done:
    NIL
    RETURN
end
"
    )
}

/// What one round of the loop of `source` is charged.
fn round(source: &str) -> u64 {
    let cost = |count: i64| {
        let mut atoms = AtomTable::default();
        let mut release = Release::new();
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
        release
            .add(LoadedModule::load(&module, SHARD, &mut atoms).expect("loads"))
            .expect("a new name");
        let mut world = World::of(Shard::new(SHARD, Config::default(), atoms, release), None);
        let module = world.shard.atoms().lookup("l").expect("module atom");
        let function = world.shard.atoms().lookup("f").expect("function atom");
        let arguments = [Term::Integer(count)];
        world
            .shard
            .start(
                module,
                function,
                &arguments,
                Priority::Normal,
                false,
                &NAMES,
            )
            .expect("starts");
        world.run();
        assert_eq!(world.ends.len(), 1);
        world.charged
    };
    cost(1) - cost(0)
}

#[test]
fn a_request_costs_four_and_sixteen_and_what_its_arguments_do() {
    const ASKS: &str = "    HOST_CALL r2.get 3\n    POP";
    const DROPS: &str = "    POP\n    POP\n    POP";
    // In place of two `POP`s: one instruction less, 4 for the call, 16
    // for the request (specification §9.3), and the two arguments
    // encoded as `SEND` encodes a message: 2 for each term, and 1 for
    // the byte of the key.
    assert_eq!(
        round(&looping(1, ASKS)) + 1,
        round(&looping(1, DROPS)) + 4 + 16 + 2 + 2 + 1
    );
    // A key of 640 bytes: 10 for the bytes that are held against the
    // scope, 1 for every 64, and 21 for those that are encoded, as
    // the encoding of a message charges them.
    assert_eq!(
        round(&looping(640, ASKS)) + 1,
        round(&looping(640, DROPS)) + 4 + 16 + 2 + 2 + 10 + 21
    );
}

#[test]
fn a_request_is_charged_by_what_is_looked_at_and_what_is_encoded() {
    let charged = |body: usize| {
        let mut world = World::new(Config::default());
        let body = Term::binary(vec![b'x'; body]).expect("a binary");
        world.start("put", &[text("k"), body, none()], false);
        world.run();
        assert_eq!(world.asked.len(), 1);
        (world.charged, world.asked[0].arguments.len())
    };
    let (small, bytes) = charged(0);
    let (large, more) = charged(64 << 10);
    assert_eq!(more - bytes, (64 << 10) + 2);
    // The body is encoded and not looked at: its bytes are charged as
    // those of a message that is sent.
    let per_byte = (large - small) as f64 / (64 << 10) as f64;
    assert!((0.01..0.1).contains(&per_byte), "{per_byte}");
}
