//! Host calls and capabilities (contract 09): what a shard grants, what
//! a call is held against, what a module may name, and what a call is
//! charged. The cases of the functions themselves are the semantic
//! suite's (`tests/suite/hosts.rasm`).

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadError, LoadedModule, Release};
use ravm_core::host::{Kind, Level, Lines, MAX_CAPABILITIES, Resource, ResourceError, Seeded};
use ravm_core::interp::Class;
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard, SpawnError};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

const PROGRAMS: &str = "module h abi 1
const <<99,108,111,99,107>>             ; clock
const <<108,111,103>>                   ; log
const <<114,97,110,100,111,109>>        ; random
const <<97,32,108,105,110,101>>         ; a line
const <<48,49,50,51,52,53,54,55,56,57,48,49,50,51,52,53,54,55,56,57,48,49,50,51,52,53,54,55,56,57,48,49,50,51,52,53,54,55,56,57,48,49,50,51,52,53,54,55,56,57,48,49,50,51,52,53,54,55,56,57,48,49,50,51>>
const <<>>
const <<105,110,115,112,101,99,116>>    ; inspect

; Ends with the capability of `clock`.
func gives/1 export locals 0 stack 2
    LOAD_LOCAL 0
    CONST 0
    MAP_GET @none
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Ends with how many resources it was granted.
func counts/1 export locals 0 stack 1
    LOAD_LOCAL 0
    SIZE
    RAISE exit
end

; Waits for 10, then ends with the time.
func later/1 export locals 0 stack 2
    INT 10
    RECEIVE @late
    RAISE exit
late:
    LOAD_LOCAL 0
    CONST 0
    MAP_GET @none
    HOST_CALL clock.now 1
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Ends with what the shard says of the actor it is given.
func looks/2 export locals 0 stack 2
    LOAD_LOCAL 0
    CONST 6
    MAP_GET @none
    LOAD_LOCAL 1
    HOST_CALL inspect.actor 2
    RAISE exit
none:
    ATOM none
    RAISE exit
end

; Writes two lines.
func writes/1 export locals 0 stack 3
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    ATOM warn
    CONST 3
    HOST_CALL log.write 3
    POP
    LOAD_LOCAL 0
    CONST 1
    MAP_GET @none
    ATOM error
    CONST 5
    HOST_CALL log.write 3
    RAISE exit
none:
    ATOM none
    RAISE exit
end
";

const NAMES: [&str; 4] = ["clock", "log", "random", "inspect"];

/// A function `name/2` that takes the capability under constant `key`
/// of its first argument and does `body` as many times as its second
/// says. `body` finds the capability in slot 2 and leaves nothing.
fn looping(name: &str, key: u32, body: &str) -> String {
    format!(
        "func {name}/2 export locals 1 stack 4
    LOAD_LOCAL 0
    CONST {key}
    MAP_GET @done
    STORE_LOCAL 2
loop:
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @done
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

/// The programs, and the loops whose charges are measured: each call
/// beside a loop that pushes the same operands and drops them.
fn programs() -> String {
    let line = |constant: u32, call: bool| {
        let end = if call {
            "    HOST_CALL log.write 3\n    POP"
        } else {
            "    POP\n    POP\n    POP"
        };
        format!("    LOAD_LOCAL 2\n    ATOM info\n    CONST {constant}\n{end}")
    };
    [
        String::from(PROGRAMS),
        looping("holds", 0, "    LOAD_LOCAL 2\n    POP"),
        looping(
            "reads",
            0,
            "    LOAD_LOCAL 2\n    HOST_CALL clock.now 1\n    POP",
        ),
        looping(
            "skips",
            2,
            "    LOAD_LOCAL 2\n    INT 128\n    POP\n    POP",
        ),
        looping(
            "draws",
            2,
            "    LOAD_LOCAL 2\n    INT 128\n    HOST_CALL random.bytes 2\n    POP",
        ),
        looping(
            "drops_a_pid",
            6,
            "    LOAD_LOCAL 2\n    SELF\n    POP\n    POP",
        ),
        looping(
            "asks_of_itself",
            6,
            "    LOAD_LOCAL 2\n    SELF\n    HOST_CALL inspect.actor 2\n    POP",
        ),
        looping(
            "asks_of_the_shard",
            6,
            "    LOAD_LOCAL 2\n    HOST_CALL inspect.shard 1\n    POP",
        ),
        looping("drops_nothing", 1, &line(5, false)),
        looping("writes_nothing", 1, &line(5, true)),
        looping("drops_a_line", 1, &line(4, false)),
        looping("writes_a_line", 1, &line(4, true)),
    ]
    .concat()
}

fn resources(names: &[&str]) -> Vec<Resource> {
    names
        .iter()
        .map(|name| {
            let kind = match *name {
                "clock" => Kind::Clock,
                "random" => Kind::Random,
                "inspect" => Kind::Inspect,
                _ => Kind::Log,
            };
            Resource::plain(name, kind)
        })
        .collect()
}

/// A shard with the programs, the resources of [`NAMES`] and a seeded
/// host, and the lines that host is given.
fn shard() -> (Shard, Lines) {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let module = assemble(&programs(), DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    release
        .add(LoadedModule::load(&module, SHARD, &mut atoms).expect("loads"))
        .expect("a new name");
    let mut shard = Shard::new(SHARD, Config::default(), atoms, release);
    let (host, lines) = Seeded::new(1);
    shard
        .resources(resources(&NAMES), Box::new(host))
        .expect("resources");
    (shard, lines)
}

fn start(shard: &mut Shard, function: &str, arguments: &[Term], grants: &[&str]) -> (Id, usize) {
    let module = shard.atoms().lookup("h").expect("module atom");
    let function = shard.atoms().lookup(function).expect("function atom");
    shard
        .start(module, function, arguments, Priority::Normal, false, grants)
        .expect("starts")
}

/// Runs the shard until it rests, with its timeouts, and gives how
/// `actor` ended and what its slices were charged.
fn ended(shard: &mut Shard, actor: Id) -> (Result<Term, (Class, Term)>, u64) {
    shard.trace_slices(true);
    let mut charged = 0;
    let mut end = None;
    loop {
        let progress = shard.run();
        for record in shard.take_records() {
            match record {
                Record::Slice {
                    pid,
                    reductions,
                    beyond,
                } if pid == actor => charged += reductions + beyond,
                Record::Exited { pid, exit, remains } if pid == actor => {
                    let term = |word| remains.arena().export(word, shard.atoms()).expect("a term");
                    end = Some(match exit {
                        Exit::Normal => Ok(Term::atom("normal").expect("an atom")),
                        Exit::Raised {
                            class: Class::Exit,
                            reason,
                        } => Ok(term(reason)),
                        Exit::Raised { class, reason } => Err((class, term(reason))),
                        other => panic!("{other:?}"),
                    });
                }
                _ => {}
            }
        }
        if progress == Progress::More {
            continue;
        }
        shard.check().expect("a sound shard");
        match shard.next_timer() {
            Some(time) => shard.advance(time),
            None => break,
        };
    }
    (end.expect("the actor ends"), charged)
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

#[test]
fn a_capability_is_the_same_for_every_start_and_another_for_every_name() {
    let (mut shard, _) = shard();
    let (first, left_out) = start(&mut shard, "gives", &[], &["clock", "log"]);
    assert_eq!(left_out, 0);
    let (first, _) = ended(&mut shard, first);
    let (second, _) = start(&mut shard, "gives", &[], &["clock"]);
    let (second, _) = ended(&mut shard, second);
    let Ok(Term::Capability(clock)) = first else {
        panic!("{first:?}");
    };
    assert_eq!(second, Ok(Term::Capability(clock)));
    assert_eq!(clock.shard, SHARD);
    // A name is granted once in a start, however often it is named.
    let (twice, left_out) = start(&mut shard, "counts", &[], &["log", "log", "clock"]);
    assert_eq!(left_out, 0);
    assert_eq!(ended(&mut shard, twice).0, Ok(Term::Integer(2)));
}

#[test]
fn a_name_the_deployment_does_not_declare_is_left_out() {
    let (mut shard, _) = shard();
    let (actor, left_out) = start(&mut shard, "counts", &[], &["clock", "bucket", "queue"]);
    assert_eq!(left_out, 2);
    assert_eq!(ended(&mut shard, actor).0, Ok(Term::Integer(1)));
    // And one that is granted nothing has an empty map.
    let (actor, left_out) = start(&mut shard, "counts", &[], &[]);
    assert_eq!(left_out, 0);
    assert_eq!(ended(&mut shard, actor).0, Ok(Term::Integer(0)));
}

#[test]
fn a_start_is_granted_thirty_two_names_at_most() {
    let (mut shard, _) = shard();
    let module = shard.atoms().lookup("h").expect("module atom");
    let function = shard.atoms().lookup("counts").expect("function atom");
    let names = ["clock"; 33];
    assert_eq!(
        shard
            .start(module, function, &[], Priority::Normal, false, &names)
            .err(),
        Some(SpawnError::BadArg)
    );
    assert!(
        shard
            .start(module, function, &[], Priority::Normal, false, &names[..32])
            .is_ok()
    );
}

#[test]
fn a_resource_that_is_taken_away_is_denied_and_good_again_when_it_is_back() {
    let (mut shard, _) = shard();
    let (actor, _) = start(&mut shard, "later", &[], &["clock"]);
    // The deployment has no clock any more.
    let (host, _) = Seeded::new(2);
    shard
        .resources(resources(&["log"]), Box::new(host))
        .expect("resources");
    assert_eq!(
        ended(&mut shard, actor).0,
        Err((Class::Error, atom("denied")))
    );

    // A start is not granted what is not declared.
    let (actor, left_out) = start(&mut shard, "later", &[], &["clock"]);
    assert_eq!(left_out, 1);
    assert_eq!(ended(&mut shard, actor).0, Ok(atom("none")));
    // Gone and back before the call: the capability the actor holds is
    // good.
    let (host, _) = Seeded::new(3);
    shard
        .resources(resources(&NAMES), Box::new(host))
        .expect("resources");
    let (actor, _) = start(&mut shard, "later", &[], &["clock"]);
    let (host, _) = Seeded::new(4);
    shard
        .resources(resources(&["log"]), Box::new(host))
        .expect("resources");
    let (host, _) = Seeded::new(5);
    shard
        .resources(resources(&NAMES), Box::new(host))
        .expect("resources");
    let now = i64::try_from(shard.now()).expect("a time") + 10;
    assert_eq!(ended(&mut shard, actor).0, Ok(Term::Integer(now)));
}

#[test]
fn a_name_of_another_kind_under_the_same_capability_is_denied() {
    let (mut shard, _) = shard();
    let (actor, _) = start(&mut shard, "later", &[], &["clock"]);
    // The deployment now calls its log `clock`.
    let (host, _) = Seeded::new(2);
    shard
        .resources(vec![Resource::plain("clock", Kind::Log)], Box::new(host))
        .expect("resources");
    assert_eq!(
        ended(&mut shard, actor).0,
        Err((Class::Error, atom("denied")))
    );
}

#[test]
fn a_shard_grants_as_many_names_as_it_may_and_leaves_out_the_next() {
    let names: Vec<String> = (0..=MAX_CAPABILITIES).map(|n| format!("r{n:04}")).collect();
    let (mut shard, _) = shard();
    let (host, _) = Seeded::new(2);
    let list = names
        .iter()
        .map(|name| Resource::plain(name, Kind::Log))
        .collect();
    shard.resources(list, Box::new(host)).expect("resources");
    let mut left_out = 0;
    for names in names.chunks(32) {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        left_out += start(&mut shard, "counts", &[], &names).1;
    }
    assert_eq!(left_out, 1, "the one past the most");
    // A name that was granted is granted again, at the limit too.
    assert_eq!(start(&mut shard, "counts", &[], &["r0000"]).1, 0);
    assert_eq!(
        start(
            &mut shard,
            "counts",
            &[],
            &[names[MAX_CAPABILITIES].as_str()]
        )
        .1,
        1
    );
}

#[test]
fn a_list_that_is_none_is_refused_and_the_one_before_stays() {
    let (mut shard, _) = shard();
    let bad = |resource: Resource, shard: &mut Shard| {
        let (host, _) = Seeded::new(9);
        shard.resources(vec![resource], Box::new(host)).err()
    };
    let malformed = Some(ResourceError::Malformed);
    assert_eq!(bad(Resource::plain("", Kind::Log), &mut shard), malformed);
    assert_eq!(
        bad(Resource::plain(&"n".repeat(65), Kind::Log), &mut shard),
        malformed
    );
    let mut rights = Resource::plain("a", Kind::Http);
    rights.rights = 4;
    assert_eq!(bad(rights, &mut shard), malformed);
    let mut keyed = Resource::plain("a", Kind::Clock);
    keyed.keyed = true;
    assert_eq!(bad(keyed, &mut shard), malformed);
    let mut scope = Resource::plain("a", Kind::R2);
    scope.scope = vec![b'k'; 1025];
    assert_eq!(bad(scope, &mut shard), malformed);
    let mut headers = Resource::plain("a", Kind::Http);
    headers.headers = vec![String::from("authorization"); 17];
    assert_eq!(bad(headers, &mut shard), malformed);
    // The scope of a service is a prefix of URLs that ends a directory,
    // in lower case and without a query; a kind without a scope has
    // none.
    for scope in [
        "",
        "https://api.example/v1",
        "http://api.example/",
        "https://API.example/",
        "https://api.example?x=/",
        "https://:443/",
    ] {
        let mut service = Resource::plain("a", Kind::Http);
        service.scope = scope.as_bytes().to_vec();
        assert_eq!(bad(service, &mut shard), malformed, "{scope}");
    }
    let mut rights = Resource::plain("a", Kind::Inspect);
    rights.rights = 1;
    assert_eq!(bad(rights, &mut shard), malformed);
    for kind in [
        Kind::Clock,
        Kind::Random,
        Kind::Log,
        Kind::D1,
        Kind::Inspect,
    ] {
        let mut scoped = Resource::plain("a", kind);
        scoped.scope = b"k".to_vec();
        assert_eq!(bad(scoped, &mut shard), malformed);
    }
    let (host, _) = Seeded::new(9);
    let twice = vec![
        Resource::plain("a", Kind::Log),
        Resource::plain("a", Kind::Clock),
    ];
    assert_eq!(shard.resources(twice, Box::new(host)).err(), malformed);
    // A name of 64 bytes, and a keyed service, are a list.
    let mut service = Resource::plain(&"n".repeat(64), Kind::Http);
    service.keyed = true;
    service.rights = 3;
    service.scope = b"https://api.example/v1/".to_vec();
    let (host, _) = Seeded::new(9);
    let mut fresh = self::shard().0;
    assert!(fresh.resources(vec![service], Box::new(host)).is_ok());
    // The shard has the list it had.
    let (actor, left_out) = start(&mut shard, "later", &[], &["clock"]);
    assert_eq!(left_out, 0);
    assert!(ended(&mut shard, actor).0.is_ok());
}

#[test]
fn the_host_is_given_the_lines_as_they_are_written() {
    let (mut shard, lines) = shard();
    let (actor, _) = start(&mut shard, "writes", &[], &["log"]);
    assert_eq!(ended(&mut shard, actor).0, Ok(atom("ok")));
    assert_eq!(
        *lines.borrow(),
        [
            (Level::Warn, String::from("a line")),
            (Level::Error, String::new())
        ]
    );
}

fn load(source: &str) -> Result<LoadedModule, LoadError> {
    let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    LoadedModule::load(&module, SHARD, &mut AtomTable::default())
}

#[test]
fn a_module_names_only_what_the_host_has_with_the_arguments_it_takes() {
    let calling = |name: &str, count: usize| {
        let loads = "    LOAD_LOCAL 0\n".repeat(count);
        format!(
            "module m abi 1\nfunc f/1 export locals 0 stack 5\n{loads}    HOST_CALL {name} {count}\n    RETURN\nend\n"
        )
    };
    assert!(load(&calling("clock.now", 1)).is_ok());
    assert!(load(&calling("random.bytes", 2)).is_ok());
    assert!(load(&calling("log.write", 3)).is_ok());
    let unknown = Some(LoadError::UnknownHostCall);
    // Another number of arguments than the function takes.
    assert_eq!(load(&calling("clock.now", 2)).err(), unknown);
    assert_eq!(load(&calling("log.write", 2)).err(), unknown);
    assert!(load(&calling("http.fetch", 3)).is_ok());
    assert!(load(&calling("r2.put", 4)).is_ok());
    assert!(load(&calling("d1.query", 4)).is_ok());
    assert!(load(&calling("sandbox.exec", 4)).is_ok());
    assert!(load(&calling("sandbox.read", 4)).is_ok());
    assert!(load(&calling("sandbox.write", 5)).is_ok());
    assert!(load(&calling("container.request", 4)).is_ok());
    assert_eq!(load(&calling("container.request", 3)).err(), unknown);
    assert_eq!(load(&calling("sandbox.write", 4)).err(), unknown);
    assert_eq!(load(&calling("r2.put", 3)).err(), unknown);
    // A function no host has.
    assert_eq!(load(&calling("clock.set", 1)).err(), unknown);
    assert_eq!(load(&calling("sandbox.exec", 3)).err(), unknown);
    // Declared and never called is held the same.
    assert_eq!(load("module m abi 1\nhost container.exec\n").err(), unknown);
    assert!(load("module m abi 1\nhost clock.now\n").is_ok());
}

#[test]
fn a_module_of_another_host_abi_is_refused() {
    assert_eq!(
        load("module m abi 2\n").err(),
        Some(LoadError::UnsupportedAbi)
    );
    assert_eq!(
        load("module m abi 0\n").err(),
        Some(LoadError::UnsupportedAbi)
    );
}

/// What `function` is charged for `count` rounds of its loop.
fn cost(function: &str, count: i64) -> u64 {
    let (mut shard, _) = shard();
    let (actor, _) = start(&mut shard, function, &[Term::Integer(count)], &NAMES);
    let (end, charged) = ended(&mut shard, actor);
    assert_eq!(end, Ok(atom("normal")), "{function}");
    charged
}

/// What one more round of the loop of `function` is charged.
fn each(function: &str) -> u64 {
    let (few, many) = (cost(function, 100), cost(function, 300));
    assert_eq!((many - few) % 200, 0, "{function} is not linear");
    (many - few) / 200
}

/// The same of its first round: of a loop that fills the actor's memory,
/// before a collection is charged with it.
fn first(function: &str) -> u64 {
    cost(function, 1) - cost(function, 0)
}

#[test]
fn a_host_call_costs_four_and_one_for_every_sixty_four_bytes() {
    // `HOST_CALL` between the two instructions of `holds`: itself, and 4
    // for the call (specification §9.3).
    assert_eq!(each("reads"), each("holds") + 1 + 4);
    // In place of a `POP`: the 4, and 2 for 128 bytes drawn.
    assert_eq!(first("draws"), first("skips") + 4 + 2);
    // In place of two `POP`s: one instruction less, and the 4.
    assert_eq!(each("writes_nothing") + 1, each("drops_nothing") + 4);
    // And one for the 64 bytes of a line.
    assert_eq!(each("writes_a_line") + 1, each("drops_a_line") + 4 + 1);
    // A call of introspection is charged as one that is immediate
    // (contract 10 §4.4), though its shard answers it: in the place of a
    // `POP`, and between the two instructions of `holds`.
    assert_eq!(first("asks_of_itself"), first("drops_a_pid") + 4);
    assert_eq!(first("asks_of_the_shard"), first("holds") + 1 + 4);
}

#[test]
fn an_actor_that_asks_its_shard_has_one_slice_as_any_other() {
    // Each question ends a run of the actor, which goes on with what is
    // left of its slice: it has no more between two slices of another
    // than one that asks nothing.
    let (mut shard, _) = shard();
    let rounds = [Term::Integer(2_000)];
    let (asker, _) = start(&mut shard, "asks_of_the_shard", &rounds, &NAMES);
    let (other, _) = start(&mut shard, "holds", &rounds, &NAMES);
    shard.trace_slices(true);
    let mut slices: Vec<(Id, u64)> = Vec::new();
    while shard.run() == Progress::More {
        shard.check().expect("a sound shard");
    }
    for record in shard.take_records() {
        if let Record::Slice {
            pid, reductions, ..
        } = record
        {
            match slices.last_mut() {
                Some((last, sum)) if *last == pid => *sum += reductions,
                _ => slices.push((pid, reductions)),
            }
        }
    }
    let slice = Config::default().actor_slice;
    let turns = |pid: Id| slices.iter().filter(|(of, _)| *of == pid).count();
    assert!(turns(asker) > 3 && turns(other) > 3);
    // But for the last, when it is alone.
    slices.pop();
    let turns = |pid: Id| slices.iter().filter(move |(of, _)| *of == pid);
    assert!(turns(asker).all(|(_, sum)| *sum <= slice), "{slices:?}");
    assert_eq!(shard.actors(), 0);
}

#[test]
fn a_pid_of_another_shard_is_no_actor_to_ask_about() {
    let (mut shard, _) = shard();
    let far = Term::Pid(Id::new(SHARD + 1, 1).expect("a serial"));
    let (actor, _) = start(&mut shard, "looks", &[far], &NAMES);
    assert_eq!(
        ended(&mut shard, actor).0,
        Err((Class::Error, atom("badarg")))
    );
    // One of this shard that never was is `undefined`.
    let none = Term::Pid(Id::new(SHARD, 999).expect("a serial"));
    let (actor, _) = start(&mut shard, "looks", &[none], &NAMES);
    assert_eq!(ended(&mut shard, actor).0, Ok(atom("undefined")));
    assert_eq!(
        shard.inspect(Id::new(SHARD, 999).expect("a serial").serial),
        None
    );
}

/// A module whose `f/1` writes a text of `bytes` bytes through the
/// capability of `log`, or of `clock` when `through` says so, at a level
/// that is `level`.
fn writing(bytes: usize, through: &str, level: &str) -> String {
    let text = vec!["120"; bytes].join(",");
    let key: Vec<String> = through.bytes().map(|byte| byte.to_string()).collect();
    format!(
        "module x abi 1
const <<{}>>
const <<{text}>>
func f/1 export locals 0 stack 3
    LOAD_LOCAL 0
    CONST 0
    MAP_GET @none
    {level}
    CONST 1
    HOST_CALL log.write 3
    RAISE exit
none:
    ATOM none
    RAISE exit
end
",
        key.join(",")
    )
}

/// How `x:f` of `source` ends, started with every resource granted.
fn runs(source: &str) -> Result<Term, (Class, Term)> {
    let (mut shard, _) = shard();
    let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
    shard.add_module(&module).expect("loads");
    let module = shard.atoms().lookup("x").expect("module atom");
    let function = shard.atoms().lookup("f").expect("function atom");
    let (actor, _) = shard
        .start(module, function, &[], Priority::Normal, false, &NAMES)
        .expect("starts");
    ended(&mut shard, actor).0
}

#[test]
fn a_line_is_of_four_thousand_and_ninety_six_bytes_at_most() {
    assert_eq!(runs(&writing(4096, "log", "ATOM info")), Ok(atom("ok")));
    assert_eq!(
        runs(&writing(4097, "log", "ATOM info")),
        Err((Class::Error, atom("badarg")))
    );
}

#[test]
fn a_line_that_is_none_is_badarg_before_its_capability_is_looked_at() {
    // Through the clock's capability: `denied`, when the line is one.
    assert_eq!(
        runs(&writing(6, "clock", "ATOM info")),
        Err((Class::Error, atom("denied")))
    );
    assert_eq!(
        runs(&writing(6, "clock", "ATOM loud")),
        Err((Class::Error, atom("badarg")))
    );
    assert_eq!(
        runs(&writing(4097, "clock", "ATOM info")),
        Err((Class::Error, atom("badarg")))
    );
}

#[test]
fn a_capability_of_another_shard_is_denied() {
    // The same serial as this shard's capability of `clock`, under the
    // number of another shard: `later` finds it under the name.
    let (mut shard, _) = shard();
    let (actor, _) = start(&mut shard, "gives", &[], &["clock"]);
    let Ok(Term::Capability(clock)) = ended(&mut shard, actor).0 else {
        panic!("no capability");
    };
    let other = Id::new(SHARD + 1, clock.serial.get()).expect("a serial");
    let granted = |capability: Id| {
        let key = Term::binary(b"clock".to_vec()).expect("a binary");
        Term::map(vec![(key, Term::Capability(capability))]).expect("a map")
    };
    let mut ends = |capability: Id| {
        let module = shard.atoms().lookup("h").expect("module atom");
        let function = shard.atoms().lookup("later").expect("function atom");
        let actor = shard
            .spawn(module, function, &[granted(capability)], Priority::Normal)
            .expect("spawns");
        ended(&mut shard, actor).0
    };
    assert!(matches!(ends(clock), Ok(Term::Integer(_))));
    assert_eq!(ends(other), Err((Class::Error, atom("denied"))));
}
