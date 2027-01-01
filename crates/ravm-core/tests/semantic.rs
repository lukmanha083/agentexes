//! Runs the semantic suite of `tests/suite/` (see its README): RASM
//! programs with the result each must give.

mod common;

use std::collections::BTreeSet;
use std::sync::OnceLock;

use common::vm::*;
use proptest::collection::vec;
use proptest::prelude::*;
use ravm_core::budget::Budget;
use ravm_core::host::{Kind, Resource, Seeded};
use ravm_core::interp::{Class, Outcome};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_format::instr::{Instr, Opcode};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};
use ravm_format::wire::Reader;

/// Words a process of the suite may hold.
const LIMIT: usize = 1 << 12;

/// The files of the suite. They are part of the test binary, because the
/// Wasm run has no file system.
const SOURCES: &[(&str, &str)] = &[
    ("helper", include_str!("suite/helper.rasm")),
    ("arith", include_str!("suite/arith.rasm")),
    ("compare", include_str!("suite/compare.rasm")),
    ("data", include_str!("suite/data.rasm")),
    ("mapping", include_str!("suite/mapping.rasm")),
    ("binaries", include_str!("suite/binaries.rasm")),
    ("types", include_str!("suite/types.rasm")),
    ("control", include_str!("suite/control.rasm")),
    ("actors", include_str!("suite/actors.rasm")),
    ("hosts", include_str!("suite/hosts.rasm")),
];

/// The module whose cases are actors: they run in a shard.
const ACTORS: &str = "actors";
/// The module of the host calls (contract 09), whose cases are actors
/// too. One of arity 1 is started with the resources of [`RESOURCES`]
/// granted.
const HOSTS: &str = "hosts";
/// What the cases of [`HOSTS`] are granted, and a name no deployment
/// declares.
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

struct Case {
    module: &'static str,
    /// Whether the case takes an argument: of [`ACTORS`] the Pid of an
    /// actor of another shard, of [`HOSTS`] the map of its capabilities.
    far: bool,
    function: String,
    expected: Res,
}

/// A term in the notation of RASM constants.
fn term(text: &str) -> Term {
    let source = format!("module t abi 1\nconst {text}\n");
    let module = assemble(&source, DEFAULT_MAX_MODULE_BYTES)
        .unwrap_or_else(|error| panic!("{text}: {error}"));
    module.parts().constants[0].clone()
}

/// What the comment on a `func` line asks for.
fn expectation(comment: &str) -> Res {
    if let Some(text) = comment.strip_prefix("= ") {
        return Res::Value(term(text.trim()));
    }
    let raised = comment
        .strip_prefix("! ")
        .unwrap_or_else(|| panic!("not an expectation: {comment}"))
        .trim();
    if raised == "heap_limit" {
        return Res::HeapLimit;
    }
    for ended in ["mailbox_full", "outbox_full"] {
        if raised == ended {
            return Res::Ended(ended);
        }
    }
    if let Some(reason) = raised.strip_prefix("signal ") {
        return Res::Signal(term(reason.trim()));
    }
    let (class, reason) = raised.split_once(' ').expect("a class and a reason");
    let class = match class {
        "error" => Class::Error,
        "exit" => Class::Exit,
        "throw" => Class::Throw,
        other => panic!("not a class: {other}"),
    };
    Res::Raised(class, term(reason.trim()))
}

/// Every exported function of arity 0, with what its line says it does.
fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (module, source) in SOURCES {
        for line in source.lines() {
            // The assembler allows blanks before the keyword.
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
            // An actor of arity 1 that says what it does is a case that
            // is given the Pid of an actor of another shard.
            let far = arity == "1"
                && [ACTORS, HOSTS].contains(module)
                && comment.is_some_and(|comment| comment.starts_with(['=', '!']));
            if !(arity == "0" || far) || words.next() != Some("export") {
                continue;
            }
            let comment =
                comment.unwrap_or_else(|| panic!("{module}:{name} does not say what it does"));
            cases.push(Case {
                module,
                far,
                function: name.to_string(),
                expected: expectation(comment),
            });
        }
    }
    cases
}

/// The suite, assembled and loaded once.
fn suite() -> &'static (Vm, Vec<Case>) {
    static SUITE: OnceLock<(Vm, Vec<Case>)> = OnceLock::new();
    SUITE.get_or_init(|| {
        let sources: Vec<&str> = SOURCES.iter().map(|(_, source)| *source).collect();
        (vm(&sources), cases())
    })
}

/// How the actor that runs `function` of the actors' module ends, in a
/// shard of its own with slices of `actor_slice` reductions. With
/// `collect`, every actor is asked to collect before every shard slice.
fn actor(
    vm: &Vm,
    module: &'static str,
    function: &str,
    far: bool,
    actor_slice: u64,
    collect: bool,
) -> Res {
    let config = Config {
        actor_slice,
        // One actor slice in a shard slice, so that what is asked between
        // shard slices is asked between actor slices.
        shard_slice: actor_slice,
        actor_words: LIMIT,
        ..Config::default()
    };
    let mut shard = Shard::new(SHARD, config, vm.atoms.clone(), vm.release.clone());
    let hosts = module == HOSTS;
    let module = shard.atoms().lookup(module).expect("module atom");
    let name = shard.atoms().lookup(function).expect("function atom");
    let root = if hosts {
        let resources = RESOURCES
            .iter()
            .map(|(name, kind, rights, scope)| Resource {
                rights: *rights,
                scope: scope.as_bytes().to_vec(),
                ..Resource::plain(name, *kind)
            })
            .collect();
        let (host, _) = Seeded::new(7);
        shard
            .resources(resources, Box::new(host))
            .expect("resources");
        if far {
            let (root, left_out) = shard
                .start(
                    module,
                    name,
                    &[],
                    Priority::Normal,
                    false,
                    &[
                        "clock", "random", "log", "bucket", "base", "web", "box", "tank",
                        "inspect", "absent",
                    ],
                )
                .expect("starts");
            assert_eq!(left_out, 1, "{function}");
            root
        } else {
            shard
                .spawn(module, name, &[], Priority::Normal)
                .expect("spawns")
        }
    } else {
        // An actor of another shard, which no host carries anything to.
        let far: Vec<Term> = far
            .then(|| Term::Pid(Id::new(SHARD + 1, 1).expect("a serial")))
            .into_iter()
            .collect();
        shard
            .spawn(module, name, &far, Priority::Normal)
            .expect("spawns")
    };
    let mut records = Vec::new();
    // Until nothing is runnable and no timeout is left.
    loop {
        if collect {
            // A case has few actors, and they have the first serials.
            for serial in 1..=8 {
                shard.request_collection(Id::new(SHARD, serial).expect("a serial"));
            }
        }
        let progress = shard.run();
        records.extend(shard.take_records());
        if progress == Progress::More {
            continue;
        }
        // Whenever it comes to rest; the simulation checks every slice.
        if let Err(what) = shard.check() {
            panic!("{function}: {what}");
        }
        match shard.next_timer() {
            Some(time) => shard.advance(time),
            None => break,
        };
    }
    let ended = records.iter().find_map(|record| match record {
        Record::Exited { pid, exit, remains } if *pid == root => Some((exit, remains)),
        _ => None,
    });
    let Some((exit, remains)) = ended else {
        panic!("{function} does not end");
    };
    match exit {
        Exit::Raised { class, reason } => Res::Raised(
            *class,
            remains
                .arena()
                .export(*reason, shard.atoms())
                .expect("a term"),
        ),
        Exit::Signal(reason) => Res::Signal(reason.term().expect("a term")),
        Exit::HeapLimit => Res::HeapLimit,
        Exit::Normal => Res::Ended("normal"),
        Exit::TurnLimit => Res::Ended("turn_limit"),
        Exit::MailboxFull => Res::Ended("mailbox_full"),
        Exit::OutboxFull => Res::Ended("outbox_full"),
        Exit::SystemLimit => Res::Ended("system_limit"),
        Exit::NameConflict => Res::Ended("name_conflict"),
        Exit::Unsupported(opcode) => Res::Unsupported(*opcode),
        Exit::Fault(what) => Res::Fault(what),
    }
}

#[test]
fn every_case_does_what_its_line_says() {
    let (vm, cases) = suite();
    assert!(cases.len() >= 210, "{} cases", cases.len());
    for case in cases {
        if [ACTORS, HOSTS].contains(&case.module) {
            // An actor of its own shard: in whole slices, cut at every
            // reduction, cut every seven, and with collections between.
            for (actor_slice, collect) in
                [(2_000, false), (1, false), (7, false), (1, true), (3, true)]
            {
                let result = actor(
                    vm,
                    case.module,
                    &case.function,
                    case.far,
                    actor_slice,
                    collect,
                );
                assert_eq!(
                    result, case.expected,
                    "{}:{} in slices of {actor_slice}, collecting: {collect}",
                    case.module, case.function
                );
            }
            continue;
        }
        // In one piece, cut at every reduction, cut every seven, and with
        // collections between: `limited` requires them to agree.
        let result = vm.limited(case.module, &case.function, &[], LIMIT);
        assert_eq!(result, case.expected, "{}:{}", case.module, case.function);
    }
}

#[test]
fn the_suite_has_every_instruction_and_every_error() {
    let mut present = BTreeSet::new();
    for (_, source) in SOURCES {
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
        for function in &module.parts().functions {
            let mut reader = Reader::new(&function.code);
            while reader.remaining() > 0 {
                let instr = Instr::decode(&mut reader).expect("validated code");
                present.insert(instr.opcode().byte());
            }
        }
    }
    let missing: Vec<&str> = Opcode::ALL
        .iter()
        .filter(|opcode| !present.contains(&opcode.byte()))
        .map(|opcode| opcode.name())
        .collect();
    assert!(missing.is_empty(), "not in the suite: {missing:?}");

    let (_, cases) = suite();
    let raised = |class: Class, reason: &str| {
        cases
            .iter()
            .any(|case| case.expected == Res::Raised(class, atom(reason)))
    };
    for reason in [
        "badarith",
        "badarg",
        "badfun",
        "badarity",
        "undef",
        "system_limit",
        "denied",
    ] {
        assert!(raised(Class::Error, reason), "no case raises {reason}");
    }
    let class = |class: Class| {
        cases
            .iter()
            .any(|case| matches!(&case.expected, Res::Raised(c, _) if *c == class))
    };
    assert!(class(Class::Exit) && class(Class::Throw));
    assert!(cases.iter().any(|case| case.expected == Res::HeapLimit));
    // And the ways only an actor ends.
    assert!(
        cases
            .iter()
            .any(|case| matches!(case.expected, Res::Signal(_)))
    );
    for ended in ["mailbox_full", "outbox_full"] {
        assert!(cases.iter().any(|case| case.expected == Res::Ended(ended)));
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..common::config() })]

    /// A case gives its result however the run is cut and wherever a
    /// collection is asked for.
    #[test]
    fn a_run_can_be_cut_anywhere(
        pick in any::<prop::sample::Index>(),
        slices in vec(1u64..60, 1..8),
        collect in vec(any::<bool>(), 1..8),
    ) {
        let (vm, cases) = suite();
        // A process alone: the cases that are actors are cut in the test
        // above and in `tests/simulation.rs`.
        let alone: Vec<&Case> = cases
            .iter()
            .filter(|case| ![ACTORS, HOSTS].contains(&case.module))
            .collect();
        let case = *pick.get(&alone);
        let (mut process, atoms) = vm.start(case.module, &case.function, &[], LIMIT);
        let mut step = 0;
        let outcome = loop {
            if collect[step % collect.len()] {
                process.request_collection();
            }
            let mut budget = Budget::new(slices[step % slices.len()]);
            step += 1;
            let outcome = process.run(&vm.release, &atoms, &mut budget);
            let held = process.arena().used() + process.stack_words() + 4 * process.depth();
            prop_assert!(held <= LIMIT, "{} words held", held);
            if outcome != Outcome::Paused {
                break outcome;
            }
        };
        let export = |word| process.arena().export(word, &atoms).expect("a term");
        let result = match outcome {
            Outcome::Returned(word) => Res::Value(export(word)),
            Outcome::Raised { class, reason } => Res::Raised(class, export(reason)),
            Outcome::HeapLimit => Res::HeapLimit,
            other => panic!("{other:?}"),
        };
        prop_assert_eq!(&result, &case.expected, "{}:{}", case.module, &case.function);
    }
}

/// Writes the suite's modules as seeds for the `interp_run` fuzz target:
/// `RAVM_WRITE_SEEDS=<directory> cargo test -p ravm-core --test semantic
/// -- --ignored`. Each seed is three bytes that choose how the target runs
/// the module, then the module file.
#[test]
#[ignore = "writes files; run it to refresh the fuzz seeds"]
#[cfg(not(target_family = "wasm"))]
fn write_fuzz_seeds() {
    let directory = std::env::var("RAVM_WRITE_SEEDS").expect("RAVM_WRITE_SEEDS names a directory");
    for (name, source) in SOURCES {
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).expect("assembles");
        let mut seed = vec![3, 0, 1];
        seed.extend_from_slice(module.as_bytes());
        std::fs::write(format!("{directory}/{name}.seed"), seed).expect("writes");
    }
}
