//! Runs the library suite of `tests/suite/` (see its README): RASM
//! programs that call the library, with the result each must give.

use std::fmt::Write as _;
use std::sync::OnceLock;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::host::{Kind, Resource, Seeded};
use ravm_core::interp::Class;
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

/// The files of the suite: the module each is for, or what else it is
/// about, and its text.
const SOURCES: &[(&str, &str)] = &[
    ("lists", include_str!("suite/lists.rasm")),
    ("maps", include_str!("suite/maps.rasm")),
    ("binary", include_str!("suite/binary.rasm")),
    ("large", include_str!("suite/large.rasm")),
    ("call", include_str!("suite/call.rasm")),
    ("server", include_str!("suite/server.rasm")),
    ("supervisor", include_str!("suite/supervisor.rasm")),
    ("task", include_str!("suite/task.rasm")),
    ("timer", include_str!("suite/timer.rasm")),
    ("capabilities", include_str!("suite/capabilities.rasm")),
];

/// The file whose cases are started from outside with the resource
/// [`GRANTED`] granted (contract 09 §2.6): exported functions of arity
/// 1, which take the map of their capabilities and end with their
/// result as their reason.
const CAPABILITIES: &str = "capabilities";
const GRANTED: &str = "clock";

/// Exported functions that are not called: an actor begins in them.
const ENTRIES: &[(&str, &str, u8)] = &[
    ("server", "enter", 2),
    ("task", "enter", 1),
    ("timer", "once", 3),
    ("timer", "every", 3),
];

/// The module of the suite whose cases take many slices.
const LARGE: &str = "t_large";

/// The module that runs the cases: for each a function that calls it and
/// ends with `{run_case_returned, Value}`, because a shard does not keep
/// what an actor returns.
const RUNNER: &str = "run_case";

/// The atom that marks what a case returned. No case may name it, so that
/// what a case raises is never taken for what it returned.
const RETURNED: &str = "run_case_returned";

/// How a case ended.
#[derive(Debug, Clone, PartialEq)]
enum Res {
    Value(Term),
    Raised(Class, Term),
    /// An exit signal with this reason ended it.
    Signal(Term),
    /// In another way, by its name.
    Ended(String),
}

struct Case {
    /// The module of the suite it is in.
    module: String,
    function: String,
    /// Whether it is a case of [`CAPABILITIES`].
    granted: bool,
    expected: Res,
}

struct Suite {
    atoms: AtomTable,
    release: Release,
    cases: Vec<Case>,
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
    assert!(!comment.contains(RETURNED), "{RETURNED} is the runner's");
    if let Some(text) = comment.strip_prefix("= ") {
        return Res::Value(term(text.trim()));
    }
    let raised = comment
        .strip_prefix("! ")
        .unwrap_or_else(|| panic!("not an expectation: {comment}"))
        .trim();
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

/// The name of the module a source declares.
fn module_name(source: &str) -> &str {
    source
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("module "))
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a module line")
}

/// Every exported function of arity 0 of a source, with what its line says
/// it does; of arity 1 instead if the cases are `granted`.
fn cases(source: &str, granted: bool) -> Vec<Case> {
    let module = module_name(source);
    let mut cases = Vec::new();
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
        if arity != ["0", "1"][usize::from(granted)] || words.next() != Some("export") {
            continue;
        }
        let comment =
            comment.unwrap_or_else(|| panic!("{module}:{name} does not say what it does"));
        cases.push(Case {
            module: module.to_string(),
            function: name.to_string(),
            granted,
            expected: expectation(comment),
        });
    }
    cases
}

/// The function of the runner for a case.
fn runner(case: &Case) -> String {
    format!("{}__{}", case.module, case.function)
}

/// The library, the suite and the runner, assembled and loaded once.
fn suite() -> &'static Suite {
    static SUITE: OnceLock<Suite> = OnceLock::new();
    SUITE.get_or_init(|| {
        let mut atoms = AtomTable::default();
        let mut release = Release::new();
        let mut add = |module: &Module| {
            let loaded = LoadedModule::load(module, SHARD, &mut atoms).expect("loads");
            release.add(loaded).expect("a new name");
        };
        for module in ravm_std::MODULES {
            let decoded =
                Module::decode(module.bytes, DEFAULT_MAX_MODULE_BYTES).expect("a valid module");
            assert_eq!(decoded.name(), module.name);
            add(&decoded);
        }
        let mut cases = Vec::new();
        let mut run = format!("module {RUNNER} abi 1\n");
        for (file, source) in SOURCES {
            assert!(!source.contains(RETURNED), "{RETURNED} is the runner's");
            let module = assemble(source, DEFAULT_MAX_MODULE_BYTES)
                .unwrap_or_else(|error| panic!("{file}.rasm:{}: {error} ({:?})", error.line, error.kind));
            add(&module);
            for case in self::cases(source, *file == CAPABILITIES) {
                // Such a case is an actor by itself: the runner could
                // not be started with what it is granted.
                if case.granted {
                    cases.push(case);
                    continue;
                }
                writeln!(
                    run,
                    "func {}/0 export locals 0 stack 2\n    ATOM {RETURNED}\n    CALL_EXT {}:{}/0\n    MAKE_TUPLE 2\n    RAISE exit\nend",
                    runner(&case),
                    case.module,
                    case.function
                )
                .expect("a string takes what is written");
                cases.push(case);
            }
        }
        add(&assemble(&run, DEFAULT_MAX_MODULE_BYTES).expect("the runner assembles"));
        Suite {
            atoms,
            release,
            cases,
        }
    })
}

/// How the actor that runs `function` of `module` ends, in a shard of its
/// own with slices of `actor_slice` reductions. With `collect`, every actor
/// is asked to collect before every shard slice. Also gives how many actor
/// slices it took. A `granted` one is started with its capabilities.
fn run(
    module: &str,
    function: &str,
    granted: bool,
    actor_slice: u64,
    collect: bool,
) -> (Res, usize) {
    let suite = suite();
    let config = Config {
        actor_slice,
        // One actor slice in a shard slice, so that what is asked between
        // shard slices is asked between actor slices.
        shard_slice: actor_slice,
        ..Config::default()
    };
    let mut shard = Shard::new(SHARD, config, suite.atoms.clone(), suite.release.clone());
    shard.trace_slices(true);
    let module = shard.atoms().lookup(module).expect("module atom");
    let name = shard.atoms().lookup(function).expect("function atom");
    let root = if granted {
        let (host, _) = Seeded::new(7);
        shard
            .resources(vec![Resource::plain(GRANTED, Kind::Clock)], Box::new(host))
            .expect("resources");
        let (root, left_out) = shard
            .start(module, name, &[], Priority::Normal, false, &[GRANTED])
            .expect("starts");
        assert_eq!(left_out, 0, "{function}");
        root
    } else {
        shard
            .spawn(module, name, &[], Priority::Normal)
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
        shard.check().expect("a shard that agrees with itself");
        if progress == Progress::More {
            continue;
        }
        match shard.next_timer() {
            Some(time) => {
                shard.advance(time);
            }
            None => break,
        }
    }
    let slices = records
        .iter()
        .filter(|record| matches!(record, Record::Slice { pid, .. } if *pid == root))
        .count();
    let ended = records.iter().find_map(|record| match record {
        Record::Exited { pid, exit, remains } if *pid == root => Some((exit, remains)),
        _ => None,
    });
    let Some((exit, remains)) = ended else {
        return (Res::Ended("it did not end".into()), slices);
    };
    let export = |word| {
        remains
            .arena()
            .export(word, shard.atoms())
            .expect("a reason is a term")
    };
    let res = match exit {
        Exit::Raised { class, reason } => {
            let reason = export(*reason);
            let returned = match &reason {
                Term::Tuple(pair) if *class == Class::Exit => match pair.elements() {
                    [tag, value] if *tag == term(RETURNED) => Some(value.clone()),
                    _ => None,
                },
                _ => None,
            };
            returned.map_or(Res::Raised(*class, reason), Res::Value)
        }
        Exit::Signal(reason) => Res::Signal(reason.term().expect("a reason is a term")),
        other => Res::Ended(format!("{other:?}")),
    };
    (res, slices)
}

#[test]
fn every_case_does_what_its_line_says_however_it_is_sliced() {
    let suite = suite();
    assert!(suite.cases.len() > 60, "{} cases", suite.cases.len());
    assert_eq!(suite.cases.iter().filter(|case| case.granted).count(), 3);
    // The large cases are for the test below: a collection before every
    // slice is paid for by the turn, and with a long list alive that alone
    // takes a turn to its ceiling.
    for case in suite.cases.iter().filter(|case| case.module != LARGE) {
        let name = format!("{}:{}", case.module, case.function);
        let (module, function) = if case.granted {
            (case.module.as_str(), case.function.clone())
        } else {
            (RUNNER, runner(case))
        };
        for (actor_slice, collect) in [(2_000, false), (1, false), (7, false), (2_000, true)] {
            let (res, _) = run(module, &function, case.granted, actor_slice, collect);
            assert_eq!(
                res, case.expected,
                "{name} in slices of {actor_slice}, collecting: {collect}"
            );
        }
    }
}

#[test]
fn every_exported_function_of_the_library_has_a_case() {
    for module in ravm_std::MODULES {
        let decoded =
            Module::decode(module.bytes, DEFAULT_MAX_MODULE_BYTES).expect("a valid module");
        let parts = decoded.parts();
        let source = SOURCES
            .iter()
            .find(|(tested, _)| *tested == module.name)
            .unwrap_or_else(|| panic!("no file of the suite is for {}", module.name))
            .1;
        for function in parts.functions.iter().filter(|function| function.exported) {
            let name = parts.atoms[function.name as usize].as_str();
            if ENTRIES.contains(&(module.name, name, function.arity)) {
                continue;
            }
            let call = format!("CALL_EXT {}:{name}/{}", module.name, function.arity);
            // A whole line: not a comment, and not a longer name.
            assert!(
                source.lines().any(|line| line.trim() == call),
                "no case calls {call}"
            );
        }
    }
}

#[test]
fn a_function_over_a_long_list_or_a_large_map_runs_in_slices() {
    // Library code is bytecode: it is cut after 2,000 reductions like any
    // other, and goes on in the next slice.
    let suite = suite();
    let large: Vec<&Case> = suite
        .cases
        .iter()
        .filter(|case| case.module == LARGE)
        .collect();
    assert_eq!(large.len(), 3);
    for case in large {
        let (res, slices) = run(RUNNER, &runner(case), false, 2_000, false);
        assert_eq!(res, case.expected, "{}", case.function);
        assert!(slices >= 100, "{} took {slices} slices", case.function);
    }
}
