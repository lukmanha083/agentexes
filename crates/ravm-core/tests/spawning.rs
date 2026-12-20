//! A durable actor spawned by the host (contract 06 §6.2, issue #95): its
//! rows are in the store before the host has its Pid, and it is there
//! again in the next life of the shard.

mod common;

use common::vm::*;
use ravm_core::shard::{Config, Priority, Shard, SpawnError};
use ravm_core::store::{MemoryStore, rows};
use ravm_format::term::Id;

/// A server that waits for ever, and takes each message it is sent.
const KEEP: &str = "
module keep abi 1
const #{}

func keeper/1 export locals 1 stack 2
loop:
    ATOM infinity
    RECEIVE @loop              ; a timeout goes back to waiting
    STORE_LOCAL 0
    JUMP @loop
end
";

const SHARD: u32 = 1;

fn shard_over(store: &MemoryStore, config: Config) -> Shard {
    let Vm { atoms, release } = vm(&[KEEP]);
    Shard::open(SHARD, config, atoms, release, Box::new(store.clone())).expect("activates")
}

fn actors(store: &MemoryStore) -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let mut rows = store.rows();
    rows.retain(|(table, _, _)| table != "meta" && table != "atom");
    rows
}

fn spawn(shard: &mut Shard, durable: bool) -> Result<Id, SpawnError> {
    let module = shard.atoms().lookup("keep").expect("module atom");
    let function = shard.atoms().lookup("keeper").expect("function atom");
    shard.spawn_durable(module, function, &[list(vec![])], Priority::Normal, durable)
}

#[test]
fn a_durable_actor_spawned_by_the_host_is_stored_before_its_pid_is_given() {
    let store = MemoryStore::new();
    let mut shard = shard_over(&store, Config::default());
    let volatile = spawn(&mut shard, false).expect("spawns");
    assert_eq!(actors(&store), [], "a volatile one writes nothing");
    assert!(shard.continuation(volatile).is_none());

    let durable = spawn(&mut shard, true).expect("spawns");
    let own = durable.serial.get();
    let state = shard.continuation(durable).expect("stored");
    assert!(!store.is_open(), "committed before the host has the Pid");
    assert_eq!(
        actors(&store),
        [
            (
                "actor".to_string(),
                rows::actor(own),
                vec![2, 0, 0, 0, 0, 0]
            ),
            ("due".to_string(), rows::due(0, own), vec![]),
            ("state".to_string(), rows::state(own, 0), state.clone()),
        ]
    );
    shard.check().expect("agrees with itself");
    shard.check_stored().expect("is what the store holds");
    drop(shard);

    // The next life of the shard has it, and it goes on from its start.
    let mut shard = shard_over(&store, Config::default());
    assert_eq!(shard.continuation(durable), Some(state));
    shard.check_stored().expect("is what the store holds");
}

#[test]
fn a_durable_spawn_that_the_store_cannot_hold_is_refused_and_changes_nothing() {
    let store = MemoryStore::new();
    let config = Config {
        max_state_bytes: 1,
        ..Config::default()
    };
    let mut shard = shard_over(&store, config);
    assert_eq!(spawn(&mut shard, true).err(), Some(SpawnError::SystemLimit));
    assert_eq!(actors(&store), []);
    shard.check().expect("agrees with itself");
    shard.check_stored().expect("is what the store holds");
}
