//! An upgrade of a server and of a supervisor's children (specification
//! §11; `docs/ravm/library-conventions.md` §5.5), with the releases
//! declared: a shop under a supervisor, whose module is another in each
//! release.
//!
//! - In the base release its state is a sum.
//! - In the release 1 it is `{Sum, Count}`, and its `code_change` makes
//!   that of a sum.
//! - In the release 2 its `code_change` raises.
//! - In the release 3 it raises after a receive, so after a commit.

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Exit, Priority, Progress, Record, Shard};
use ravm_core::store::MemoryStore;
use ravm_format::module::{DEFAULT_MAX_MODULE_BYTES, Module};
use ravm_format::rasm::assemble;
use ravm_format::term::{Id, Term};

const SHARD: u32 = 1;

const SHOP: &str = "module shop abi 1

; The shop, started under its name.
func start/0 export locals 0 stack 4
    ATOM shop
    CALL record/0
    INT 0
    INT 1000
    CALL_EXT server:start_link/4
    RETURN
end
func record/0 locals 0 stack 6
    ATOM server
    MAKE_CLOSURE init/1 0
    MAKE_CLOSURE handle/2 0
    MAKE_CLOSURE other/2 0
    MAKE_CLOSURE terminate/2 0
    MAKE_CLOSURE change/2 0
    MAKE_TUPLE 6
    RETURN
end
func init/1 locals 0 stack 4
    ATOM ok
;INIT
    MAKE_TUPLE 2
    RETURN
end
; {add, N} adds; `tell` stops the shop with {told, State, Side}: the
; side of the shop its release has, by name.
func handle/2 locals 0 stack 5
    LOAD_LOCAL 0
    ATOM tell
    EQ
    JUMP_IF_FALSE @add
    ATOM stop
    ATOM told
    LOAD_LOCAL 1
    CALL_EXT shop:side/0
    MAKE_TUPLE 3
    LOAD_LOCAL 1
    MAKE_TUPLE 3
    RETURN
add:
    ATOM continue
;ADD
    MAKE_TUPLE 2
    RETURN
end
func other/2 locals 0 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    TAIL_CALL_EXT server:ignore/2
end
func terminate/2 locals 0 stack 1
    ATOM ok
    RETURN
end
; The CodeChange of the record: what the release the actor is of now
; has under the name of this module.
func change/2 locals 0 stack 2
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CALL_EXT shop:code_change/2
    RETURN
end
func code_change/2 export locals 0 stack 5
;CHANGE
end
; The release this shop is of.
func side/0 export locals 0 stack 1
;SIDE
    RETURN
end

; A supervisor with the shop for its child, and the actor that started
; it, which waits.
func boot/0 export locals 0 stack 10
    ATOM shop_sup
    ATOM supervisor
    ATOM one_for_one
    INT 10
    INT 1000
    ATOM child
    ATOM shop
    MAKE_CLOSURE starter/0 0
    ATOM permanent
    ATOM kill
    MAKE_TUPLE 5
    NIL
    CONS
    MAKE_TUPLE 5
    INT 1000
    CALL_EXT supervisor:start_link/3
    POP
    ATOM infinity
    RECEIVE @none
    POP
none:
    NIL
    RETURN
end
; The Start of the child calls its module by its name: it starts what
; the release of the supervisor has.
func starter/0 locals 0 stack 1
    CALL_EXT shop:start/0
    RETURN
end
";

/// The shop of a release.
fn shop(release: u32) -> Module {
    let (init, add, change) = match release {
        0 => (
            "    LOAD_LOCAL 0",
            "    LOAD_LOCAL 1\n    LOAD_LOCAL 0\n    GET_ELEMENT 1\n    ADD",
            "    ATOM ok\n    CALL record/0\n    LOAD_LOCAL 1\n    MAKE_TUPLE 3\n    RETURN",
        ),
        _ => (
            "    LOAD_LOCAL 0\n    INT 0\n    MAKE_TUPLE 2",
            "    LOAD_LOCAL 1\n    GET_ELEMENT 0\n    LOAD_LOCAL 0\n    GET_ELEMENT 1\n    ADD\n    LOAD_LOCAL 1\n    GET_ELEMENT 1\n    INT 1\n    ADD\n    MAKE_TUPLE 2",
            if release == 3 {
                "    INT 0\n    RECEIVE @none\n    POP\nnone:\n    ATOM too_late\n    RAISE error"
            } else if release == 1 {
                // A sum becomes {Sum, 0}; what is that already stays.
                "    LOAD_LOCAL 1\n    IS_INT @same\n    ATOM ok\n    CALL record/0\n    LOAD_LOCAL 1\n    INT 0\n    MAKE_TUPLE 2\n    MAKE_TUPLE 3\n    RETURN\nsame:\n    ATOM ok\n    CALL record/0\n    LOAD_LOCAL 1\n    MAKE_TUPLE 3\n    RETURN"
            } else {
                "    ATOM not_this_time\n    RAISE error"
            },
        ),
    };
    let source = SHOP
        .replace(";INIT", init)
        .replace(";ADD", add)
        .replace(";CHANGE", change)
        .replace(";SIDE", &format!("    INT {release}"));
    assemble(&source, DEFAULT_MAX_MODULE_BYTES).unwrap_or_else(|error| {
        panic!(
            "shop {release}: line {}: {error} ({:?})",
            error.line, error.kind
        )
    })
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

fn tuple(elements: Vec<Term>) -> Term {
    Term::tuple(elements).expect("a tuple")
}

/// The identities of the library, which is of every release.
fn library() -> Vec<[u8; 32]> {
    ravm_std::MODULES
        .iter()
        .map(|module| ravm_format::module::hash(module.bytes))
        .collect()
}

/// A shard with the library and the shop of the base release, and the
/// shops of the releases 1 and 2 held.
fn shard() -> Shard {
    let mut atoms = AtomTable::default();
    let mut release = Release::new();
    for module in ravm_std::MODULES {
        let module = Module::decode(module.bytes, DEFAULT_MAX_MODULE_BYTES).expect("a module");
        let loaded = LoadedModule::load(&module, SHARD, &mut atoms).expect("loads");
        release.add(loaded).expect("a new name");
    }
    let loaded = LoadedModule::load(&shop(0), SHARD, &mut atoms).expect("loads");
    release.add(loaded).expect("a new name");
    for next in [1, 2, 3] {
        let loaded = LoadedModule::load(&shop(next), SHARD, &mut atoms).expect("loads");
        release.hold(loaded);
    }
    let store = Box::new(MemoryStore::new());
    Shard::open(SHARD, Config::default(), atoms, release, store).expect("activates")
}

/// Declares the release `number`: the library and its shop.
fn declare(shard: &mut Shard, number: u32) {
    let mut modules = library();
    modules.push(*shop(number).hash());
    shard.declare(number, &modules).expect("declared");
}

fn settle(shard: &mut Shard) -> Vec<Record> {
    let mut records = Vec::new();
    for _ in 0..100_000 {
        let progress = shard.run();
        records.extend(shard.take_records());
        shard.check().expect("agrees with itself");
        if progress == Progress::Idle {
            return records;
        }
    }
    panic!("still runnable");
}

fn named(shard: &Shard, name: &str) -> Id {
    shard.whereis(name).expect("an actor of that name")
}

fn add(shard: &mut Shard, number: i64) {
    let shop = named(shard, "shop");
    let message = tuple(vec![atom("add"), Term::Integer(number)]);
    shard.send(shop, &message).expect("sent");
}

fn upgrade(shard: &mut Shard, name: &str, release: i64) {
    let to = named(shard, name);
    let message = tuple(vec![atom("upgrade"), Term::Integer(release)]);
    shard.send(to, &message).expect("sent");
}

/// Stops the shop and gives the state it said; its supervisor starts
/// another.
fn told(shard: &mut Shard) -> Term {
    told_in(shard).0
}

/// The same, with the release the shop was of.
fn told_in(shard: &mut Shard) -> (Term, i64) {
    let shop = named(shard, "shop");
    shard.send(shop, &atom("tell")).expect("sent");
    let records = settle(shard);
    let reason = records
        .iter()
        .find_map(|record| match record {
            Record::Exited {
                pid,
                exit: Exit::Raised { reason, .. },
                remains,
            } if *pid == shop => Some(
                remains
                    .arena()
                    .export(*reason, shard.atoms())
                    .expect("a term"),
            ),
            _ => None,
        })
        .expect("the shop ended");
    let Term::Tuple(ref pair) = reason else {
        panic!("{reason:?}");
    };
    assert_eq!(pair.elements()[0], atom("told"));
    let Term::Integer(side) = pair.elements()[2] else {
        panic!("{reason:?}");
    };
    (pair.elements()[1].clone(), side)
}

fn started() -> Shard {
    let mut shard = shard();
    let module = shard.atoms().lookup("shop").expect("atom");
    let function = shard.atoms().lookup("boot").expect("atom");
    shard
        .spawn(module, function, &[], Priority::Normal)
        .expect("spawns");
    settle(&mut shard);
    shard
}

#[test]
fn a_server_goes_to_a_release_with_its_state_changed_between_two_messages() {
    let mut shard = started();
    add(&mut shard, 5);
    add(&mut shard, 5);
    settle(&mut shard);
    declare(&mut shard, 1);
    // One message before the upgrade in its mailbox, and one behind.
    add(&mut shard, 5);
    upgrade(&mut shard, "shop", 1);
    add(&mut shard, 7);
    // The sum of the three is kept, and the fourth is counted.
    assert_eq!(
        told(&mut shard),
        tuple(vec![Term::Integer(22), Term::Integer(1)])
    );
}

#[test]
fn a_code_change_that_raises_leaves_the_server_in_its_release() {
    let mut shard = started();
    declare(&mut shard, 1);
    declare(&mut shard, 2);
    upgrade(&mut shard, "shop", 1);
    add(&mut shard, 5);
    // The shop of the release 2 refuses: the server is as it was, of
    // the release 1, and goes on.
    upgrade(&mut shard, "shop", 2);
    add(&mut shard, 5);
    let state = tuple(vec![Term::Integer(10), Term::Integer(2)]);
    assert_eq!(told_in(&mut shard), (state, 1));
}

#[test]
fn a_code_change_that_fails_after_a_commit_leaves_the_server_alive_with_its_state() {
    let mut shard = started();
    declare(&mut shard, 1);
    declare(&mut shard, 3);
    upgrade(&mut shard, "shop", 1);
    add(&mut shard, 5);
    settle(&mut shard);
    let shop = named(&shard, "shop");
    // The `code_change` of the release 3 waits, which commits the
    // release, and raises: no way back, and the server is not ended by
    // the attempt (contract 05 §10.1).
    upgrade(&mut shard, "shop", 3);
    settle(&mut shard);
    assert_eq!(named(&shard, "shop"), shop);
    add(&mut shard, 5);
    let state = tuple(vec![Term::Integer(10), Term::Integer(2)]);
    assert_eq!(told_in(&mut shard), (state, 3));
}

#[test]
fn a_supervisor_that_went_to_a_release_starts_its_children_in_it() {
    let mut shard = started();
    declare(&mut shard, 1);
    // The child alone goes to the release 1: started again, it is of
    // the release of its supervisor, the base release.
    upgrade(&mut shard, "shop", 1);
    add(&mut shard, 5);
    assert_eq!(
        told(&mut shard),
        tuple(vec![Term::Integer(5), Term::Integer(1)])
    );
    add(&mut shard, 5);
    assert_eq!(told(&mut shard), Term::Integer(5));
    // The supervisor goes there: the child it has stays as it is, and
    // the next it starts is of the release 1.
    upgrade(&mut shard, "shop_sup", 1);
    add(&mut shard, 5);
    assert_eq!(told(&mut shard), Term::Integer(5));
    add(&mut shard, 5);
    assert_eq!(
        told(&mut shard),
        tuple(vec![Term::Integer(5), Term::Integer(1)])
    );
}
