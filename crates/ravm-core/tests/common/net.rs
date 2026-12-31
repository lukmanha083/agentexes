//! Deterministic simulation of several shards (specification §9.7, §15;
//! contract 08).
//!
//! A seed gives a **plan**: what is done to each of several shards, and
//! what the network between them does with their batches and answers. A
//! batch is asked of its sender and is under way; one that is under way
//! is carried, also after a later one and more than once, or is lost;
//! the answer to it is under way in the same manner. A shard is lost
//! between two steps or at a write, and the next is activated over what
//! was committed while batches for it are under way.
//!
//! Every shard is a [`Replay`] with lives, under its checks after every
//! step. The network is a host as contract 08 has one: it lets nothing
//! out that the shard has not committed ([`Shard::persist`]). What it
//! holds on top, after every step:
//!
//! - **The positions of a channel.** A batch is in the order of its
//!   positions, begins above what its sender was answered, leaves out
//!   nothing an earlier batch of the same life held, and a position
//!   says the same record whenever it is shown.
//! - **The mark.** What a receiver answers never goes back, and is
//!   nothing it was not given.
//! - **The rows.** Once a sender is given an answer it holds no row of
//!   `outbox` at or below it, and when everything has come to rest no
//!   shard holds a record or a row for another.
//!
//! What was applied, and how often, only an actor can say. So a plan is
//! of one of two kinds. A **tied** plan has a world of its own
//! ([`TIED`]), whose actors count what reaches them: a `gather` ends
//! with `gap` at a message that is not the next of its sender, which is
//! one applied twice, left out or out of order, and says at the end how
//! many it took; a `hunter` or a `watcher` says how many `'EXIT'` or
//! `'DOWN'` it was sent, which is one when its prey is gone and none
//! while it is there. A **wild** plan has the world of [`sim`], with
//! Pids of every shard among its arguments: nothing is known of what
//! its actors come to, and the checks above and those of each replay
//! are what holds.
//!
//! [`Shard::persist`]: ravm_core::shard::Shard::persist
#![allow(dead_code)] // Each user takes a part of this.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ravm_core::channel::{self, Position};
use ravm_core::shard::{Config, Shard};
use ravm_core::store::{MemoryStore, rows};
use ravm_format::term::{Id, Term};

use super::sim::{self, Arg, Event, FUNCTIONS, NAMES, Replay, Rng};

/// The world of a tied plan.
pub const TIED: &str = r"
module w abi 1

; Sends To the numbers 1 to N, each in a turn of its own: a turn ends
; at a receive, and not at a yield (contract 05 §2.1).
func feed/2 export locals 3 stack 3
    INT 1
    STORE_LOCAL 2
loop:
    LOAD_LOCAL 2
    LOAD_LOCAL 1
    GT
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 2
    SEND
    LOAD_LOCAL 2
    INT 1
    ADD
    STORE_LOCAL 2
    INT 0
    RECEIVE @loop
    POP
    JUMP @loop
done:
    NIL
    RETURN
end

; Sends To the numbers 1 to N in one turn.
func burst/2 export locals 3 stack 3
    INT 1
    STORE_LOCAL 2
loop:
    LOAD_LOCAL 2
    LOAD_LOCAL 1
    GT
    JUMP_IF_TRUE @done
    LOAD_LOCAL 0
    LOAD_LOCAL 2
    SEND
    LOAD_LOCAL 2
    INT 1
    ADD
    STORE_LOCAL 2
    JUMP @loop
done:
    NIL
    RETURN
end

; Takes the numbers from Last + 1 on, each the next. Ends with
; {gap, Last, Number} at one that is not, and with {got, Last} at 0.
func gather/1 export locals 2 stack 3
loop:
    ATOM infinity
    RECEIVE @loop
    STORE_LOCAL 1
    LOAD_LOCAL 1
    INT 0
    EQ
    JUMP_IF_TRUE @out
    LOAD_LOCAL 1
    LOAD_LOCAL 0
    INT 1
    ADD
    EQ
    JUMP_IF_FALSE @gap
    LOAD_LOCAL 1
    STORE_LOCAL 0
    JUMP @loop
out:
    ATOM got
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    RAISE exit
gap:
    ATOM gap
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    MAKE_TUPLE 3
    RAISE exit
end

; Ends with the message that comes.
func prey/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    RAISE exit
none:
    NIL
    RETURN
end

; Counts what it is sent until a 0 comes, takes what comes after that
; uncounted, and ends with {saw, Count} at the next 0.
func count/1 export locals 1 stack 2
loop:
    ATOM infinity
    RECEIVE @loop
    INT 0
    EQ
    JUMP_IF_TRUE @still
    LOAD_LOCAL 0
    INT 1
    ADD
    STORE_LOCAL 0
    JUMP @loop
still:
    ATOM infinity
    RECEIVE @still
    INT 0
    EQ
    JUMP_IF_FALSE @still
    ATOM saw
    LOAD_LOCAL 0
    MAKE_TUPLE 2
    RAISE exit
end

; Traps exits, links with Prey and counts.
func hunter/1 export locals 1 stack 1
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    LINK
    INT 0
    TAIL_CALL count/1
end

; Monitors Prey and counts.
func watcher/1 export locals 1 stack 1
    LOAD_LOCAL 0
    MONITOR
    POP
    INT 0
    TAIL_CALL count/1
end

; Traps exits; links with Prey, unlinks and links again, each in a turn
; of its own; and counts. A yield ends no turn, and a receive would take
; a message that is to be counted: so it waits for nothing on a
; reference of its own, which no message has.
func fickle/1 export locals 1 stack 2
    ATOM true
    SET_TRAP_EXIT
    LOAD_LOCAL 0
    LINK
    MAKE_REF
    INT 0
    RECEIVE_REF @linked
    POP
linked:
    LOAD_LOCAL 0
    UNLINK
    MAKE_REF
    INT 0
    RECEIVE_REF @unlinked
    POP
unlinked:
    LOAD_LOCAL 0
    LINK
    INT 0
    TAIL_CALL count/1
end

; Monitors Prey, takes the monitor away and monitors again, each in a
; turn of its own as above; and counts.
func peeker/1 export locals 1 stack 3
    LOAD_LOCAL 0
    MONITOR
    MAKE_REF
    INT 0
    RECEIVE_REF @watched
    POP
watched:
    DEMONITOR
    MAKE_REF
    INT 0
    RECEIVE_REF @blind
    POP
blind:
    LOAD_LOCAL 0
    MONITOR
    POP
    INT 0
    TAIL_CALL count/1
end

; Sends Prey the exit signal `shot`.
func sniper/1 export locals 1 stack 2
    LOAD_LOCAL 0
    ATOM shot
    EXIT_SIGNAL
    NIL
    RETURN
end
";

/// How an actor of a tied plan is after its prey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Link,
    Monitor,
    /// Links, unlinks and links again.
    Fickle,
    /// Monitors, takes the monitor away and monitors again.
    Peek,
    /// Sends an exit signal and ends.
    Shoot,
}

impl How {
    fn function(self) -> &'static str {
        match self {
            Self::Link => "hunter",
            Self::Monitor => "watcher",
            Self::Fickle => "fickle",
            Self::Peek => "peeker",
            Self::Shoot => "sniper",
        }
    }

    /// The most it is sent of a prey that is gone: one for each time it
    /// linked or monitored, since one that is gone answers each.
    fn most(self) -> i64 {
        match self {
            Self::Fickle | Self::Peek => 2,
            _ => 1,
        }
    }
}

/// What is done to the shards and by the network between them. A shard
/// is named by its place in the plan, from 0; its index is one more.
#[derive(Debug, Clone)]
pub enum Step {
    /// An event of one shard.
    At(usize, Event),
    /// Ask this shard for the batch of one of its channels, the n-th of
    /// those it has, which is under way from then on.
    Fetch(usize, u64),
    /// Carry a batch: of the n-th channel that has one under way, the
    /// m-th. With `true` it stays under way and may be carried again.
    Carry(u64, u64, bool),
    /// Lose a batch that is under way.
    Lose(u64, u64),
    /// Give a sender an answer that is under way, in the same manner.
    Answer(u64, u64, bool),
    /// Lose an answer that is under way.
    Forget(u64, u64),
    /// Cut the network between two shards: until it is mended, every
    /// batch and every answer that is carried between them is lost.
    Cut(usize, usize),
    /// Mend the n-th cut.
    Mend(u64),
    /// A tied plan: a `gather` in the second shard and, in the first, a
    /// `feed` of this many numbers for it, or a `burst`; and whether
    /// each is durable.
    Pair {
        from: usize,
        to: usize,
        count: i64,
        burst: bool,
        durable: (bool, bool),
    },
    /// A tied plan: a `prey` in this shard.
    Prey(usize, bool),
    /// A tied plan: an actor in this shard that is after the n-th prey.
    Hunt {
        at: usize,
        how: How,
        durable: bool,
        prey: u64,
    },
    /// A tied plan: end the n-th of the preys and of those after them,
    /// by killing it or, a prey, by a message.
    End(u64, bool),
}

/// A plan: so many shards with this configuration, and what is done.
#[derive(Debug, Clone)]
pub struct Plan {
    pub shards: usize,
    pub config: Config,
    /// Whether the world is that of [`sim`], and not [`TIED`].
    pub wild: bool,
    pub steps: Vec<Step>,
}

/// How many batches, and how many answers, are under way in one channel
/// at most: the oldest is lost for one more.
const UNDER_WAY: usize = 6;
/// The serials a wild plan is about, in each shard.
const SERIALS: u64 = 12;
/// How often everything is carried when a run is brought to rest.
const ROUNDS: usize = 200;

fn shard_of(rng: &mut Rng, shards: usize) -> usize {
    usize::try_from(rng.below(shards as u64)).expect("few")
}

/// What the network does next, of any plan.
fn carried(rng: &mut Rng, shards: usize) -> Step {
    match rng.below(42) {
        // A cut holds for some forty steps of the network: what is sent
        // meanwhile waits, and is asked for again after it.
        40 => Step::Cut(shard_of(rng, shards), shard_of(rng, shards)),
        41 => Step::Mend(rng.next()),
        0..18 => Step::Fetch(shard_of(rng, shards), rng.next()),
        // The newest first as often as not: an older one is late then.
        18..27 => Step::Carry(rng.next(), rng.below(2) * u64::MAX, rng.below(3) == 0),
        27..30 => Step::Lose(rng.next(), rng.next()),
        30..38 => Step::Answer(rng.next(), rng.below(3), rng.below(4) == 0),
        _ => Step::Forget(rng.next(), rng.next()),
    }
}

/// The tied plan of `seed` for so many shards.
pub fn tied(seed: u64, shards: usize) -> Plan {
    let mut rng = Rng::new(seed ^ 0x7469_6564_2073_6869 ^ ((shards as u64) << 56));
    let config = Config {
        actor_slice: rng.pick(&[3, 40, 2_000]),
        // A record that is applied costs twelve reductions and more.
        shard_slice: rng.pick(&[40, 400, 150_000]),
        max_loaded: rng.pick(&[0, 2, usize::MAX]),
        passivate_after: rng.pick(&[0, u64::MAX]),
        ..Config::default()
    };
    let count = 80 + rng.below(160);
    let steps = (0..count)
        .map(|_| {
            let at = shard_of(&mut rng, shards);
            match rng.below(100) {
                0..8 => {
                    // One pair in six within one shard.
                    let to = if shards == 1 || rng.below(6) == 0 {
                        at
                    } else {
                        (at + 1 + shard_of(&mut rng, shards - 1)) % shards
                    };
                    Step::Pair {
                        from: at,
                        to,
                        count: 1 + rng.below(12).cast_signed(),
                        burst: rng.below(3) == 0,
                        durable: (rng.below(2) == 0, rng.below(2) == 0),
                    }
                }
                8..13 => Step::Prey(at, rng.below(2) == 0),
                13..22 => Step::Hunt {
                    at,
                    how: rng.pick(&[How::Link, How::Monitor, How::Fickle, How::Peek, How::Shoot]),
                    durable: rng.below(2) == 0,
                    prey: rng.next(),
                },
                22..26 => Step::End(rng.next(), rng.below(2) == 0),
                26..54 => Step::At(
                    at,
                    Event::Run(1 + u32::try_from(rng.below(12)).expect("few")),
                ),
                54..94 => carried(&mut rng, shards),
                94..96 => Step::At(at, Event::Crash),
                96..99 => Step::At(at, Event::Fail(rng.below(40))),
                _ => Step::At(at, Event::Advance(rng.below(20))),
            }
        })
        .collect();
    Plan {
        shards,
        config,
        wild: false,
        steps,
    }
}

fn atom(name: &str) -> Term {
    Term::atom(name).expect("an atom")
}

/// A Pid of any shard of a wild plan.
fn anybody(rng: &mut Rng, shards: usize) -> Term {
    let shard = 1 + u32::try_from(rng.below(shards as u64)).expect("few");
    Term::Pid(Id::new(shard, 1 + rng.below(SERIALS)).expect("a serial"))
}

fn any(rng: &mut Rng, shards: usize) -> Term {
    match rng.below(8) {
        0 => atom("kill"),
        1 => atom("normal"),
        2 => atom(rng.pick(&["boom", "hello", "stop"])),
        3 => Term::Integer(rng.below(100).cast_signed() - 50),
        4 => Term::tuple(vec![anybody(rng, shards), atom("ping")]).expect("a tuple"),
        5 => Term::list(
            (0..rng.below(6))
                .map(|n| Term::Integer(n.cast_signed()))
                .collect(),
        ),
        6 => Term::binary(vec![7; usize::try_from(rng.below(200)).expect("a length")])
            .expect("a binary"),
        _ => anybody(rng, shards),
    }
}

fn argument(rng: &mut Rng, arg: Arg, shards: usize) -> Term {
    match arg {
        Arg::Pid => anybody(rng, shards),
        Arg::Count => Term::Integer(rng.below(40).cast_signed()),
        Arg::Large => Term::Integer(rng.below(3_000).cast_signed()),
        Arg::Time => Term::Integer(rng.below(60).cast_signed()),
        Arg::Name => atom(rng.pick(&NAMES)),
        Arg::Any => any(rng, shards),
    }
}

/// The wild plan of `seed` for so many shards: the configuration of
/// the seed's log of one shard, with the limits of a channel drawn too.
pub fn wild(seed: u64, shards: usize) -> Plan {
    let mut rng = Rng::new(seed ^ 0x7769_6c64_2073_6869 ^ ((shards as u64) << 56));
    let config = Config {
        max_outbox_messages: rng.pick(&[2, 10_000]),
        max_outbox_bytes: rng.pick(&[128, 8 << 20]),
        ..sim::generate(seed).config
    };
    let count = 40 + rng.below(110);
    let steps = (0..count)
        .map(|_| {
            let at = shard_of(&mut rng, shards);
            let event = match rng.below(100) {
                0..24 => {
                    let (function, arguments) = rng.pick(&FUNCTIONS);
                    let arguments: Vec<Term> = arguments
                        .iter()
                        .map(|arg| argument(&mut rng, *arg, shards))
                        .collect();
                    if rng.below(5) < 2 {
                        Event::Adopt(function, arguments)
                    } else {
                        Event::Spawn(function, arguments)
                    }
                }
                24..36 => Event::Send(1 + rng.below(SERIALS), any(&mut rng, shards)),
                36..52 => Event::Run(1 + u32::try_from(rng.below(20)).expect("few")),
                52..56 => Event::Advance(rng.below(40)),
                56..60 => Event::Kill(1 + rng.below(SERIALS)),
                60..62 => Event::Collect(1 + rng.below(SERIALS)),
                62..64 => Event::Register(rng.pick(&NAMES), 1 + rng.below(SERIALS)),
                64..66 => Event::Crash,
                66..68 => Event::Fail(rng.below(30)),
                _ => return carried(&mut rng, shards),
            };
            Step::At(at, event)
        })
        .collect();
    Plan {
        shards,
        config,
        wild: true,
        steps,
    }
}

/// What a run did, for the tests that say a plan does what it is for.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    /// Batches that were taken, of them those that had been taken
    /// before, those taken after one that went further, and those lost.
    pub carried: u64,
    pub twice: u64,
    pub late: u64,
    pub lost: u64,
    /// Answers that were taken, and those lost.
    pub answered: u64,
    pub forgotten: u64,
    /// Batches and answers that were carried into a cut.
    pub severed: u64,
    /// Shards that were lost.
    pub losses: u64,
    /// Gathers that had to have every number, and those that had some.
    pub whole: u64,
    pub partial: u64,
    /// Actors after a prey that was gone at the end, after one that was
    /// there, and exit signals that had to arrive.
    pub gone: u64,
    pub there: u64,
    pub shot: u64,
    /// Runs that came to rest, and actors that ended with `outbox_full`.
    pub rested: u64,
    pub full: u64,
}

struct Pair {
    feed: Id,
    gather: Id,
    count: i64,
    durable: bool,
    /// How many shards the feed's place had lost when it began.
    lives: usize,
}

struct Hunt {
    hunter: Id,
    how: How,
    prey: Id,
    durable: bool,
    lives: usize,
}

/// A channel: the place of the sender and of the receiver.
type Channel = (usize, usize);

/// Several shards and the network between them.
pub struct Net {
    pub shards: Vec<Replay>,
    stores: Vec<MemoryStore>,
    /// The batches under way, and the answers: by channel, oldest first.
    flights: BTreeMap<Channel, VecDeque<Vec<u8>>>,
    answers: BTreeMap<Channel, VecDeque<Position>>,
    /// The pairs of shards the network is cut between, the lower place
    /// first.
    cut: BTreeSet<Channel>,
    /// How many losses of each shard have been seen.
    lives: Vec<usize>,
    /// The positions a sender has shown of a channel in this life and
    /// was not answered for.
    shown: BTreeMap<Channel, BTreeSet<Position>>,
    /// What each position said when it was first shown.
    said: BTreeMap<(Channel, Position), u64>,
    /// The highest position a receiver was given, the mark it answered
    /// last, and the highest answer its sender took in this life.
    given: BTreeMap<Channel, Position>,
    marks: BTreeMap<Channel, Position>,
    acked: BTreeMap<Channel, Position>,
    /// The batches a receiver took, by what they hold.
    taken: BTreeSet<(Channel, u64)>,
    /// How far the exits of each shard have been looked at.
    looked: Vec<usize>,
    pairs: Vec<Pair>,
    preys: Vec<Id>,
    hunts: Vec<Hunt>,
    /// What each step of the network came to.
    pub sequence: Vec<u8>,
    pub tally: Tally,
}

fn place(shard: u32) -> usize {
    shard as usize - 1
}

fn index(place: usize) -> u32 {
    u32::try_from(place + 1).expect("few")
}

/// The n-th of `count` things.
fn nth(n: u64, count: usize) -> usize {
    usize::try_from(n % count as u64).expect("an index")
}

impl Net {
    /// The shards of `plan`, each over a store in memory of its own.
    pub fn new(plan: &Plan) -> Self {
        let source = if plan.wild { sim::WORLD } else { TIED };
        let config = plan.config;
        let (mut shards, mut stores) = (Vec::new(), Vec::new());
        for place in 0..plan.shards {
            let id = index(place);
            let store = MemoryStore::new();
            let mut replay = Replay::living(sim::memory(&store), move |store| {
                let (atoms, release) = sim::world_of(id, source);
                Shard::open(id, config, atoms, release, store)
            });
            replay.store = Some(store.clone());
            // The serials of a wild plan are those of the first actors.
            replay.follow = plan.wild;
            shards.push(replay);
            stores.push(store);
        }
        Self {
            shards,
            stores,
            cut: BTreeSet::new(),
            flights: BTreeMap::new(),
            answers: BTreeMap::new(),
            lives: vec![0; plan.shards],
            shown: BTreeMap::new(),
            said: BTreeMap::new(),
            given: BTreeMap::new(),
            marks: BTreeMap::new(),
            acked: BTreeMap::new(),
            taken: BTreeSet::new(),
            looked: vec![0; plan.shards],
            pairs: Vec::new(),
            preys: Vec::new(),
            hunts: Vec::new(),
            sequence: Vec::new(),
            tally: Tally::default(),
        }
    }

    fn note(&mut self, kind: u8, came_to: u64) {
        self.sequence.push(kind);
        self.sequence.extend_from_slice(&came_to.to_le_bytes());
    }

    /// The positions of the rows of `outbox` the shard at `from` holds
    /// for the one at `to`.
    fn rows(&self, (from, to): Channel) -> Vec<Position> {
        self.stores[from]
            .rows()
            .iter()
            .filter(|(table, _, _)| table == rows::OUTBOX)
            .filter_map(|(_, key, _)| rows::read_outbox(key))
            .filter(|(peer, _)| *peer == index(to))
            .map(|(_, position)| position)
            .collect()
    }

    /// What a host does after anything it did to the shard at `place`:
    /// it has the shard commit, and lets the answers out that the shard
    /// recorded, which are under way from then on. A shard that was
    /// lost has taken with it what it had not committed, and what its
    /// life had shown.
    fn after(&mut self, place: usize) {
        loop {
            let replay = &mut self.shards[place];
            if replay.lost() != self.lives[place] {
                self.tally.losses += (replay.lost() - self.lives[place]) as u64;
                self.lives[place] = replay.lost();
                replay.applied.clear();
                self.shown.retain(|(from, _), _| *from != place);
                self.acked.retain(|(from, _), _| *from != place);
            }
            if replay.shard.persist() {
                break;
            }
            // Not settled: the answers wait for the commit. Or the store
            // failed, and the next shard is activated.
            if !replay.revive() {
                return;
            }
        }
        let applied = std::mem::take(&mut self.shards[place].applied);
        for (peer, mark) in applied {
            let channel = (place_of(peer), place);
            let last = self.marks.entry(channel).or_insert((0, 0));
            assert!(
                mark >= *last,
                "the mark of {channel:?} went back from {last:?} to {mark:?}"
            );
            *last = mark;
            let given = self.given.get(&channel).copied().unwrap_or((0, 0));
            assert!(
                mark <= given,
                "{channel:?} is answered up to {mark:?} and was given up to {given:?}"
            );
            let answers = self.answers.entry(channel).or_default();
            if answers.len() == UNDER_WAY {
                answers.pop_front();
            }
            answers.push_back(mark);
        }
        self.look(place);
    }

    /// Looks at the exits of the shard at `place` since the last time:
    /// none is a `gather` that was sent what was not the next.
    fn look(&mut self, place: usize) {
        let exits = &self.shards[place].exits;
        for (pid, reason) in &exits[self.looked[place].min(exits.len())..] {
            if let Some(Term::Tuple(parts)) = reason {
                assert!(
                    parts.elements().first() != Some(&atom("gap")),
                    "{pid:?} was sent what was not the next: {reason:?}"
                );
            }
        }
        self.looked[place] = exits.len();
    }

    /// Asks the shard at `from` for the batch of its channel to the
    /// shard `to`, and holds it against what the channel showed before.
    fn fetch(&mut self, from: usize, to: u32) -> Vec<u8> {
        let batch = self.shards[from]
            .shard
            .batch(to)
            .expect("a channel that may leave has a batch");
        let read = channel::read(&batch).expect("a shard gives a batch");
        assert_eq!((read.from, read.to), (index(from), to));
        let channel = (from, place(to));
        let positions: Vec<Position> = read.records.iter().map(|(position, _)| *position).collect();
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "the batch of {channel:?} is not in the order of its positions: {positions:?}"
        );
        let (first, last) = (positions[0], positions[positions.len() - 1]);
        if let Some(acked) = self.acked.get(&channel) {
            assert!(
                first > *acked,
                "the batch of {channel:?} begins at {first:?}, at or below the answer {acked:?}"
            );
        }
        let shown = self.shown.entry(channel).or_default();
        for position in shown.range(..=last) {
            assert!(
                positions.binary_search(position).is_ok(),
                "the batch of {channel:?} leaves out {position:?}, which was shown"
            );
        }
        shown.extend(&positions);
        for (position, range) in &read.records {
            let digest = sim::digest(&batch[range.clone()]);
            let said = *self.said.entry((channel, *position)).or_insert(digest);
            assert_eq!(
                said, digest,
                "{position:?} of {channel:?} says another record than before"
            );
        }
        batch
    }

    /// Gives the shard at `to` a batch of the one at `from`. Whether it
    /// was taken.
    fn deliver(&mut self, (from, to): Channel, batch: &[u8]) -> bool {
        let last = channel::read(batch)
            .expect("a batch")
            .records
            .last()
            .map(|(position, _)| *position)
            .expect("a record");
        let came_to = self.shards[to].come_to(&Event::Deliver(batch.to_vec()));
        self.note(2, came_to);
        let taken = match came_to {
            0 => true,
            // The shard has a batch, recovers or is lost: the batch is
            // held and given again.
            1 | 4 => false,
            other => panic!("a batch of a shard is refused: {other}"),
        };
        if taken {
            let given = self.given.entry((from, to)).or_insert((0, 0));
            // After one that went further, or the same once more.
            self.tally.late += u64::from(last < *given);
            self.tally.twice += u64::from(!self.taken.insert(((from, to), sim::digest(batch))));
            *given = (*given).max(last);
            self.tally.carried += 1;
        }
        self.after(to);
        taken
    }

    /// Gives the shard at `from` the answer of the one at `to`. Whether
    /// it was taken.
    fn answer(&mut self, (from, to): Channel, mark: Position) -> bool {
        let lives = self.shards[from].lost();
        let came_to = self.shards[from].come_to(&Event::Acked(index(to), mark));
        self.note(3, came_to);
        let taken = match came_to {
            0 => true,
            2 => false,
            other => panic!("the answer {mark:?} of {to} is refused: {other}"),
        };
        // If the shard was not lost with the answer in its transaction.
        if taken && self.shards[from].lost() == lives {
            let held = self.rows((from, to));
            assert!(
                held.iter().all(|position| *position > mark),
                "{:?} is answered up to {mark:?} and holds the rows {held:?}",
                (from, to)
            );
            if let Some(batch) = self.shards[from].shard.batch(index(to)) {
                let first = channel::read(&batch).expect("a batch").records[0].0;
                assert!(first > mark, "a record at or below the answer is held");
            }
            let acked = self.acked.entry((from, to)).or_insert((0, 0));
            *acked = (*acked).max(mark);
            if let Some(shown) = self.shown.get_mut(&(from, to)) {
                shown.retain(|position| *position > mark);
            }
            self.tally.answered += 1;
        }
        self.after(from);
        taken
    }

    /// Spawns `function` in the shard at `at`. `None` if the shard
    /// refused it.
    fn spawn(
        &mut self,
        at: usize,
        function: &'static str,
        arguments: Vec<Term>,
        durable: bool,
    ) -> Option<Id> {
        let event = if durable {
            Event::Adopt(function, arguments)
        } else {
            Event::Spawn(function, arguments)
        };
        let came_to = self.shards[at].come_to(&event);
        self.note(4, came_to);
        self.after(at);
        (came_to < u64::MAX - 2).then(|| Id::new(index(at), came_to).expect("a serial"))
    }

    /// Does `step`.
    pub fn apply(&mut self, step: &Step) {
        match step {
            Step::At(at, event) => {
                let came_to = self.shards[*at].come_to(event);
                self.note(0, came_to);
                self.after(*at);
            }
            Step::Fetch(from, which) => {
                let peers = self.shards[*from].shard.channels();
                if peers.is_empty() {
                    return self.note(1, 0);
                }
                let to = peers[nth(*which, peers.len())];
                let batch = self.fetch(*from, to);
                self.note(1, batch.len() as u64);
                let flights = self.flights.entry((*from, place(to))).or_default();
                // The same again is the one that is under way.
                if flights.contains(&batch) {
                    return;
                }
                if flights.len() == UNDER_WAY {
                    flights.pop_front();
                    self.tally.lost += 1;
                }
                flights.push_back(batch);
            }
            Step::Carry(which, at, keep) => {
                let Some((channel, at)) = under_way(&self.flights, *which, *at) else {
                    return self.note(2, u64::MAX);
                };
                if self.severed(channel) {
                    self.flights.get_mut(&channel).expect("found").remove(at);
                    self.tally.severed += 1;
                    return self.note(6, 0);
                }
                let batch = self.flights.get_mut(&channel).expect("found")[at].clone();
                let taken = self.deliver(channel, &batch);
                // After the shard was given it: a shard that was lost
                // takes nothing of the network with it.
                if taken && !keep {
                    let flights = self.flights.get_mut(&channel).expect("found");
                    if let Some(found) = flights.iter().position(|other| *other == batch) {
                        flights.remove(found);
                    }
                }
            }
            Step::Lose(which, at) => {
                if let Some((channel, at)) = under_way(&self.flights, *which, *at) {
                    self.flights.get_mut(&channel).expect("found").remove(at);
                    self.tally.lost += 1;
                }
                self.note(5, 0);
            }
            Step::Answer(which, at, keep) => {
                let Some((channel, at)) = under_way(&self.answers, *which, *at) else {
                    return self.note(3, u64::MAX);
                };
                if self.severed(channel) {
                    self.answers.get_mut(&channel).expect("found").remove(at);
                    self.tally.severed += 1;
                    return self.note(6, 1);
                }
                let mark = self.answers[&channel][at];
                if self.answer(channel, mark) && !keep {
                    let answers = self.answers.get_mut(&channel).expect("found");
                    if let Some(found) = answers.iter().position(|other| *other == mark) {
                        answers.remove(found);
                    }
                }
            }
            Step::Forget(which, at) => {
                if let Some((channel, at)) = under_way(&self.answers, *which, *at) {
                    self.answers.get_mut(&channel).expect("found").remove(at);
                    self.tally.forgotten += 1;
                }
                self.note(5, 1);
            }
            Step::Cut(one, other) => {
                let cut = one != other && self.cut.insert((*one.min(other), *one.max(other)));
                self.note(7, u64::from(cut));
            }
            Step::Mend(which) => {
                let mended = self
                    .cut
                    .iter()
                    .nth(nth(*which, self.cut.len().max(1)))
                    .copied();
                if let Some(pair) = mended {
                    self.cut.remove(&pair);
                }
                self.note(8, u64::from(mended.is_some()));
            }
            Step::Pair {
                from,
                to,
                count,
                burst,
                durable,
            } => {
                let Some(gather) = self.spawn(*to, "gather", vec![Term::Integer(0)], durable.1)
                else {
                    return;
                };
                let function = if *burst { "burst" } else { "feed" };
                let arguments = vec![Term::Pid(gather), Term::Integer(*count)];
                let lives = self.shards[*from].lost();
                if let Some(feed) = self.spawn(*from, function, arguments, durable.0) {
                    self.pairs.push(Pair {
                        feed,
                        gather,
                        count: *count,
                        durable: durable.0,
                        lives,
                    });
                }
            }
            Step::Prey(at, durable) => {
                if let Some(prey) = self.spawn(*at, "prey", vec![], *durable) {
                    self.preys.push(prey);
                }
            }
            Step::Hunt {
                at,
                how,
                durable,
                prey,
            } => {
                if self.preys.is_empty() {
                    return;
                }
                let prey = self.preys[nth(*prey, self.preys.len())];
                let lives = self.shards[*at].lost();
                if let Some(hunter) =
                    self.spawn(*at, how.function(), vec![Term::Pid(prey)], *durable)
                {
                    self.hunts.push(Hunt {
                        hunter,
                        how: *how,
                        prey,
                        durable: *durable,
                        lives,
                    });
                }
            }
            Step::End(which, kill) => {
                let counting = self.hunts.iter().filter(|hunt| hunt.how != How::Shoot);
                let all: Vec<(Id, bool)> = self
                    .preys
                    .iter()
                    .map(|prey| (*prey, true))
                    .chain(counting.map(|hunt| (hunt.hunter, false)))
                    .collect();
                if all.is_empty() {
                    return;
                }
                let (pid, prey) = all[nth(*which, all.len())];
                let serial = pid.serial.get();
                let event = if *kill || !prey {
                    Event::Kill(serial)
                } else {
                    Event::Send(serial, atom("stop"))
                };
                let at = place(pid.shard);
                let came_to = self.shards[at].come_to(&event);
                self.note(6, came_to);
                self.after(at);
            }
        }
    }

    /// Brings everything to rest: what is under way is lost, and then
    /// every shard runs until it has nothing to do, and every batch and
    /// answer is carried at once, until no shard holds a record for
    /// another. Whether it came to that.
    pub fn heal(&mut self) -> bool {
        self.cut.clear();
        self.flights.clear();
        self.answers.clear();
        for _ in 0..ROUNDS {
            for place in 0..self.shards.len() {
                if !self.shards[place].settle() {
                    return false;
                }
                self.after(place);
            }
            let mut moved = false;
            for (channel, marks) in std::mem::take(&mut self.answers) {
                for mark in marks {
                    self.answer(channel, mark);
                    moved = true;
                }
            }
            for from in 0..self.shards.len() {
                for to in self.shards[from].shard.channels() {
                    let batch = self.fetch(from, to);
                    self.deliver((from, place(to)), &batch);
                    moved = true;
                }
            }
            if !moved {
                return true;
            }
        }
        false
    }

    /// Whether the network is cut between the two shards of `channel`.
    fn severed(&self, (from, to): Channel) -> bool {
        self.cut.contains(&(from.min(to), from.max(to)))
    }

    /// No shard holds a record for another, in memory or in a row.
    fn drained(&self) {
        for (place, replay) in self.shards.iter().enumerate() {
            assert_eq!(replay.shard.channels(), [], "of the shard at {place}");
            let held: Vec<_> = self.stores[place]
                .rows()
                .into_iter()
                .filter(|(table, _, _)| table == rows::OUTBOX)
                .collect();
            assert!(held.is_empty(), "the shard at {place} holds {held:?}");
        }
    }

    fn alive(&self) -> BTreeSet<Id> {
        self.shards.iter().flat_map(Replay::alive).collect()
    }

    /// Sends the actor `pid` a 0 from outside.
    fn ask(&mut self, pid: Id) {
        let at = place(pid.shard);
        let came_to = self.shards[at].come_to(&Event::Send(pid.serial.get(), Term::Integer(0)));
        assert_eq!(came_to, 0, "{pid:?} is there and is not sent to");
        self.after(at);
    }

    /// The end of a tied plan: everything comes to rest, and every actor
    /// that counts says what it counted, which is held against what was
    /// done.
    fn conclude(&mut self) {
        // No shard is lost from here on: what an actor counted is asked
        // of the actors there are.
        for replay in &self.shards {
            replay.lives.as_ref().expect("lives").fuse.mend();
        }
        assert!(self.heal(), "the shards do not come to rest");
        let alive = self.alive();
        // Whether an actor that sends did all of it: it ended, and by
        // itself, and nothing of it was lost with a shard. An exit is
        // recorded before it is committed, but a durable actor is
        // committed when it is spawned from outside, and one whose exit
        // was lost ends again before the shards rest. An exit without a
        // reason is `normal` here: the limits are the defaults, and no
        // actor of this world comes near one.
        let ended: BTreeSet<Id> = self
            .shards
            .iter()
            .flat_map(|replay| replay.exits.iter())
            .filter(|(_, reason)| reason.is_none())
            .map(|(pid, _)| *pid)
            .collect();
        let did = |pid: Id, durable: bool, lives: usize| {
            ended.contains(&pid) && (durable || self.shards[place(pid.shard)].lost() == lives)
        };
        let shot: Vec<bool> = self
            .hunts
            .iter()
            .map(|hunt| hunt.how == How::Shoot && did(hunt.hunter, hunt.durable, hunt.lives))
            .collect();
        let whole: Vec<bool> = self
            .pairs
            .iter()
            .map(|pair| did(pair.feed, pair.durable, pair.lives))
            .collect();
        for (hunt, shot) in self.hunts.iter().zip(&shot) {
            if *shot {
                assert!(
                    !alive.contains(&hunt.prey),
                    "{:?} sent {:?} an exit signal, and it is there",
                    hunt.hunter,
                    hunt.prey
                );
                self.tally.shot += 1;
            }
        }
        // Those that count stop counting, so that what they then do to
        // each other is not counted: an actor that ends takes its prey
        // with it.
        let counting: Vec<Id> = self
            .hunts
            .iter()
            .filter(|hunt| hunt.how != How::Shoot && alive.contains(&hunt.hunter))
            .map(|hunt| hunt.hunter)
            .collect();
        for pid in &counting {
            self.ask(*pid);
        }
        assert!(self.heal(), "the shards do not come to rest");
        assert_eq!(self.alive(), alive, "an actor ended that was only asked");
        // And say what they counted.
        let before: Vec<usize> = self
            .shards
            .iter()
            .map(|replay| replay.exits.len())
            .collect();
        let gathers: Vec<Id> = self
            .pairs
            .iter()
            .map(|pair| pair.gather)
            .filter(|gather| alive.contains(gather))
            .collect();
        for pid in counting.iter().chain(&gathers) {
            self.ask(*pid);
        }
        for place in 0..self.shards.len() {
            assert!(self.shards[place].settle(), "a shard does not come to rest");
            self.after(place);
        }
        let said: BTreeMap<Id, Term> = self
            .shards
            .iter()
            .zip(before)
            .flat_map(|(replay, before)| replay.exits[before..].iter())
            .filter_map(|(pid, reason)| Some((*pid, reason.clone()?)))
            .collect();
        let counted = |pid: Id, word: &str| -> i64 {
            let said = said.get(&pid);
            match said.and_then(|said| match said {
                Term::Tuple(parts) => Some(parts.elements()),
                _ => None,
            }) {
                Some([name, Term::Integer(count)]) if *name == atom(word) => *count,
                _ => panic!("{pid:?} was asked and said {said:?}"),
            }
        };
        for (pair, whole) in self.pairs.iter().zip(whole) {
            if !alive.contains(&pair.gather) {
                continue;
            }
            let got = counted(pair.gather, "got");
            assert!(
                (0..=pair.count).contains(&got),
                "{:?} took {got} of {}",
                pair.gather,
                pair.count
            );
            if whole {
                assert_eq!(
                    got, pair.count,
                    "{:?} sent all it had to {:?}",
                    pair.feed, pair.gather
                );
                self.tally.whole += 1;
            } else {
                self.tally.partial += 1;
            }
        }
        for hunt in &self.hunts {
            if hunt.how == How::Shoot || !alive.contains(&hunt.hunter) {
                continue;
            }
            let saw = counted(hunt.hunter, "saw");
            if alive.contains(&hunt.prey) {
                assert_eq!(saw, 0, "{:?} is there, and {:?}", hunt.prey, hunt.hunter);
                self.tally.there += 1;
            } else {
                assert!(
                    (1..=hunt.how.most()).contains(&saw),
                    "{:?} is gone, and {:?} ({:?}) was told {saw} times",
                    hunt.prey,
                    hunt.hunter,
                    hunt.how
                );
                self.tally.gone += 1;
            }
        }
        assert!(self.heal(), "the shards do not come to rest");
        self.drained();
        self.tally.rested += 1;
        self.sequence.push(1);
    }

    /// The end of a wild plan: everything is carried until the shards
    /// rest, if they do.
    fn settle(&mut self) {
        let rested = self.heal();
        if rested {
            self.drained();
        }
        self.tally.rested += u64::from(rested);
        self.sequence.push(u8::from(rested));
    }
}

fn place_of(shard: u32) -> usize {
    place(shard)
}

/// The channel and the place in it that a step means: the n-th channel
/// that has something under way, and the m-th of what it has.
fn under_way<T>(
    all: &BTreeMap<Channel, VecDeque<T>>,
    which: u64,
    at: u64,
) -> Option<(Channel, usize)> {
    let busy: Vec<(&Channel, &VecDeque<T>)> =
        all.iter().filter(|(_, queue)| !queue.is_empty()).collect();
    if busy.is_empty() {
        return None;
    }
    let (channel, queue) = busy[nth(which, busy.len())];
    // The last of them for the greatest number.
    let at = if at == u64::MAX {
        queue.len() - 1
    } else {
        nth(at, queue.len())
    };
    Some((*channel, at))
}

/// Replays `plan` to its end.
pub fn run(plan: &Plan) -> Net {
    let mut net = Net::new(plan);
    for step in &plan.steps {
        net.apply(step);
    }
    if plan.wild {
        net.settle();
    } else {
        net.conclude();
    }
    net.tally.full = net.shards.iter().map(|replay| replay.ends[10]).sum();
    net
}

/// The commit sequence of a run: what the network's steps came to, and
/// then the commit sequence of each shard.
pub fn sequence(net: &Net) -> Vec<u8> {
    let mut all = net.sequence.clone();
    for replay in &net.shards {
        all.extend_from_slice(&(replay.sequence.len() as u64).to_le_bytes());
        all.extend_from_slice(&replay.sequence);
    }
    all
}
