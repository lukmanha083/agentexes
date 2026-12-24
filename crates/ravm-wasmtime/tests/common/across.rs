//! A plan of several shards (`net`) as hosts of the boundary can give
//! it: every shard is an instance behind the calls of contract 07, and
//! what the network carries is what the calls of contract 08 §10 give
//! and take.
//!
//! - A batch is asked of its sender with `ravm_channels` and
//!   `ravm_batch`, and given to its receiver with `ravm_deliver`.
//! - The answer is the record of `ravm_take`, and is given to the
//!   sender with `ravm_acked`.
//! - After everything a host gave a shard it ends the transaction
//!   (`ravm_persist`), and lets out only what `ravm_take` gave.
//!
//! **The Pid of another shard.** A host has no Pid to give (contract 07
//! §3.4), and an actor learns of one in a message. So the first comes
//! in a batch: of a shard that is this file's, the **herald**, whose
//! index is one above the last of the plan. An actor that is to be
//! started on a Pid is a stand-in that waits for a message, and the
//! herald sends it what it was to be started on. The herald is a sender
//! like any other: it holds its records until it is answered, and gives
//! them again to a shard that was lost with them.
//!
//! What is held here is little, since `ravm-core`'s `net` holds the
//! channels to account without the boundary: a mark does not go back, a
//! shard that names a channel has a batch for it, no `gather` of a tied
//! plan is sent what is not the next, and when a tied plan has come to
//! rest no shard names a channel. The rest is the commit sequence,
//! which the two sides of the boundary are compared by.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ravm_cf::runtime::Refusal;
use ravm_core::channel::{self, Position};
use ravm_core::shard::Config;
use ravm_core::store::{MemoryStore, Store};
use ravm_format::rtf::{Context, DecodeOptions, decode_document, encode_document};
use ravm_format::term::{Id, Term};

use super::net::{How, Plan, Step, TIED};
use super::sim::{self, Event};
use super::{Replay, STAND_INS, Side, assembled};

/// Actors that wait for what a host cannot give them.
pub const WAITING: &str = "
module t abi 1
const #{}
const #{durable => true}

; Spawns w:Function on the arguments that come as a message.
func later/1 export locals 2 stack 4
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 1
    ATOM w
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CONST 0
    SPAWN
    POP
none:
    NIL
    RETURN
end

; The same, with a durable actor.
func durably/1 export locals 2 stack 4
    ATOM infinity
    RECEIVE @none
    STORE_LOCAL 1
    ATOM w
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    CONST 1
    SPAWN
    POP
none:
    NIL
    RETURN
end

; Each is the function of the tied world of its name, on the Pid that
; comes as a message.
func feed/1 export locals 1 stack 2
    ATOM infinity
    RECEIVE @none
    LOAD_LOCAL 0
    TAIL_CALL_EXT w:feed/2
none:
    NIL
    RETURN
end

func burst/1 export locals 1 stack 2
    ATOM infinity
    RECEIVE @none
    LOAD_LOCAL 0
    TAIL_CALL_EXT w:burst/2
none:
    NIL
    RETURN
end

func hunter/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    TAIL_CALL_EXT w:hunter/1
none:
    NIL
    RETURN
end

func watcher/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    TAIL_CALL_EXT w:watcher/1
none:
    NIL
    RETURN
end

func fickle/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    TAIL_CALL_EXT w:fickle/1
none:
    NIL
    RETURN
end

func peeker/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    TAIL_CALL_EXT w:peeker/1
none:
    NIL
    RETURN
end

func sniper/0 export locals 0 stack 1
    ATOM infinity
    RECEIVE @none
    TAIL_CALL_EXT w:sniper/1
none:
    NIL
    RETURN
end
";

/// How many batches, and how many answers, are under way in one channel
/// at most: the oldest is lost for one more.
const UNDER_WAY: usize = 6;
/// How often everything is carried when a run is brought to rest.
const ROUNDS: usize = 200;

/// A channel: the place of the sender and of the receiver.
type Channel = (usize, usize);

fn index(place: usize) -> u32 {
    u32::try_from(place + 1).expect("few")
}

fn place(shard: u32) -> usize {
    shard as usize - 1
}

/// The n-th of `count` things.
fn nth(n: u64, count: usize) -> usize {
    usize::try_from(n % count as u64).expect("an index")
}

/// Whether a host cannot give `term`: it holds a Pid.
fn names_a_pid(term: &Term) -> bool {
    match term {
        Term::Pid(_) => true,
        Term::Tuple(tuple) => tuple.elements().iter().any(names_a_pid),
        Term::List(list) => list.elements().iter().any(names_a_pid),
        _ => false,
    }
}

/// What the herald has for one shard.
#[derive(Default)]
struct Herald {
    /// The number of its last record.
    last: u64,
    /// The records the shard has not answered.
    held: VecDeque<(Position, Vec<u8>)>,
    /// The life of the shard that was given them, if one was and has
    /// not answered.
    given: Option<u64>,
}

/// What a run did, for the tests that say a plan does what it is for.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    /// Batches of shards that were taken, and those refused as `busy`.
    pub carried: u64,
    pub busy: u64,
    /// Answers that were taken.
    pub answered: u64,
    /// Messages of the herald.
    pub heralded: u64,
    /// The numbers the gathers of a tied plan said they took.
    pub got: u64,
    /// Instances that were lost.
    pub losses: u64,
    /// Batches and answers that were carried into a cut.
    pub severed: u64,
    /// Whether everything came to rest.
    pub rested: bool,
}

/// Several shards behind the boundary and the network between them.
pub struct Net<'a> {
    pub shards: Vec<Replay<'a>>,
    wild: bool,
    heralds: Vec<Herald>,
    /// The batches under way, and the answers: by channel, oldest first.
    flights: BTreeMap<Channel, VecDeque<Vec<u8>>>,
    answers: BTreeMap<Channel, VecDeque<Position>>,
    /// The pairs of shards the network is cut between, the lower place
    /// first.
    cut: BTreeSet<Channel>,
    /// The mark each receiver answered last.
    marks: BTreeMap<Channel, Position>,
    gathers: Vec<Id>,
    preys: Vec<Id>,
    /// The actors after a prey that count.
    hunters: Vec<Id>,
    /// What each step of the network came to.
    pub sequence: Vec<u8>,
    pub tally: Tally,
}

impl<'a> Net<'a> {
    /// The shards of `plan` on `side`, each over the store that `open`
    /// gives for its place: how its lives find it, and the store itself
    /// if it is one in memory, which is then watched.
    pub fn new(
        side: Side<'a>,
        plan: &Plan,
        open: impl FnMut(usize) -> (Box<dyn FnMut() -> Box<dyn Store> + 'a>, Option<MemoryStore>),
    ) -> Self {
        let world = if plan.wild { sim::WORLD } else { TIED };
        let modules = assembled(&[world, STAND_INS, WAITING]);
        Self::with(side, plan.shards, plan.wild, plan.config, &modules, open)
    }

    /// As many shards with these module files, of a tied world unless
    /// `wild`.
    fn with(
        side: Side<'a>,
        count: usize,
        wild: bool,
        config: Config,
        modules: &[Vec<u8>],
        mut open: impl FnMut(usize) -> (Box<dyn FnMut() -> Box<dyn Store> + 'a>, Option<MemoryStore>),
    ) -> Self {
        let shards = (0..count)
            .map(|place| {
                let (open, watched) = open(place);
                Replay::shard(
                    side.of(index(place)),
                    index(place),
                    modules.to_vec(),
                    config,
                    watched.as_ref(),
                    open,
                )
            })
            .collect();
        Self {
            shards,
            wild,
            heralds: (0..count).map(|_| Herald::default()).collect(),
            flights: BTreeMap::new(),
            answers: BTreeMap::new(),
            cut: BTreeSet::new(),
            marks: BTreeMap::new(),
            gathers: Vec::new(),
            preys: Vec::new(),
            hunters: Vec::new(),
            sequence: Vec::new(),
            tally: Tally::default(),
        }
    }

    /// The shards of `plan` on `side`, over these stores in memory.
    pub fn in_memory(side: Side<'a>, plan: &Plan, stores: &[MemoryStore]) -> Self {
        Self::new(side, plan, |place| {
            let store = &stores[place];
            (Box::new(sim::memory(store)), Some(store.clone()))
        })
    }

    fn note(&mut self, kind: u8, came_to: u64) {
        self.sequence.push(kind);
        self.sequence.extend_from_slice(&came_to.to_le_bytes());
    }

    /// The index of the herald.
    fn herald(&self) -> u32 {
        index(self.shards.len())
    }

    /// What a host does after anything it did to the shard at `place`:
    /// it ends the transaction, lets the answers out that the shard
    /// gave, which are under way from then on, and gives the shard what
    /// the herald has for it.
    fn after(&mut self, place: usize) {
        self.shards[place].persist();
        let herald = self.herald();
        for (peer, mark) in std::mem::take(&mut self.shards[place].applied) {
            if peer == herald {
                let herald = &mut self.heralds[place];
                herald.held.retain(|(position, _)| *position > mark);
                herald.given = None;
                continue;
            }
            let channel = (self::place(peer), place);
            let last = self.marks.entry(channel).or_insert((0, 0));
            assert!(
                mark >= *last,
                "the mark of {channel:?} went back from {last:?} to {mark:?}"
            );
            *last = mark;
            let answers = self.answers.entry(channel).or_default();
            if answers.len() == UNDER_WAY {
                answers.pop_front();
            }
            answers.push_back(mark);
        }
        for reason in std::mem::take(&mut self.shards[place].reasons) {
            let options = DecodeOptions::new(Context::Storage, usize::MAX);
            let Ok(Term::Tuple(parts)) = &decode_document(&reason, &options) else {
                continue;
            };
            if self.wild {
                continue;
            }
            match parts.elements() {
                [name, Term::Integer(count)] if Term::atom("got").as_ref() == Some(name) => {
                    self.tally.got += count.cast_unsigned();
                }
                [name, ..] => assert!(
                    Term::atom("gap").as_ref() != Some(name),
                    "an actor of the shard at {place} was sent what was not the next: {:?}",
                    parts.elements()
                ),
                [] => {}
            }
        }
        // To the life that has them not: the one before took them with
        // it if it was lost.
        let lives = self.shards[place].lives;
        let herald = &self.heralds[place];
        if !herald.held.is_empty() && herald.given != Some(lives) {
            let mut batch = channel::head(self.herald(), index(place), herald.held.len());
            for (position, body) in &herald.held {
                channel::push(&mut batch, *position, body);
            }
            let code = self.shards[place].deliver(&batch);
            self.note(7, u64::from(code.cast_unsigned()));
            if code == 0 {
                self.heralds[place].given = Some(self.shards[place].lives);
            }
        }
    }

    /// Has the herald send the actor `serial` of the shard at `place`
    /// this message.
    fn tell(&mut self, place: usize, serial: u64, message: &Term) {
        let document = encode_document(message, Context::Channel, usize::MAX).expect("encodes");
        let herald = &mut self.heralds[place];
        herald.last += 1;
        herald
            .held
            .push_back(((1, herald.last), channel::message(serial, &document)));
        self.tally.heralded += 1;
    }

    /// Spawns `module:function` in the shard at `at`. `None` if the
    /// shard refused it.
    fn spawn(
        &mut self,
        at: usize,
        module: &str,
        function: &str,
        arguments: &[Term],
        durable: bool,
    ) -> Option<Id> {
        let serial = self.shards[at].spawn_as(module, function, arguments, durable)?;
        Some(Id::new(index(at), serial).expect("a serial"))
    }

    /// Spawns the stand-in `t:function` in the shard at `at`, which the
    /// herald sends `pid`.
    fn spawn_on(
        &mut self,
        at: usize,
        function: &str,
        pid: Id,
        arguments: &[Term],
        durable: bool,
    ) -> Option<Id> {
        let spawned = self.spawn(at, "t", function, arguments, durable);
        if let Some(spawned) = spawned {
            self.tell(at, spawned.serial.get(), &Term::Pid(pid));
        }
        self.after(at);
        spawned
    }

    /// An event of one shard, as its host can give it: what names a Pid
    /// comes through the herald.
    fn event(&mut self, at: usize, event: &Event) {
        match event {
            Event::Spawn(function, arguments) | Event::Adopt(function, arguments)
                if arguments.iter().any(names_a_pid) =>
            {
                let durable = matches!(event, Event::Adopt(..));
                let stand_in = if durable { "durably" } else { "later" };
                let name = Term::atom(function).expect("an atom");
                if let Some(spawned) = self.spawn(at, "t", stand_in, &[name], false) {
                    let arguments = Term::list(arguments.clone());
                    self.tell(at, spawned.serial.get(), &arguments);
                }
            }
            Event::Send(serial, message) if names_a_pid(message) => {
                let serial = self.shards[at].about(*serial);
                self.tell(at, serial, message);
            }
            event => self.shards[at].apply(event),
        }
        self.after(at);
    }

    /// Asks the shard at `from` for its batch for the shard `to`, which
    /// it named.
    fn fetch(&mut self, from: usize, to: u32) -> Vec<u8> {
        let batch = self.shards[from].batch(to);
        let read = channel::read(&batch).expect("a shard that names a channel has a batch for it");
        assert_eq!((read.from, read.to), (index(from), to));
        batch
    }

    /// Gives the shard at `to` a batch of the one at `from`. Whether it
    /// was taken.
    fn deliver(&mut self, (from, to): Channel, batch: &[u8]) -> bool {
        let code = self.shards[to].deliver(batch);
        self.note(2, u64::from(code.cast_unsigned()));
        let taken = code == 0;
        // The shard has a batch, recovers or is lost: the batch is held
        // and given again.
        assert!(
            taken || code == Refusal::Busy.code() || code == Refusal::Stopped.code(),
            "a batch of the shard at {from} is refused by the one at {to}: {code}"
        );
        self.tally.carried += u64::from(taken);
        self.tally.busy += u64::from(code == Refusal::Busy.code());
        self.after(to);
        taken
    }

    /// Gives the shard at `from` the answer of the one at `to`. Whether
    /// it was taken.
    fn answer(&mut self, (from, to): Channel, mark: Position) -> bool {
        let code = self.shards[from].acked(index(to), mark);
        self.note(3, u64::from(code.cast_unsigned()));
        let taken = code == 0;
        assert!(
            taken || code == Refusal::Stopped.code(),
            "the answer {mark:?} of the shard at {to} is refused: {code}"
        );
        self.tally.answered += u64::from(taken);
        self.after(from);
        taken
    }

    /// Does `step`.
    pub fn apply(&mut self, step: &Step) {
        match step {
            Step::At(at, event) => self.event(*at, event),
            Step::Fetch(from, which) => {
                let peers = self.shards[*from].channels();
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
                let batch = self.flights[&channel][at].clone();
                if self.deliver(channel, &batch) && !keep {
                    let flights = self.flights.get_mut(&channel).expect("found");
                    if let Some(found) = flights.iter().position(|other| *other == batch) {
                        flights.remove(found);
                    }
                }
            }
            Step::Lose(which, at) => {
                if let Some((channel, at)) = under_way(&self.flights, *which, *at) {
                    self.flights.get_mut(&channel).expect("found").remove(at);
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
                let gather = self.spawn(*to, "w", "gather", &[Term::Integer(0)], durable.1);
                self.after(*to);
                let Some(gather) = gather else {
                    return;
                };
                self.gathers.push(gather);
                let function = if *burst { "burst" } else { "feed" };
                self.spawn_on(*from, function, gather, &[Term::Integer(*count)], durable.0);
            }
            Step::Prey(at, durable) => {
                let prey = self.spawn(*at, "w", "prey", &[], *durable);
                self.after(*at);
                self.preys.extend(prey);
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
                let function = match how {
                    How::Link => "hunter",
                    How::Monitor => "watcher",
                    How::Fickle => "fickle",
                    How::Peek => "peeker",
                    How::Shoot => "sniper",
                };
                let hunter = self.spawn_on(*at, function, prey, &[], *durable);
                if *how != How::Shoot {
                    self.hunters.extend(hunter);
                }
            }
            // A host cannot kill an actor: a prey is sent what it ends
            // with, and another is left.
            Step::End(which, _) => {
                let count = self.preys.len() + self.hunters.len();
                if count == 0 {
                    return;
                }
                let Some(prey) = self.preys.get(nth(*which, count)).copied() else {
                    return self.note(6, u64::MAX);
                };
                let at = place(prey.shard);
                let code = self.shards[at].send(prey.serial.get(), &Term::Integer(1));
                self.note(6, u64::from(code.cast_unsigned()));
                self.after(at);
            }
        }
    }

    /// Whether the network is cut between the two shards of `channel`.
    fn severed(&self, (from, to): Channel) -> bool {
        self.cut.contains(&(from.min(to), from.max(to)))
    }

    /// Brings everything to rest: what is under way is lost, and then
    /// every shard runs until it has nothing to do, and every batch and
    /// answer is carried at once, until no shard has a batch for
    /// another and the herald is answered. Whether it came to that.
    fn heal(&mut self) -> bool {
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
            let mut moved = self.heralds.iter().any(|herald| !herald.held.is_empty());
            for (channel, marks) in std::mem::take(&mut self.answers) {
                for mark in marks {
                    self.answer(channel, mark);
                    moved = true;
                }
            }
            for from in 0..self.shards.len() {
                for to in self.shards[from].channels() {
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

    /// Sends each of these actors a 0 from outside.
    fn ask(&mut self, actors: &[Id]) {
        for pid in actors {
            let at = place(pid.shard);
            self.shards[at].send(pid.serial.get(), &Term::Integer(0));
            self.after(at);
        }
    }

    /// The end of a plan. Of a tied one everything comes to rest, with
    /// no shard lost from there on, and the actors that count say what
    /// they counted, which is part of the commit sequence; of a wild
    /// one everything is carried until the shards rest, if they do.
    pub fn finish(mut self) -> Self {
        if self.wild {
            self.tally.rested = self.heal();
        } else {
            for replay in &mut self.shards {
                replay.fuse.mend();
                replay.side.mended();
                replay.fuses.clear();
            }
            assert!(self.heal(), "the shards do not come to rest");
            // Those that count stop counting, and then say it.
            let hunters = self.hunters.clone();
            self.ask(&hunters);
            assert!(self.heal(), "the shards do not come to rest");
            let all = [hunters, self.gathers.clone()].concat();
            self.ask(&all);
            assert!(self.heal(), "the shards do not come to rest");
            for place in 0..self.shards.len() {
                let named = self.shards[place].channels();
                assert!(named.is_empty(), "the shard at {place} names {named:?}");
            }
            self.tally.rested = true;
        }
        self.sequence.push(u8::from(self.tally.rested));
        self.shards = self.shards.into_iter().map(Replay::finish).collect();
        self.tally.losses = self.shards.iter().map(|replay| replay.lives - 1).sum();
        self
    }

    /// The commit sequence of the run: what the network's steps came
    /// to, and then the commit sequence of each shard.
    pub fn sequence(&self) -> Vec<u8> {
        let mut all = self.sequence.clone();
        for replay in &self.shards {
            all.extend_from_slice(&(replay.sequence.len() as u64).to_le_bytes());
            all.extend_from_slice(&replay.sequence);
        }
        all
    }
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

/// How an actor ended: `how` of contract 07 §3.6, and the reason.
pub type End = (u8, Option<Vec<u8>>);

/// A case across two shards (`tests/suite/README.md`), on `side` over
/// two new stores in memory: the partner `module:partner/0` in the
/// second shard and, once that has come to rest, the stand-in `t:case/0`
/// in the first, which the herald sends the partner's Pid. With `lost`,
/// the second shard loses its memory when both have come to rest. The
/// run at its end, and how the actor of the case ended, if it did.
pub fn pair<'a>(
    side: Side<'a>,
    modules: &[Vec<u8>],
    (module, partner): (&str, &str),
    case: &str,
    lost: bool,
) -> (Net<'a>, Option<End>) {
    let stores = [MemoryStore::new(), MemoryStore::new()];
    let mut net = Net::with(side, 2, false, Config::default(), modules, |place| {
        let store = &stores[place];
        (Box::new(sim::memory(store)), Some(store.clone()))
    });
    let partner = net
        .spawn(1, module, partner, &[], false)
        .unwrap_or_else(|| panic!("{case}: no partner"));
    net.after(1);
    assert!(net.heal(), "{case}: the partner does not come to rest");
    let actor = net
        .spawn_on(0, case, partner, &[], false)
        .unwrap_or_else(|| panic!("{case}: no actor"));
    assert!(net.heal(), "{case}: the shards do not come to rest");
    if lost {
        net.shards[1].apply(&Event::Crash);
        net.after(1);
        assert!(net.heal(), "{case}: the shards do not come to rest");
    }
    let ended = net.shards[0]
        .ended
        .iter()
        .find(|(serial, ..)| *serial == actor.serial.get())
        .map(|(_, how, reason)| (*how, reason.clone()));
    (net.finish(), ended)
}

/// Replays `plan` to its end on `side`, over these stores in memory.
pub fn run<'a>(side: Side<'a>, plan: &Plan, stores: &[MemoryStore]) -> Net<'a> {
    let mut net = Net::in_memory(side, plan, stores);
    for step in &plan.steps {
        net.apply(step);
    }
    net.finish()
}
