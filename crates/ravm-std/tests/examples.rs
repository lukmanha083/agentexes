//! The examples of `examples/` do what they say, however they are sliced:
//! a supervised server and a pool of tasks (specification §15).

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::interp::Class;
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;
use ravm_format::term::Term;

const SHARD: u32 = 1;

const EXAMPLES: [(&str, &str); 2] = [
    (
        "supervised_counter",
        include_str!("../examples/supervised_counter.rasm"),
    ),
    ("task_pool", include_str!("../examples/task_pool.rasm")),
];

fn shard(actor_slice: u64) -> Shard {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    let mut add = |module: &Module| {
        let loaded = LoadedModule::load(module, SHARD, &mut atoms).expect("loads");
        release.add(loaded).expect("a new name");
    };
    for module in ravm_std::MODULES {
        add(&Module::decode(module.bytes, DEFAULT_MAX_MODULE_BYTES).expect("a valid module"));
    }
    for (file, source) in EXAMPLES {
        let module = assemble(source, DEFAULT_MAX_MODULE_BYTES).unwrap_or_else(|error| {
            panic!("{file}.rasm:{}: {error} ({:?})", error.line, error.kind)
        });
        assert_eq!(module.name(), file);
        add(&module);
    }
    let config = Config {
        actor_slice,
        ..Config::default()
    };
    Shard::new(SHARD, config, atoms, release)
}

/// What `module:function` on `arguments` ends with as its `exit`, and how
/// many actors the shard has when nothing is left to do.
fn run(module: &str, function: &str, arguments: &[i64], actor_slice: u64) -> (Term, usize) {
    let mut shard = shard(actor_slice);
    let atom = |name| shard.atoms().lookup(name).expect("an atom");
    let (module, function) = (atom(module), atom(function));
    let arguments: Vec<Term> = arguments.iter().map(|n| Term::Integer(*n)).collect();
    let root = shard
        .spawn(module, function, &arguments, Priority::Normal)
        .expect("spawns");
    let mut ended = None;
    loop {
        let progress = shard.run();
        for record in shard.take_records() {
            if let Record::Exited { pid, exit, remains } = record
                && pid == root
            {
                let Exit::Raised {
                    class: Class::Exit,
                    reason,
                } = exit
                else {
                    panic!("the example ended with {exit:?}");
                };
                let reason = remains.arena().export(reason, shard.atoms());
                ended = Some(reason.expect("a reason is a term"));
            }
        }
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
    (ended.expect("the example ends"), shard.actors())
}

fn tuple(tag: &str, numbers: &[i64]) -> Term {
    let mut elements = vec![Term::atom(tag).expect("an atom")];
    elements.extend(numbers.iter().map(|n| Term::Integer(*n)));
    Term::tuple(elements).expect("a tuple")
}

/// The slices an example is tried in: the default, and two that cut it
/// almost anywhere.
const SLICES: [u64; 3] = [2_000, 7, 1];

#[test]
fn a_supervised_server_answers_its_calls() {
    for slice in SLICES {
        let (ended, left) = run("supervised_counter", "calls", &[50], slice);
        assert_eq!(ended, tuple("calls", &[50]), "slices of {slice}");
        assert_eq!(left, 0, "actors left behind, slices of {slice}");
    }
}

#[test]
fn a_supervised_server_is_started_again_and_begins_anew() {
    for slice in SLICES {
        let (ended, left) = run("supervised_counter", "restarts", &[20], slice);
        assert_eq!(ended, tuple("restarts", &[20, 0]), "slices of {slice}");
        assert_eq!(left, 0, "actors left behind, slices of {slice}");
    }
}

#[test]
fn a_pool_of_tasks_gives_the_sum_of_their_work() {
    for slice in SLICES {
        let (ended, left) = run("task_pool", "run", &[20, 100], slice);
        assert_eq!(ended, tuple("sum", &[20 * 5_050]), "slices of {slice}");
        assert_eq!(left, 0, "actors left behind, slices of {slice}");
    }
}
