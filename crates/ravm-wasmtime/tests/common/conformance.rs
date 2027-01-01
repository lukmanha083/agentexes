//! The conformance suites as a host of the boundary runs them: the
//! semantic suite of `ravm-core` and the suite of the standard library,
//! each case an actor that a host spawns in a shard of its own, and how
//! it ended as `ravm_take` says it (contract 07 §3.6).
//!
//! The tests of those crates run the cases on a shard they hold. Here a
//! case is run by what the boundary has, so that it can be run by the
//! runtime without Wasm, by the module in Wasmtime and by a Durable
//! Object, and the three held against each other: every answer of every
//! call is in the sequence of a run ([`Run::sequence`]), and on a tape
//! for a host elsewhere (`examples/transcript.rs`, `conformance`).

use std::fmt::Write as _;

use ravm_core::host::{Kind, Resource};
use ravm_core::store::MemoryStore;
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::rtf::{Context, DecodeOptions, decode_document};
use ravm_format::term::Term;
use ravm_wasmtime::Error;

use super::{News, Side, across, news, opening, resourcing, spawning, starting};

/// The module that runs the cases which return: for each a function
/// that calls it and ends with `{run_case_returned, Value}`, because a
/// shard does not keep what an actor returns.
const RUNNER: &str = "run_case";

/// The atom that marks what a case returned. No case may name it.
const RETURNED: &str = "run_case_returned";

/// Words a process of the semantic suite may hold (parameter 4 of
/// contract 07 §3.2), as in `ravm-core`'s `tests/semantic.rs`.
const SEMANTIC_WORDS: u64 = 1 << 12;

/// The semantic suite of `ravm-core`. The cases of `actors` are actors
/// by themselves; those of the other files are called by the runner.
const SEMANTIC: &[(&str, &str)] = &[
    (
        "helper",
        include_str!("../../../ravm-core/tests/suite/helper.rasm"),
    ),
    (
        "arith",
        include_str!("../../../ravm-core/tests/suite/arith.rasm"),
    ),
    (
        "compare",
        include_str!("../../../ravm-core/tests/suite/compare.rasm"),
    ),
    (
        "data",
        include_str!("../../../ravm-core/tests/suite/data.rasm"),
    ),
    (
        "mapping",
        include_str!("../../../ravm-core/tests/suite/mapping.rasm"),
    ),
    (
        "binaries",
        include_str!("../../../ravm-core/tests/suite/binaries.rasm"),
    ),
    (
        "types",
        include_str!("../../../ravm-core/tests/suite/types.rasm"),
    ),
    (
        "control",
        include_str!("../../../ravm-core/tests/suite/control.rasm"),
    ),
    (
        "actors",
        include_str!("../../../ravm-core/tests/suite/actors.rasm"),
    ),
];

/// The cases of the host calls (contract 09), which are actors too. One
/// of arity 1 is started with the resources of [`RESOURCES`] granted,
/// and a name no deployment declares.
const HOSTS: &[(&str, &str)] = &[(
    "hosts",
    include_str!("../../../ravm-core/tests/suite/hosts.rasm"),
)];

/// What a shard of those cases is given, as in `ravm-core`'s
/// `tests/semantic.rs`: the name, the kind, the rights and the scope.
const RESOURCES: [(&str, Kind, u8, &str); 9] = [
    ("clock", Kind::Clock, 0, ""),
    ("random", Kind::Random, 0, ""),
    ("log", Kind::Log, 0, ""),
    ("bucket", Kind::R2, 3, "k"),
    ("base", Kind::D1, 2, ""),
    ("web", Kind::Http, 3, "https://api.example/v1/"),
    ("box", Kind::Sandbox, 3, "t-"),
    ("tank", Kind::Container, 3, "t-"),
    ("inspect", Kind::Inspect, 0, ""),
];

/// What a case of arity 1 is started with: the resources, and a name
/// that is left out.
const GRANTS: [&str; 10] = [
    "clock", "random", "log", "bucket", "base", "web", "box", "tank", "inspect", "absent",
];

/// The suite of the standard library, which the runtime holds itself.
const LIBRARY: &[(&str, &str)] = &[
    (
        "lists",
        include_str!("../../../ravm-std/tests/suite/lists.rasm"),
    ),
    (
        "maps",
        include_str!("../../../ravm-std/tests/suite/maps.rasm"),
    ),
    (
        "binary",
        include_str!("../../../ravm-std/tests/suite/binary.rasm"),
    ),
    (
        "large",
        include_str!("../../../ravm-std/tests/suite/large.rasm"),
    ),
    (
        "call",
        include_str!("../../../ravm-std/tests/suite/call.rasm"),
    ),
    (
        "server",
        include_str!("../../../ravm-std/tests/suite/server.rasm"),
    ),
    (
        "supervisor",
        include_str!("../../../ravm-std/tests/suite/supervisor.rasm"),
    ),
    (
        "task",
        include_str!("../../../ravm-std/tests/suite/task.rasm"),
    ),
    (
        "timer",
        include_str!("../../../ravm-std/tests/suite/timer.rasm"),
    ),
];

/// The cases of the library's actors with a capability, which are
/// started as those of [`HOSTS`] are.
const CAPABILITIES: &[(&str, &str)] = &[(
    "capabilities",
    include_str!("../../../ravm-std/tests/suite/capabilities.rasm"),
)];

/// How an actor ended, as a record of `ravm_take` has it.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    /// `how` of contract 07 §3.6.
    pub how: u8,
    pub reason: Option<Term>,
}

/// A case: a function of arity 0, and what its line says it does.
pub struct Case {
    /// The file of the suite and the function, `FILE:FUNCTION`.
    pub name: String,
    /// What a host spawns to run it.
    pub module: String,
    pub function: String,
    /// Whether it is started with the resources of its suite granted
    /// (`ravm_start`), and takes the map of them.
    pub granted: bool,
    pub expected: Ended,
}

/// A suite: what a shard of each of its cases is given.
pub struct Suite {
    pub name: &'static str,
    /// The module files, in the order they are loaded.
    pub modules: Vec<Vec<u8>>,
    /// The parameters of the opening.
    pub config: Vec<(u8, u64)>,
    /// The input of `ravm_resources`, if the shard is given any.
    pub resources: Option<Vec<u8>>,
    pub cases: Vec<Case>,
}

/// A term in the notation of RASM constants.
fn term(text: &str) -> Term {
    let source = format!("module t abi 1\nconst {text}\n");
    let module = assemble(&source, DEFAULT_MAX_MODULE_BYTES)
        .unwrap_or_else(|error| panic!("{text}: {error}"));
    module.parts().constants[0].clone()
}

/// What the comment on a `func` line asks for (the READMEs of the
/// suites), as the end of the actor that runs the case.
fn expectation(comment: &str) -> Ended {
    let ended = |how, reason: &str| Ended {
        how,
        reason: Some(term(reason.trim())),
    };
    if let Some(text) = comment.strip_prefix("= ") {
        let returned = Term::tuple(vec![term(RETURNED), term(text.trim())]).expect("a pair");
        return Ended {
            how: 2,
            reason: Some(returned),
        };
    }
    let raised = comment
        .strip_prefix("! ")
        .unwrap_or_else(|| panic!("not an expectation: {comment}"))
        .trim();
    match raised {
        "heap_limit" => {
            return Ended {
                how: 4,
                reason: None,
            };
        }
        "mailbox_full" => {
            return Ended {
                how: 6,
                reason: None,
            };
        }
        _ => {}
    }
    if let Some(reason) = raised.strip_prefix("signal ") {
        return ended(8, reason);
    }
    let (class, reason) = raised.split_once(' ').expect("a class and a reason");
    let how = match class {
        "error" => 1,
        "exit" => 2,
        "throw" => 3,
        other => panic!("not a class: {other}"),
    };
    ended(how, reason)
}

/// The name of the module a source declares.
fn module_name(source: &str) -> &str {
    source
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("module "))
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a module line")
}

/// Every exported function of arity 0 of `source`, with the comment of
/// its line, and whether it is one of arity 1 instead: those are taken
/// with `granted`, as the cases that are started with a map of
/// capabilities. The cases of arity 1 of the actors, which take the Pid
/// of an actor of another shard, are left out: no call of the boundary
/// gives an actor one.
fn functions(source: &str, granted: bool) -> Vec<(&str, &str, bool)> {
    let mut all = Vec::new();
    for line in source.lines() {
        let Some(rest) = line.trim_start().strip_prefix("func ") else {
            continue;
        };
        let (head, comment) = match rest.split_once(';') {
            Some((head, comment)) => (head, Some(comment.trim())),
            None => (rest, None),
        };
        let mut words = head.split_whitespace();
        let (name, arity) = words
            .next()
            .and_then(|word| word.split_once('/'))
            .expect("name/arity");
        // One of arity 1 that does not say what it does is what a
        // case spawns, and no case.
        let takes = arity == "1"
            && granted
            && comment.is_some_and(|comment| comment.starts_with(['=', '!']));
        if !(arity == "0" || takes) || words.next() != Some("export") {
            continue;
        }
        all.push((
            name,
            comment.unwrap_or_else(|| panic!("{name} does not say what it does")),
            takes,
        ));
    }
    all
}

/// A suite of `sources`. A case of a file in `actors` is spawned as it
/// is, and ends by itself; any other is called by the runner, so that
/// what it returns is seen.
fn suite(
    name: &'static str,
    sources: &[(&str, &str)],
    actors: &[&str],
    config: Vec<(u8, u64)>,
    resources: Option<Vec<u8>>,
) -> Suite {
    let mut modules = Vec::new();
    let mut cases = Vec::new();
    let mut run = format!("module {RUNNER} abi 1\n");
    for (file, source) in sources {
        assert!(!source.contains(RETURNED), "{RETURNED} is the runner's");
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).unwrap_or_else(|error| {
            panic!("{file}.rasm:{}: {error} ({:?})", error.line, error.kind)
        });
        modules.push(module.as_bytes().to_vec());
        let of = module_name(source);
        for (function, comment, granted) in functions(source, resources.is_some()) {
            let expected = expectation(comment);
            let name = format!("{file}:{function}");
            if actors.contains(file) {
                cases.push(Case {
                    name,
                    module: of.to_string(),
                    function: function.to_string(),
                    granted,
                    expected,
                });
                continue;
            }
            let runner = format!("{of}__{function}");
            writeln!(
                run,
                "func {runner}/0 export locals 0 stack 2\n    ATOM {RETURNED}\n    CALL_EXT {of}:{function}/0\n    MAKE_TUPLE 2\n    RAISE exit\nend"
            )
            .expect("a string takes what is written");
            cases.push(Case {
                name,
                module: RUNNER.to_string(),
                function: runner,
                granted: false,
                expected,
            });
        }
    }
    let runner = assemble(&run, DEFAULT_MAX_MODULE_BYTES).expect("the runner assembles");
    modules.push(runner.as_bytes().to_vec());
    Suite {
        name,
        modules,
        config,
        resources,
        cases,
    }
}

/// The suites, with every case of them.
pub fn suites() -> Vec<Suite> {
    let resources = || {
        Some(resourcing(&RESOURCES.map(|(name, kind, rights, scope)| {
            Resource {
                rights,
                scope: scope.as_bytes().to_vec(),
                ..Resource::plain(name, kind)
            }
        })))
    };
    vec![
        suite(
            "semantic",
            SEMANTIC,
            &["actors"],
            vec![(4, SEMANTIC_WORDS)],
            None,
        ),
        suite("library", LIBRARY, &[], Vec::new(), None),
        suite(
            "hosts",
            HOSTS,
            &["hosts"],
            vec![(4, SEMANTIC_WORDS)],
            resources(),
        ),
        suite(
            "capabilities",
            CAPABILITIES,
            &["capabilities"],
            Vec::new(),
            resources(),
        ),
    ]
}

/// The cases across shards (`tests/suite/README.md`).
const ACROSS: &[(&str, &str)] = &[
    ("across", include_str!("../suite/across.rasm")),
    ("library", include_str!("../suite/library.rasm")),
];

/// A module the cases of the library call: the tree of `ravm-std`'s own
/// tests of a supervisor whose child is of another shard.
const TREE: &str = include_str!("../../../ravm-std/tests/common/far.rasm");

/// A case across two shards.
pub struct Paired {
    /// The file of the suite and the function, `FILE:FUNCTION`.
    pub name: String,
    /// The case, which is also the stand-in of the module `t` that a
    /// host spawns, and the module and function of its partner.
    pub function: String,
    pub partner: (String, String),
    /// Whether the partner's shard loses its memory.
    pub lost: bool,
    pub expected: Ended,
}

/// The suite of the cases across shards: what each of the two shards of
/// a case is given, and the cases.
pub struct Across {
    pub modules: Vec<Vec<u8>>,
    pub cases: Vec<Paired>,
}

/// The cases across shards, with the module of their stand-ins: for
/// each a function of `t` that waits for the Pid of the partner and is
/// then the case.
pub fn across() -> Across {
    let mut modules = Vec::new();
    let mut cases = Vec::new();
    let mut stand_ins = String::from("module t abi 1\n");
    for (file, source) in ACROSS {
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).unwrap_or_else(|error| {
            panic!("{file}.rasm:{}: {error} ({:?})", error.line, error.kind)
        });
        modules.push(module.as_bytes().to_vec());
        let of = module_name(source);
        for line in source.lines() {
            let Some((head, comment)) = line
                .strip_prefix("func ")
                .and_then(|rest| rest.split_once(';'))
            else {
                continue;
            };
            let mut words = head.split_whitespace();
            let Some((function, "1")) = words.next().and_then(|word| word.split_once('/')) else {
                continue;
            };
            if words.next() != Some("export") {
                continue;
            }
            let comment = comment.trim();
            let (word, comment) = match comment.split_once(' ') {
                Some((word @ ("gone" | "lost"), rest)) => (word, rest),
                _ => ("", comment),
            };
            let own = format!("{function}__partner");
            let partner = if word == "gone" {
                String::from("gone")
            } else if source.contains(&format!("func {own}/0 export")) {
                own
            } else {
                String::from("partner")
            };
            writeln!(
                stand_ins,
                "func {function}/0 export locals 0 stack 1\n    ATOM infinity\n    RECEIVE @none\n    TAIL_CALL_EXT {of}:{function}/1\nnone:\n    NIL\n    RETURN\nend"
            )
            .expect("a string takes what is written");
            cases.push(Paired {
                name: format!("{file}:{function}"),
                function: function.to_string(),
                partner: (of.to_string(), partner),
                lost: word == "lost",
                expected: expectation(comment.trim()),
            });
        }
    }
    for source in [TREE, &stand_ins] {
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
        modules.push(module.as_bytes().to_vec());
    }
    Across { modules, cases }
}

/// Runs `case` across two shards through `side` ([`across::pair`]).
pub fn run_across(side: Side<'_>, suite: &Across, case: &Paired) -> Run {
    let (module, partner) = &case.partner;
    let (net, ended) = across::pair(
        side,
        &suite.modules,
        (module, partner),
        &case.function,
        case.lost,
    );
    let options = DecodeOptions::new(Context::Storage, usize::MAX);
    let ended = ended.map(|(how, reason)| Ended {
        how,
        reason: reason
            .map(|document| decode_document(&document, &options).expect("a reason is a document")),
    });
    Run {
        ended,
        sequence: net.sequence(),
    }
}

/// What a run of a case came to.
#[derive(Debug, PartialEq)]
pub struct Run {
    /// How the actor of the case ended, if it did.
    pub ended: Option<Ended>,
    /// Every result and every output of the calls, in order: what two
    /// hosts that agree have the same of.
    pub sequence: Vec<u8>,
}

/// Rounds of running and of time that a case is given, at most.
const ROUNDS: usize = 100_000;

/// Runs `case` of `suite` through `side`, in a shard of its own over a
/// new store in memory: the modules are loaded, the shard opened and
/// the actor spawned, and the shard runs until nothing is runnable and
/// no timeout is left, with the time told whenever nothing else can
/// happen.
pub fn run(side: Side<'_>, suite: &Suite, case: &Case) -> Run {
    let mut sequence = Vec::new();
    let mut instance = side.instance(Box::new(MemoryStore::new()));
    let bytes = |sequence: &mut Vec<u8>, result: Result<Vec<u8>, Error>| -> Vec<u8> {
        let output = result.unwrap_or_else(|error| panic!("{}: {error}", case.name));
        sequence.extend_from_slice(&(output.len() as u64).to_le_bytes());
        sequence.extend_from_slice(&output);
        output
    };
    for module in &suite.modules {
        let loaded = instance.load(module);
        bytes(&mut sequence, loaded);
    }
    if let Some(resources) = &suite.resources {
        let given = instance.resources(resources);
        bytes(&mut sequence, given);
    }
    let opened = instance.open(&opening(1, 0, &suite.config));
    bytes(&mut sequence, opened);
    let spawned = if case.granted {
        instance.start(&starting(&case.module, &case.function, &[], false, &GRANTS))
    } else {
        instance.spawn(&spawning(&case.module, &case.function, &[]))
    };
    let serial = bytes(&mut sequence, spawned);
    // A start says after the serial how many names it left out.
    assert_eq!(
        serial[8..],
        [1][..usize::from(case.granted)],
        "{}",
        case.name
    );
    let root = u64::from_le_bytes(serial[..8].try_into().expect("a serial"));
    let mut ended = None;
    for _ in 0..ROUNDS {
        let ran = instance
            .run()
            .unwrap_or_else(|error| panic!("{}: {error}", case.name));
        sequence.extend_from_slice(&ran.to_le_bytes());
        let taken = instance.take();
        for record in news(&bytes(&mut sequence, taken)) {
            if let News::Ended {
                serial,
                how,
                reason,
            } = record
                && serial == root
            {
                let options = DecodeOptions::new(Context::Storage, usize::MAX);
                let reason = reason.map(|document| {
                    decode_document(&document, &options).expect("a reason is a document")
                });
                ended = Some(Ended { how, reason });
            }
        }
        if ran != 0 {
            continue;
        }
        let Some(time) = instance.next_timer().expect("is answered") else {
            return Run { ended, sequence };
        };
        sequence.extend_from_slice(&time.to_le_bytes());
        let advanced = instance.advance(time).expect("advances");
        sequence.extend_from_slice(&advanced.to_le_bytes());
    }
    panic!("{} does not come to rest", case.name);
}
