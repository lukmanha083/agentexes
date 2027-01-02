//! The loss of a shard at every step of a commit (contract 06 §6.4, §7.4;
//! the exit criterion of M5, specification §15): **recovery always yields
//! a state reachable without the crash.**
//!
//! What a loss leaves is the shard as of its last committed transaction,
//! with its volatile actors ended and the inputs since then not taken
//! (06 §7.4). So:
//!
//! - whichever write of a transaction the shard is lost at, the commit
//!   itself among them, the store, the run that follows and the rows at
//!   its end are those of a loss before the first of these writes;
//! - a commit that was made as the process was lost leaves the rows of a
//!   loss after it;
//! - the same holds of a shard that is lost while it is activated and
//!   while it recovers;
//! - what durable actors come to does not depend on where a shard was
//!   lost, or how often: no turn is done twice and none is left out.
//!
//! The replay holds the store against the shard after every event and
//! every slice of every life (`Shard::check_stored`). A commit in the
//! wrong place is caught.

#[path = "common/sim.rs"]
mod sim;

use ravm_core::atoms::AtomTable;
use ravm_core::code::{LoadedModule, Release};
use ravm_core::shard::{Config, Shard};
use ravm_core::store::{MemoryStore, Row, Store, StoreError};
use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;
use ravm_format::term::Term;
use sim::{Event, Replay};

/// Logs that are replayed at every write: those of these seeds are short
/// enough for some hundred replays each.
const EVERY_WRITE: [u64; 3] = [1, 2, 3];

/// A replay of `log` with lives, and with a trace of every kind on:
/// a shard is lost at every write with it (contract 10 §5.3).
fn replay_of(log: &sim::Log) -> impl Fn() -> Replay + use<> {
    let config = log.config;
    move || Replay::with_lives(config).trace()
}

#[test]
fn a_log_with_losses_gives_the_same_commit_sequence_each_time() {
    let (mut lost, mut recovered, mut ended) = (0, 0, 0);
    for seed in 0..40 {
        let log = sim::generate_crashing(seed);
        let first = sim::run_lives(&log);
        let second = sim::run_lives(&log);
        assert!(first.sequence == second.sequence, "seed {seed} differs");
        // A life for each loss, and the first.
        assert_eq!(first.shard.incarnation(), first.lost() as u64 + 1);
        let losses = &first.lives.as_ref().expect("lives").losses;
        lost += losses.len();
        recovered += losses
            .iter()
            .map(|loss| sim::known(&loss.rows).len())
            .sum::<usize>();
        ended += first.exits.len();
    }
    // The logs have what this is about: lives that are lost, with actors
    // in the store.
    assert!(
        lost > 150 && recovered > 100 && ended > 300,
        "{lost} {recovered} {ended}"
    );
}

#[test]
fn an_actor_that_is_loaded_before_it_is_needed_is_as_one_that_is_not() {
    // A recovery loads no actor that has nothing to do, and one that
    // has, when its slice comes (contract 06 §7.3). With every actor
    // loaded after each step, a recovery finds all of them in memory
    // when it is finished, and the commits are the same.
    let (mut lost, mut loaded) = (0, 0);
    for seed in 0..40 {
        let log = sim::generate_crashing(seed);
        let lazy = sim::run_lives(&log);
        let mut replay = Replay::with_lives(log.config);
        replay.eager = true;
        let eager = sim::run_in_replay(replay, &log);
        assert!(lazy.sequence == eager.sequence, "seed {seed} differs");
        lost += lazy.lost();
        loaded += eager.shard.moved().1 - lazy.shard.moved().1.min(eager.shard.moved().1);
    }
    // Lives were lost, and the eager replay did load more.
    assert!(lost > 150 && loaded > 100, "{lost} {loaded}");
}

#[test]
fn a_shard_with_a_trace_on_does_what_it_does_with_it_off() {
    // The same turns in the same order, the same rows at every commit
    // and the same load (contract 10 §5.3): the commit sequence has
    // them all. With the trace held at a few records too, which drops
    // most of it.
    let (mut kinds, mut records) = (0, 0);
    let logs = (0..40).map(sim::generate_crashing).chain([
        sim::channels(),
        sim::requests(),
        sim::signals(),
    ]);
    for (nth, log) in logs.enumerate() {
        let plain = sim::run_lives(&log);
        let traced = sim::run_in_replay(Replay::with_lives(log.config).trace(), &log);
        assert!(plain.sequence == traced.sequence, "log {nth} differs");
        assert_eq!(plain.kinds, (0, 0));
        let small = Config {
            max_trace_records: 3,
            ..log.config
        };
        let dropping = sim::run_in_replay(Replay::with_lives(small).trace(), &log);
        assert!(plain.sequence == dropping.sequence, "log {nth} differs");
        kinds |= traced.kinds.0;
        records += traced.kinds.1;
    }
    // Every kind of record was made, the time among them.
    assert_eq!(kinds, 0b11_1111_1110, "{kinds:b}");
    assert!(records > 10_000, "{records}");
}

#[test]
fn a_shard_lost_at_any_write_is_as_one_lost_after_its_last_commit() {
    let (mut losses, mut transactions) = (0, 0);
    for seed in EVERY_WRITE {
        let log = sim::generate_durable(seed);
        let swept = sim::sweep(&replay_of(&log), &sim::steps(&log), &[], 0.., true)
            .unwrap_or_else(|what| panic!("seed {seed}: {what}"));
        // Every commit but the last was also lost as it returned.
        assert_eq!(swept.late, swept.between - 1, "seed {seed}");
        losses += swept.losses;
        transactions += swept.between;
    }
    assert!(losses > 300 && transactions > 50, "{losses} {transactions}");
}

/// The same of a shard with channels (contract 08): every write of a
/// commit with rows of the outbox, and of the transactions that apply a
/// batch.
#[test]
fn a_shard_with_channels_lost_at_any_write_is_as_one_lost_after_its_last_commit() {
    let log = sim::channels();
    // The log does what it is there for.
    let whole = sim::run_in_replay(Replay::with_lives(log.config), &log);
    let rows = whole.store.as_ref().expect("a store").rows();
    let count = |table: &str| rows.iter().filter(|(name, _, _)| name == table).count();
    assert_eq!(
        (count("outbox"), count("inbox")),
        (9, 1),
        "{:?}",
        whole.exits
    );
    // All three batches were applied: the mark is at the last record.
    let mark = rows
        .iter()
        .find(|(name, _, _)| name == "inbox")
        .expect("a mark");
    assert_eq!(mark.2, [1, 11]);
    let swept = sim::sweep(&replay_of(&log), &sim::steps(&log), &[], 0.., true)
        .unwrap_or_else(|what| panic!("{what}"));
    assert_eq!(swept.late, swept.between - 1);
    assert!(swept.losses > 80 && swept.between > 14, "{swept:?}");
}

/// The same of links, monitors and exit signals between shards
/// (contract 08 §4, §7.3, §7.4): the relations, the count of unlinks
/// that are not answered, and the records an exit and a recovery make.
#[test]
fn a_shard_with_relations_to_another_lost_at_any_write_is_as_one_lost_after_its_last_commit() {
    let log = sim::signals();
    // The log does what it is there for.
    let whole = sim::run_in_replay(Replay::with_lives(log.config), &log);
    let rows = whole.store.as_ref().expect("a store").rows();
    let count = |table: &str| rows.iter().filter(|(name, _, _)| name == table).count();
    assert_eq!(
        (count("outbox"), count("relation"), count("volatile")),
        (7, 0, 1),
        "{:?}",
        whole.exits
    );
    // The actors that were linked with actors of the other shard, or
    // monitored them, were told; one that was told a reason that does
    // not decode among them.
    let reasons: Vec<String> = whole
        .exits
        .iter()
        .map(|(pid, reason)| format!("{} {reason:?}", pid.serial))
        .collect();
    for told in ["4 Some(invalid_reason)", "1 Some(boom)", "2 Some(boom)"] {
        assert!(reasons.iter().any(|reason| reason == told), "{reasons:?}");
    }
    let swept = sim::sweep(&replay_of(&log), &sim::steps(&log), &[], 0.., true)
        .unwrap_or_else(|what| panic!("{what}"));
    assert!(swept.losses > 80 && swept.between > 14, "{swept:?}");
}

/// The same of requests to the host (contract 09 §3.4, §7.2): the
/// rows of `host_call` and `capability`, a request that is begun, a
/// reply, a timeout and an exit with requests open.
#[test]
fn a_shard_with_requests_lost_at_any_write_is_as_one_lost_after_its_last_commit() {
    let log = sim::requests();
    // The log does what it is there for.
    let whole = sim::run_in_replay(Replay::with_lives(log.config), &log);
    let rows = whole.store.as_ref().expect("a store").rows();
    let count = |table: &str| rows.iter().filter(|(name, _, _)| name == table).count();
    let reasons: Vec<String> = whole
        .exits
        .iter()
        .map(|(pid, reason)| format!("{} {reason:?}", pid.serial))
        .collect();
    assert_eq!(
        (count("host_call"), count("capability")),
        (0, 5),
        "{reasons:?}"
    );
    // Each actor that asked had one reply for each request, or ended
    // with its requests.
    assert_eq!(
        reasons,
        [
            "2 Some({asked, {ok, 41}})",
            "3 Some({wrote, {ok, 5}})",
            "5 Some(killed)",
            "4 Some({wrote, {ok, 9}})",
            "1 Some({asked, {error, timeout}})"
        ]
    );
    let swept = sim::sweep(&replay_of(&log), &sim::steps(&log), &[], 0.., true)
        .unwrap_or_else(|what| panic!("{what}"));
    assert!(swept.losses > 80 && swept.between > 14, "{swept:?}");
}

#[test]
fn a_shard_lost_while_it_is_activated_or_recovers_is_lost_at_no_worse_a_place() {
    let (mut losses, mut transactions) = (0, 0);
    let log = sim::generate_durable(3);
    let events = sim::steps(&log);
    // The first life is lost where its store holds actors, and the
    // second at each of its first writes: those of its activation, of
    // its recovery, and of some of the run after it.
    for first in [40, 80, 140] {
        // What the first loss leaves: actors, for a recovery to load.
        let left = sim::lose(&replay_of(&log), &events, &[first]).expect("that many writes");
        assert!(!sim::known(&left.loss.rows).is_empty(), "write {first}");
        let swept = sim::sweep(&replay_of(&log), &events, &[first], 0..130, true)
            .unwrap_or_else(|what| panic!("after a loss at write {first}: {what}"));
        // The commit of the activation among them, lost as it returned.
        assert!(
            swept.losses > 10 && swept.late > 0,
            "write {first}: {swept:?}"
        );
        losses += swept.losses;
        transactions += swept.between;
    }
    assert!(losses > 100 && transactions > 20, "{losses} {transactions}");
}

/// A store that may commit in the wrong place: after this write of a
/// transaction, as well as where it is told to.
#[derive(Debug)]
struct Early {
    inner: MemoryStore,
    after: Option<u32>,
    written: u32,
}

impl Early {
    fn write(&mut self, result: Result<(), StoreError>) -> Result<(), StoreError> {
        result?;
        self.written += 1;
        if Some(self.written) == self.after {
            self.inner.commit()?;
        }
        Ok(())
    }
}

impl Store for Early {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get(table, key)
    }

    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        let result = self.inner.put(table, key, value);
        self.write(result)
    }

    fn delete(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        let result = self.inner.delete(table, key);
        self.write(result)
    }

    fn delete_range(
        &mut self,
        table: &str,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        let result = self.inner.delete_range(table, from, to);
        self.write(result)
    }

    fn next(&self, table: &str, from: &[u8]) -> Result<Option<Row>, StoreError> {
        self.inner.next(table, from)
    }

    fn prev(&self, table: &str, before: Option<&[u8]>) -> Result<Option<Row>, StoreError> {
        self.inner.prev(table, before)
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        self.written = 0;
        self.inner.commit()
    }
}

#[test]
fn a_commit_in_the_wrong_place_is_caught() {
    let log = sim::generate_durable(3);
    let events = sim::steps(&log);
    let config = log.config;
    let over = |after: Option<u32>| {
        move || {
            let store = MemoryStore::new();
            let mut open = sim::memory(&store);
            Replay::living(
                move || {
                    // What was not committed is lost, as ever.
                    drop(open());
                    Box::new(Early {
                        inner: store.clone(),
                        after,
                        written: 0,
                    })
                },
                move |store| sim::shard_on(config, store),
            )
        }
    };
    // The store that commits where it is told passes, at some of the
    // writes.
    let swept = sim::sweep(&over(None), &events, &[], (0..).step_by(6), false);
    assert!(
        swept.as_ref().is_ok_and(|swept| swept.losses > 30),
        "{swept:?}"
    );
    // One that commits after the second write of a transaction too does
    // not: a shard lost after that leaves half a transaction. The sweep
    // finds other rows than after a whole one; or the next life finds
    // first that its store does not hold what it counts, since an actor
    // is there without the count of it, which the replay checks with a
    // panic. That is caught here, which Wasm cannot do.
    #[cfg(not(target_family = "wasm"))]
    {
        let swept = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sim::sweep(&over(Some(2)), &events, &[], 0.., false)
        }));
        let caught = match &swept {
            Ok(swept) => swept.as_ref().is_err_and(|what| what.contains("rows")),
            // No other panic is this one.
            Err(panic) => panic
                .downcast_ref::<String>()
                .is_some_and(|what| what.contains("durable actors are counted as")),
        };
        assert!(caught, "{swept:?}");
    }
}

/// Durable actors whose ends say whether a turn was done twice or left
/// out. The module has the name of the simulation's world, which is the
/// one an event spawns from.
const DURABLE: &str = r"
module w abi 1
const #{durable => true}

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

; Spawns a square/2 for each of N down to 1 and ends with {sum, S}: S is
; the sum of what they send.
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
    ATOM sum
    LOAD_LOCAL 2
    MAKE_TUPLE 2
    RAISE exit
end

; Counts the timeouts of 10 ms from N to Limit and ends with {ticks,
; Limit}.
func ticker/2 export locals 2 stack 2
    LOAD_LOCAL 1
    LOAD_LOCAL 0
    LE
    JUMP_IF_TRUE @done
    INT 10
    RECEIVE @tick
    POP
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    TAIL_CALL ticker/2
tick:
    LOAD_LOCAL 0
    INT 1
    ADD
    LOAD_LOCAL 1
    TAIL_CALL ticker/2
done:
    ATOM ticks
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    RAISE exit
end

; Takes {From, X} and sends X to From, for ever.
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

; Spawns an echo and sends it N, then what comes back less one, down to
; nothing; ends with {pong, Trips}, the number of answers it had.
func pingpong/1 export locals 3 stack 5
    ATOM w
    ATOM echo
    NIL
    CONST 0
    SPAWN
    STORE_LOCAL 1
    INT 0
    STORE_LOCAL 2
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
    LOAD_LOCAL 2
    INT 1
    ADD
    STORE_LOCAL 2
    JUMP @loop
done:
    ATOM pong
    LOAD_LOCAL 2
    MAKE_TUPLE 2
    RAISE exit
end

; Starts the three on N, as durable actors, and returns.
func boot/1 export locals 1 stack 5
    ATOM w
    ATOM sum
    LOAD_LOCAL 0
    NIL
    CONS
    CONST 0
    SPAWN
    POP
    ATOM w
    ATOM ticker
    INT 0
    LOAD_LOCAL 0
    NIL
    CONS
    CONS
    CONST 0
    SPAWN
    POP
    ATOM w
    ATOM pingpong
    LOAD_LOCAL 0
    NIL
    CONS
    CONST 0
    SPAWN
    POP
    NIL
    RETURN
end
";

/// A replay with lives of a shard that holds the durable actors.
fn durable(config: Config) -> Replay {
    let store = MemoryStore::new();
    let module = assemble(DURABLE, DEFAULT_MAX_MODULE_BYTES)
        .unwrap_or_else(|error| panic!("{error} ({:?})", error.kind));
    Replay::living(sim::memory(&store), move |store| {
        let mut atoms = AtomTable::default();
        let mut release = Release::new();
        let loaded = LoadedModule::load(&module, sim::SHARD, &mut atoms).expect("loads");
        release.add(loaded).expect("a new name");
        Shard::open(sim::SHARD, config, atoms, release, store)
    })
}

/// What the durable actors came to when the shards were lost as `fuses`
/// say: the reasons of the exits that were committed, in order, and how
/// many actors are left. `None` if the last fuse never burnt.
fn came_to(config: Config, fuses: &[u64]) -> Option<(Vec<Option<Term>>, usize)> {
    let boot = Event::Spawn("boot", vec![Term::Integer(5)]);
    let (mut replay, rested) = sim::drive(durable(config), &[boot], fuses);
    assert!(rested, "{fuses:?}: no rest");
    if replay.lost() < fuses.len() {
        return None;
    }
    let mut reasons: Vec<_> = replay.exits.drain(..).map(|(_, reason)| reason).collect();
    reasons.sort_by_key(|reason| format!("{reason:?}"));
    Some((reasons, replay.shard.actors()))
}

#[test]
fn what_durable_actors_come_to_does_not_depend_on_where_a_shard_is_lost() {
    let tuple = |name: &str, number: i64| {
        Term::tuple(vec![
            Term::atom(name).expect("an atom"),
            Term::Integer(number),
        ])
    };
    let (mut once, mut twice) = (0, 0);
    // Slices of one reduction, so that a shard is lost between any two
    // instructions; and actors that are dropped from memory whenever
    // they wait.
    let kept = (usize::MAX, u64::MAX);
    for (actor_slice, shard_slice, (max_loaded, passivate_after)) in [
        (1, 1, kept),
        (17, 50, (0, 0)),
        (2_000, 150_000, kept),
        (2_000, 150_000, (0, 0)),
    ] {
        let config = Config {
            actor_slice,
            shard_slice,
            max_loaded,
            passivate_after,
            ..Config::default()
        };
        // Without a loss: the sum of the squares to 5, five timeouts,
        // five answers; five squares and the actor that started them
        // returned, and the echo is left.
        let whole = came_to(config, &[]).expect("no fuse");
        let mut expected = vec![None; 6];
        expected.extend([tuple("pong", 5), tuple("sum", 55), tuple("ticks", 5)]);
        assert_eq!(whole, (expected, 1), "{config:?}");
        // Lost at each write, and at some of them lost again at some of
        // the writes that follow.
        for first in 0.. {
            let Some(lost) = came_to(config, &[first]) else {
                break;
            };
            assert_eq!(lost, whole, "lost at write {first}, {config:?}");
            once += 1;
            if first % 15 != 0 {
                continue;
            }
            for second in (0..120).step_by(13) {
                let Some(lost) = came_to(config, &[first, second]) else {
                    break;
                };
                assert_eq!(lost, whole, "lost at {first} and {second}, {config:?}");
                twice += 1;
            }
        }
    }
    assert!(once > 500 && twice > 300, "{once} {twice}");
}

/// What the durable actor of the log with upgrades ended with.
fn upgraded(replay: &Replay) -> Vec<Option<Term>> {
    replay
        .exits
        .iter()
        .filter(|(pid, _)| pid.serial.get() == 1)
        .map(|(_, reason)| reason.clone())
        .collect()
}

/// The same of upgrades (specification §11): an actor that goes to a
/// release between two of its messages has handled each of them once,
/// those before in the release it was of and those after in the one it
/// went to, wherever its shard is lost.
#[test]
fn an_upgrade_loses_no_message_and_handles_none_twice_wherever_the_shard_is_lost() {
    let log = sim::upgrades();
    let events = sim::steps(&log);
    let (old, new) = sim::UPGRADED;
    let counts = Term::tuple(vec![Term::Integer(old), Term::Integer(new)]).expect("a tuple");
    let expected = vec![Some(counts)];
    let whole = sim::run_in_replay(Replay::with_lives(log.config), &log);
    assert_eq!(upgraded(&whole), expected);
    // Lost at every write after the two actors are there.
    // A fuse counts from where a replay is made: its activation is
    // behind it.
    let mut begun = replay_of(&log)();
    let writes = |replay: &Replay| replay.lives.as_ref().expect("lives").fuse.writes();
    let made = writes(&begun);
    for event in &events[..sim::UPGRADES_BEGIN] {
        begun.apply(event);
    }
    let begin = writes(&begun) - made;
    let mut losses = 0;
    for first in begin.. {
        let (replay, rested) = sim::drive(replay_of(&log)(), &events, &[first]);
        assert!(rested, "lost at write {first}: no rest");
        if replay.lost() == 0 {
            break;
        }
        assert_eq!(upgraded(&replay), expected, "lost at write {first}");
        losses += 1;
    }
    assert!(losses > 40, "{losses}");
    let swept = sim::sweep(&replay_of(&log), &events, &[], 0.., true)
        .unwrap_or_else(|what| panic!("{what}"));
    assert!(swept.losses > 40, "{swept:?}");
}
