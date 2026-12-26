//! The native host (`ravm_host::native`): a shard that is stopped and
//! started again from its file goes on.

use std::path::PathBuf;

use ravm_core::shard::Config;
use ravm_host::native::{Clock, HostError, Options, Report, Rest, run};

/// A clock that is where it is put: waiting takes no time.
struct Told(u64);

impl Clock for Told {
    fn now(&mut self) -> u64 {
        self.0
    }

    fn wait_until(&mut self, time: u64) {
        self.0 = self.0.max(time);
    }
}

fn options(name: &str, slices: Option<u64>) -> Options {
    let store = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("native-{name}.db"));
    Options {
        store,
        modules: vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/counter.rasm")],
        start: Some((String::from("counter"), String::from("main"))),
        grants: Vec::new(),
        slices,
        shard: 1,
        config: Config::default(),
    }
}

/// The same, over a file that is not there yet.
fn fresh(name: &str, slices: Option<u64>) -> Options {
    let options = options(name, slices);
    for suffix in ["", "-journal"] {
        let mut side = options.store.clone().into_os_string();
        side.push(suffix);
        let _ = std::fs::remove_file(side);
    }
    options
}

/// One start: what it came to, and the lines it wrote.
fn start(options: &Options, clock: &mut Told) -> (Report, Vec<String>) {
    let mut out = Vec::new();
    let report = run(options, clock, &mut out).expect("runs");
    let lines = String::from_utf8(out).expect("text");
    (report, lines.lines().map(String::from).collect())
}

#[test]
fn a_shard_runs_to_its_rest() {
    let options = fresh("whole", None);
    let mut clock = Told(1_000);
    let (report, lines) = start(&options, &mut clock);
    assert_eq!(
        (report.rest, report.started, report.actors),
        (Rest::Rested, true, 0)
    );
    assert_eq!(
        lines,
        [
            "spawned 1 volatile",
            "exited 1 normal",
            "spawned 2 durable",
            "exited 2 Exit 5"
        ]
    );
    // Five steps of 10 ms.
    assert_eq!(clock.0, 1_050);
    // The next start finds nothing to do, and starts nothing again.
    let (report, lines) = start(&options, &mut clock);
    assert_eq!(
        (report.rest, report.started, report.actors),
        (Rest::Rested, false, 0)
    );
    assert_eq!(lines, [] as [&str; 0]);
}

#[test]
fn a_shard_that_is_stopped_goes_on_at_the_next_start() {
    let whole = start(&fresh("reference", None), &mut Told(1_000)).1;
    // Stopped after every slice, as often as it takes.
    let options = fresh("stopped", Some(1));
    let mut clock = Told(1_000);
    let mut lines = Vec::new();
    let mut starts = 0;
    loop {
        let (report, told) = start(&options, &mut clock);
        lines.extend(told);
        starts += 1;
        assert_eq!(report.started, starts == 1);
        if report.rest == Rest::Rested {
            assert_eq!(report.actors, 0);
            break;
        }
        assert!(starts < 100, "it does not come to its rest");
    }
    assert!(starts > 3, "{starts}");
    // The counter ended once, with what it counted to, and took no step
    // twice: the time is that of five steps.
    let ends: Vec<&String> = lines
        .iter()
        .filter(|line| line.starts_with("exited 2 "))
        .collect();
    assert_eq!(ends, ["exited 2 Exit 5"]);
    assert_eq!(clock.0, 1_050);
    // The actor that started it is volatile: it ended with the first
    // start, by returning or with the memory that was lost.
    assert_eq!(lines[0], whole[0]);
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.starts_with("spawned"))
            .count(),
        2
    );
}

#[test]
fn what_cannot_be_run_is_said() {
    let mut clock = Told(0);
    let mut out = Vec::new();
    // A function the modules have not.
    let mut options = fresh("undef", None);
    options.start = Some((String::from("counter"), String::from("nothing")));
    assert!(matches!(
        run(&options, &mut clock, &mut out),
        Err(HostError::Start(..))
    ));
    // Nothing was started: with the right name it is, in the same store.
    options.start = Some((String::from("counter"), String::from("main")));
    let report = run(&options, &mut clock, &mut out).expect("runs");
    assert_eq!((report.started, report.rest), (true, Rest::Rested));
    // In another life than the first: its serials are later ones.
    assert!(String::from_utf8_lossy(&out).contains(" Exit 5\n"));
    // A file that is no module.
    let mut options = fresh("unfit", None);
    options.modules = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")];
    assert!(matches!(
        run(&options, &mut clock, &mut out),
        Err(HostError::Module(..))
    ));
    // A file that is not there.
    let mut options = fresh("missing", None);
    options.modules = vec![PathBuf::from("/nonexistent/module.rasm")];
    assert!(matches!(
        run(&options, &mut clock, &mut out),
        Err(HostError::Read(..))
    ));
    // A store that is the store of another shard.
    let options = fresh("other", None);
    run(&options, &mut clock, &mut out).expect("runs");
    let other = Options {
        shard: 2,
        ..options
    };
    assert!(matches!(
        run(&other, &mut clock, &mut out),
        Err(HostError::Shard(_))
    ));
}

#[test]
fn a_start_that_was_not_committed_is_made_again() {
    // Stopped before a slice was run: the spawn was never committed.
    let options = fresh("lost", Some(0));
    let mut clock = Told(1_000);
    let (report, lines) = start(&options, &mut clock);
    assert_eq!((report.rest, report.started), (Rest::Stopped, true));
    assert_eq!(lines, [] as [&str; 0]);
    // The store is not new any more, and nothing was started in it.
    let options = Options {
        slices: None,
        ..options
    };
    let (report, lines) = start(&options, &mut clock);
    assert_eq!((report.rest, report.started), (Rest::Rested, true));
    assert_eq!(lines.len(), 4);
    assert!(lines[3].ends_with(" Exit 5"), "{lines:?}");
    // And once it was, it is not again.
    let (report, lines) = start(&options, &mut clock);
    assert!(!report.started && lines.is_empty());
}

#[test]
fn a_store_that_is_in_use_is_said_to_be() {
    let options = fresh("held", None);
    let held = ravm_host::sqlite::SqliteStore::open(&options.store).expect("opens");
    let mut out = Vec::new();
    assert!(matches!(
        run(&options, &mut Told(0), &mut out),
        Err(HostError::Store(_))
    ));
    drop(held);
    run(&options, &mut Told(0), &mut out).expect("runs");
}

/// The example that is started with the resources of the host.
fn watching(name: &str, slices: Option<u64>, grants: &[&str]) -> Options {
    Options {
        modules: vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/watch.rasm")],
        start: Some((String::from("watch"), String::from("main"))),
        grants: grants.iter().map(|name| String::from(*name)).collect(),
        ..fresh(name, slices)
    }
}

#[test]
fn an_actor_reaches_the_clock_the_random_bytes_and_the_log_by_its_grants() {
    let options = watching("granted", None, &["clock", "random", "log"]);
    let mut clock = Told(1_000);
    let (report, lines) = start(&options, &mut clock);
    assert_eq!((report.rest, report.actors), (Rest::Rested, 0));
    // Three lines of the log, each written out when it was written, and
    // the time of three steps by the clock the actor read.
    assert_eq!(
        lines,
        [
            "spawned 1 volatile",
            "exited 1 normal",
            "spawned 2 durable",
            "log info \"tick\"",
            "log info \"tick\"",
            "log info \"tick\"",
            "exited 2 Exit {30, 16}"
        ]
    );
}

#[test]
fn a_durable_actor_has_its_capabilities_at_the_next_start() {
    let whole = start(
        &watching("granted-whole", None, &["clock", "random", "log"]),
        &mut Told(1_000),
    )
    .1;
    // Stopped after every slice: every life of the shard is given the
    // resources again, and the actor's capabilities name them.
    let options = watching("granted-stopped", Some(1), &["clock", "random", "log"]);
    let mut clock = Told(1_000);
    let mut lines = Vec::new();
    let mut starts = 0;
    loop {
        let (report, told) = start(&options, &mut clock);
        lines.extend(told);
        starts += 1;
        if report.rest == Rest::Rested {
            break;
        }
        assert!(starts < 100, "it does not come to its rest");
    }
    assert!(starts > 3, "{starts}");
    let of = |lines: &[String], prefix: &str| -> Vec<String> {
        lines
            .iter()
            .filter(|line| line.starts_with(prefix))
            .cloned()
            .collect()
    };
    assert_eq!(of(&lines, "log ").len(), 3);
    assert_eq!(of(&lines, "exited 2 "), of(&whole, "exited 2 "));
}

#[test]
fn a_start_is_granted_what_it_is_told_and_a_name_that_is_none_is_said() {
    let mut out = Vec::new();
    let options = watching("granted-unknown", None, &["clock", "bucket"]);
    let unknown = run(&options, &mut Told(0), &mut out);
    assert!(
        matches!(&unknown, Err(HostError::Start(_, _, why)) if why == "bucket is no resource of this host"),
        "{unknown:?}"
    );
    // Nothing was started: the same store starts with grants that are.
    let granted = Options {
        grants: ["clock", "random", "log"].map(String::from).to_vec(),
        ..options
    };
    let (report, lines) = start(&granted, &mut Told(0));
    assert!(report.started);
    // A later life of the store has later serials.
    assert!(
        lines
            .last()
            .is_some_and(|line| line.ends_with(" Exit {30, 16}")),
        "{lines:?}"
    );
    // With nothing granted the function is one of no arguments, which
    // the example does not have.
    let mut out = Vec::new();
    let bare = run(&watching("granted-none", None, &[]), &mut Told(0), &mut out);
    assert!(matches!(&bare, Err(HostError::Start(..))), "{bare:?}");
    // Granted the clock alone, it does not find the others in its map.
    let (_, lines) = start(&watching("granted-less", None, &["clock"]), &mut Told(0));
    assert_eq!(lines, ["spawned 1 volatile", "exited 1 Exit not_granted"]);
}
