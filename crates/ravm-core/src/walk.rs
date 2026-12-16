//! The operations behind the class W instructions of contract 04: those
//! whose work depends on the size of their operands.
//!
//! Each is a plain value holding the operation's progress, with a `run`
//! that works until it is done or the budget is spent, like the operations
//! of [`crate::ops`]. Each checks the budget before every piece of work, so
//! none runs longer than its budget allows, and each gives the same result
//! however its run is cut.
//!
//! An operation that builds one large object reserves its room first and
//! fills it a block at a time. While such an operation is unfinished
//! nothing else may be built in the arena. No operation fails once it has
//! begun to fill an object: operands are checked before.

use alloc::vec::Vec;
use core::cmp::Ordering;

use ravm_format::term::MAX_LENGTH;

use crate::arena::{Arena, BuildError, Partial, View};
use crate::atoms::AtomTable;
use crate::budget::{Budget, Step};
use crate::ops::{Compare, Corrupt};
use crate::word::{Kind, Word};

/// List cells passed for one reduction.
pub(crate) const CELLS_PER_REDUCTION: usize = 16;
/// Words put into an object for one reduction. Measured: writing a word
/// costs about a quarter of what a simple instruction does
/// (`docs/ravm/calibration.md`).
const WORDS_PER_REDUCTION: usize = 4;
/// The most words put into an object between two looks at the budget.
const BLOCK_WORDS: usize = 64;

/// How many of `missing` words to write now, charged to `budget`; `None`
/// if the budget is spent. Never more than the budget pays for.
fn block(missing: usize, budget: &mut Budget) -> Option<usize> {
    if budget.is_spent() {
        return None;
    }
    let paid = usize::try_from(budget.left())
        .unwrap_or(usize::MAX)
        .saturating_mul(WORDS_PER_REDUCTION);
    let count = missing.min(BLOCK_WORDS).min(paid);
    budget.charge(u64::try_from(count.div_ceil(WORDS_PER_REDUCTION)).unwrap_or(u64::MAX));
    Some(count)
}
/// Pairs numbered for one reduction when a sort begins.
const NUMBERS_PER_REDUCTION: usize = 256;
/// Entries of a map turned into list elements for one reduction.
const ENTRIES_PER_REDUCTION: usize = 3;

/// Why an operation did not give a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WalkError {
    /// An operand has the wrong type or value.
    BadArg,
    /// The result would exceed a limit of contract 01 §5.
    SystemLimit,
    /// The arena has no room for the result.
    HeapLimit,
    /// A word is not a term. Not possible for operands taken from a frame.
    Corrupt,
}

impl From<BuildError> for WalkError {
    fn from(error: BuildError) -> Self {
        match error {
            BuildError::HeapLimit => Self::HeapLimit,
            BuildError::SystemLimit => Self::SystemLimit,
            BuildError::BadArg | BuildError::AtomLimit => Self::Corrupt,
        }
    }
}

impl From<Corrupt> for WalkError {
    fn from(_: Corrupt) -> Self {
        Self::Corrupt
    }
}

type Walked<T> = Result<Step<T>, WalkError>;

/// A length as a header's length field. `SystemLimit` above 2³²−1.
fn length_field(length: usize) -> Result<u64, WalkError> {
    u64::try_from(length)
        .ok()
        .filter(|length| *length <= MAX_LENGTH)
        .ok_or(WalkError::SystemLimit)
}

// ---------------------------------------------------------------------------
// LENGTH
// ---------------------------------------------------------------------------

/// Counts the elements of a list.
#[derive(Debug, Clone)]
pub(crate) struct Length {
    rest: Word,
    count: u64,
}

impl Length {
    pub(crate) fn new(list: Word) -> Self {
        Self {
            rest: list,
            count: 0,
        }
    }

    /// `BadArg` if the operand is not a list or Nil.
    pub(crate) fn run(&mut self, arena: &Arena, budget: &mut Budget) -> Walked<u64> {
        loop {
            match arena.view(self.rest) {
                View::Nil => return Ok(Step::Done(self.count)),
                View::List { .. } => {}
                _ => return Err(WalkError::BadArg),
            }
            if budget.is_spent() {
                return Ok(Step::Paused);
            }
            budget.charge(1);
            for _ in 0..CELLS_PER_REDUCTION {
                let View::List { tail, .. } = arena.view(self.rest) else {
                    break;
                };
                self.rest = tail;
                self.count += 1;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Looking a key up
// ---------------------------------------------------------------------------

/// Finds a key in a map by binary search. Each comparison is charged by
/// what it compares, and a comparison of large keys can itself be cut.
#[derive(Debug, Clone)]
pub(crate) struct Search {
    map: Word,
    key: Word,
    low: usize,
    /// `None` until the first run has seen the map.
    high: Option<usize>,
    probe: Option<Compare>,
}

impl Search {
    pub(crate) fn new(map: Word, key: Word) -> Self {
        Self {
            map,
            key,
            low: 0,
            high: None,
            probe: None,
        }
    }

    /// The position of the key's entry, or as `Err` the position where its
    /// entry would go. `BadArg` if the first operand is not a map.
    pub(crate) fn run(
        &mut self,
        arena: &Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Walked<Result<usize, usize>> {
        let View::Map(map) = arena.view(self.map) else {
            return Err(WalkError::BadArg);
        };
        let mut high = self.high.unwrap_or(map.keys.len());
        self.high = Some(high);
        while self.low < high {
            let middle = self.low + (high - self.low) / 2;
            let other = *map.keys.get(middle).ok_or(WalkError::Corrupt)?;
            let mut compare = self
                .probe
                .take()
                .unwrap_or_else(|| Compare::new(self.key, other));
            match compare.run(arena, arena, atoms, budget)? {
                Step::Paused => {
                    self.probe = Some(compare);
                    return Ok(Step::Paused);
                }
                Step::Done(Ordering::Equal) => return Ok(Step::Done(Ok(middle))),
                Step::Done(Ordering::Less) => high = middle,
                Step::Done(Ordering::Greater) => self.low = middle + 1,
            }
            self.high = Some(high);
        }
        Ok(Step::Done(Err(self.low)))
    }
}

// ---------------------------------------------------------------------------
// MAP_PUT, MAP_REMOVE
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Change {
    /// A new entry at this position.
    Insert(usize),
    /// A new value for the entry at this position.
    Replace(usize),
    /// No entry at this position any more.
    Remove(usize),
}

#[derive(Debug, Clone, Copy)]
struct MapBuild {
    change: Change,
    /// Entries of the new map.
    entries: usize,
    object: Partial,
    /// Words of the new map already written.
    next: usize,
}

/// Makes a map that differs from another in one entry.
#[derive(Debug, Clone)]
pub(crate) struct MapEdit {
    search: Search,
    /// The value to put; `None` to remove the entry.
    value: Option<Word>,
    build: Option<MapBuild>,
}

impl MapEdit {
    pub(crate) fn put(map: Word, key: Word, value: Word) -> Self {
        Self {
            search: Search::new(map, key),
            value: Some(value),
            build: None,
        }
    }

    pub(crate) fn remove(map: Word, key: Word) -> Self {
        Self {
            search: Search::new(map, key),
            value: None,
            build: None,
        }
    }

    /// `BadArg` if the first operand is not a map; `SystemLimit` if the
    /// result would have more than 2³²−1 entries.
    pub(crate) fn run(
        &mut self,
        arena: &mut Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Walked<Word> {
        let map = self.search.map;
        let mut build = match self.build {
            Some(build) => build,
            None => {
                let Step::Done(found) = self.search.run(arena, atoms, budget)? else {
                    return Ok(Step::Paused);
                };
                let View::Map(old) = arena.view(map) else {
                    return Err(WalkError::BadArg);
                };
                let (change, entries) = match (found, self.value) {
                    (Ok(at), Some(_)) => (Change::Replace(at), old.keys.len()),
                    (Err(at), Some(_)) => (Change::Insert(at), old.keys.len() + 1),
                    (Ok(at), None) => (Change::Remove(at), old.keys.len() - 1),
                    // Nothing to remove: the map itself is the equal map.
                    (Err(_), None) => return Ok(Step::Done(map)),
                };
                // The words of the old map are terms already; the two new
                // ones are checked here, once.
                let new = [self.search.key, self.value.unwrap_or(Word::NIL)];
                if new
                    .iter()
                    .any(|word| matches!(arena.view(*word), View::Invalid))
                {
                    return Err(WalkError::Corrupt);
                }
                let object = arena.begin(Kind::Map, length_field(entries)?)?;
                MapBuild {
                    change,
                    entries,
                    object,
                    next: 0,
                }
            }
        };
        let result = loop {
            if build.object.missing() == 0 {
                break Step::Done(arena.finish(build.object)?);
            }
            let Some(count) = block(build.object.missing(), budget) else {
                break Step::Paused;
            };
            let mut block = [Word::NIL; BLOCK_WORDS];
            let View::Map(old) = arena.view(map) else {
                return Err(WalkError::Corrupt);
            };
            for (word, position) in block[..count].iter_mut().zip(build.next..) {
                // The keys come first, then the values in the same order.
                let (side, index, new) = if position < build.entries {
                    (old.keys, position, self.search.key)
                } else {
                    let value = self.value.unwrap_or(Word::NIL);
                    (old.values, position - build.entries, value)
                };
                let from = match build.change {
                    Change::Insert(at) if index == at => None,
                    Change::Insert(at) if index > at => Some(index - 1),
                    // The key found is equal to the new one and is kept.
                    Change::Replace(at) if index == at && position >= build.entries => None,
                    Change::Remove(at) if index >= at => Some(index + 1),
                    _ => Some(index),
                };
                *word = match from {
                    Some(from) => *side.get(from).ok_or(WalkError::Corrupt)?,
                    None => new,
                };
            }
            arena.extend_raw(&mut build.object, &block[..count])?;
            build.next += count;
        };
        self.build = Some(build);
        Ok(result)
    }
}

// ---------------------------------------------------------------------------
// MAKE_MAP
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Stage {
    /// Numbering the pairs: `next` are numbered.
    Number { next: usize },
    /// Merging runs of `width` pairs: the runs beginning at `left` and at
    /// `left + width`, read at `first` and `second`, written at `out`.
    Merge {
        width: usize,
        left: usize,
        first: usize,
        second: usize,
        out: usize,
    },
    /// Dropping every pair whose key equals the next one's: `read` pairs
    /// looked at, `kept` pairs kept.
    Dedupe { read: usize, kept: usize },
    /// Writing the map of `entries` entries.
    Build {
        entries: usize,
        object: Partial,
        next: usize,
    },
}

/// Makes a map from pairs in any order, of which some may have equal keys.
///
/// The pairs are sorted by key with a merge sort that keeps pairs of equal
/// keys in the order given, so that "the pair pushed later wins" is "the
/// last of each run of equal keys".
///
/// Besides the result, the sort needs eight bytes for each pair while it
/// runs, outside the arena: at most 256 KiB, since an instruction gives at
/// most 32,767 pairs. A comparison of nested keys has its own work stack,
/// as deep as the keys are (see [`Compare`]).
#[derive(Debug, Clone)]
pub(crate) struct MakeMap {
    stage: Option<Stage>,
    /// The pairs' numbers in the order reached so far.
    order: Vec<u32>,
    spare: Vec<u32>,
    probe: Option<Compare>,
}

impl MakeMap {
    pub(crate) fn new() -> Self {
        Self {
            stage: None,
            order: Vec::new(),
            spare: Vec::new(),
            probe: None,
        }
    }

    /// One comparison of the keys of pairs `a` and `b`, continued if it was
    /// cut.
    fn compare(
        &mut self,
        pairs: &[Word],
        a: usize,
        b: usize,
        arena: &Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Walked<Ordering> {
        let key = |position: usize| -> Result<Word, WalkError> {
            let pair = usize::try_from(*self.order.get(position).ok_or(WalkError::Corrupt)?)
                .map_err(|_| WalkError::Corrupt)?;
            pairs.get(2 * pair).copied().ok_or(WalkError::Corrupt)
        };
        let mut compare = match self.probe.take() {
            Some(compare) => compare,
            None => Compare::new(key(a)?, key(b)?),
        };
        let step = compare.run(arena, arena, atoms, budget)?;
        if matches!(step, Step::Paused) {
            self.probe = Some(compare);
        }
        Ok(step)
    }

    /// `pairs` is `k₀ v₀ k₁ v₁ …`, the same on every run.
    pub(crate) fn run(
        &mut self,
        pairs: &[Word],
        arena: &mut Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Walked<Word> {
        let count = pairs.len() / 2;
        let mut stage = match self.stage.take() {
            Some(stage) => stage,
            None => {
                u32::try_from(count).map_err(|_| WalkError::SystemLimit)?;
                self.order
                    .try_reserve_exact(count)
                    .map_err(|_| WalkError::HeapLimit)?;
                self.spare
                    .try_reserve_exact(count)
                    .map_err(|_| WalkError::HeapLimit)?;
                Stage::Number { next: 0 }
            }
        };
        let result = loop {
            match &mut stage {
                Stage::Number { next } => {
                    if *next >= count {
                        stage = Stage::Merge {
                            width: 1,
                            left: 0,
                            first: 0,
                            second: 1.min(count),
                            out: 0,
                        };
                        continue;
                    }
                    if budget.is_spent() {
                        break Step::Paused;
                    }
                    budget.charge(1);
                    let end = (*next + NUMBERS_PER_REDUCTION).min(count);
                    // `count` fits 32 bits, checked above.
                    self.order
                        .extend((*next..end).filter_map(|pair| u32::try_from(pair).ok()));
                    self.spare.resize(end, 0);
                    *next = end;
                }
                Stage::Merge {
                    width,
                    left,
                    first,
                    second,
                    out,
                } => {
                    if *width >= count {
                        stage = Stage::Dedupe { read: 0, kept: 0 };
                        continue;
                    }
                    if *left >= count {
                        // Every pair of runs is merged: the next round
                        // merges runs twice as long.
                        core::mem::swap(&mut self.order, &mut self.spare);
                        *width *= 2;
                        (*left, *first, *out) = (0, 0, 0);
                        *second = (*width).min(count);
                        continue;
                    }
                    let middle = (*left + *width).min(count);
                    let right = (*left + 2 * *width).min(count);
                    if *first < middle && *second < right {
                        let order =
                            match self.compare(pairs, *first, *second, arena, atoms, budget)? {
                                Step::Done(order) => order,
                                Step::Paused => break Step::Paused,
                            };
                        // On a tie the pair given earlier goes first.
                        let from = if order == Ordering::Greater {
                            second
                        } else {
                            first
                        };
                        self.spare[*out] = self.order[*from];
                        *from += 1;
                        *out += 1;
                    } else if *first < middle || *second < right {
                        // One run is used up: the rest of the other follows.
                        if budget.is_spent() {
                            break Step::Paused;
                        }
                        budget.charge(1);
                        let (from, end) = if *first < middle {
                            (first, middle)
                        } else {
                            (second, right)
                        };
                        let moved = (end - *from).min(CELLS_PER_REDUCTION);
                        self.spare[*out..*out + moved]
                            .copy_from_slice(&self.order[*from..*from + moved]);
                        *from += moved;
                        *out += moved;
                    } else {
                        *left = right;
                        *first = right;
                        *second = (right + *width).min(count);
                        *out = right;
                    }
                }
                Stage::Dedupe { read, kept } => {
                    if *read >= count {
                        let entries = *kept;
                        let object = arena.begin(Kind::Map, length_field(entries)?)?;
                        stage = Stage::Build {
                            entries,
                            object,
                            next: 0,
                        };
                        continue;
                    }
                    let equal_to_next = if *read + 1 < count {
                        match self.compare(pairs, *read, *read + 1, arena, atoms, budget)? {
                            Step::Done(order) => order == Ordering::Equal,
                            Step::Paused => break Step::Paused,
                        }
                    } else {
                        false
                    };
                    if !equal_to_next {
                        self.order[*kept] = self.order[*read];
                        *kept += 1;
                    }
                    *read += 1;
                }
                Stage::Build {
                    entries,
                    object,
                    next,
                } => {
                    if object.missing() == 0 {
                        break Step::Done(arena.finish(*object)?);
                    }
                    let Some(words) = block(object.missing(), budget) else {
                        break Step::Paused;
                    };
                    let mut block = [Word::NIL; BLOCK_WORDS];
                    for (word, position) in block[..words].iter_mut().zip(*next..) {
                        let (entry, part) = if position < *entries {
                            (position, 0)
                        } else {
                            (position - *entries, 1)
                        };
                        let pair =
                            usize::try_from(self.order[entry]).map_err(|_| WalkError::Corrupt)?;
                        *word = *pairs.get(2 * pair + part).ok_or(WalkError::Corrupt)?;
                    }
                    // Operands from the stack: terms already.
                    arena.extend_raw(object, &block[..words])?;
                    *next += words;
                }
            }
        };
        self.stage = Some(stage);
        Ok(result)
    }
}

// ---------------------------------------------------------------------------
// MAP_FROM_LIST
// ---------------------------------------------------------------------------

/// Makes a map from a list of `{key, value}` tuples. The list is walked
/// twice: once to check and count its elements, once to lay their keys
/// and values side by side. Then the map is made of them as `MAKE_MAP`
/// makes it of its operands, so a later pair wins here too.
///
/// The pairs lie outside the arena while the operation runs: sixteen
/// bytes for each, besides the eight of the sort. Their room is taken
/// once, when the count is known, so that it never grows and nothing is
/// moved.
#[derive(Debug, Clone)]
pub(crate) struct MapFromList {
    list: Word,
    /// What is left of the list in the pass that is under way.
    rest: Word,
    /// The elements counted by the first pass.
    count: usize,
    /// `k₀ v₀ k₁ v₁ …` of the elements the second pass has passed; `None`
    /// during the first.
    pairs: Option<Vec<Word>>,
    make: MakeMap,
}

impl MapFromList {
    pub(crate) fn new(list: Word) -> Self {
        Self {
            list,
            rest: list,
            count: 0,
            pairs: None,
            make: MakeMap::new(),
        }
    }

    fn pair(arena: &Arena, element: Word) -> Result<[Word; 2], WalkError> {
        match arena.view(element) {
            View::Tuple(&[key, value]) => Ok([key, value]),
            _ => Err(WalkError::BadArg),
        }
    }

    /// `BadArg` unless the operand is a list of tuples of two elements, or
    /// Nil; `SystemLimit` above 2³²−1 elements.
    pub(crate) fn run(
        &mut self,
        arena: &mut Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Walked<Word> {
        let mut pairs = match self.pairs.take() {
            Some(pairs) => pairs,
            None => loop {
                match arena.view(self.rest) {
                    View::Nil => {
                        length_field(self.count)?;
                        let words = self.count.checked_mul(2).ok_or(WalkError::SystemLimit)?;
                        let mut pairs = Vec::new();
                        pairs
                            .try_reserve_exact(words)
                            .map_err(|_| WalkError::HeapLimit)?;
                        self.rest = self.list;
                        break pairs;
                    }
                    View::List { .. } => {}
                    _ => return Err(WalkError::BadArg),
                }
                if budget.is_spent() {
                    return Ok(Step::Paused);
                }
                budget.charge(1);
                for _ in 0..CELLS_PER_REDUCTION {
                    let View::List { head, tail } = arena.view(self.rest) else {
                        break;
                    };
                    Self::pair(arena, head)?;
                    self.rest = tail;
                    self.count += 1;
                }
            },
        };
        while pairs.len() < 2 * self.count {
            if budget.is_spent() {
                self.pairs = Some(pairs);
                return Ok(Step::Paused);
            }
            budget.charge(1);
            for _ in 0..CELLS_PER_REDUCTION {
                if pairs.len() >= 2 * self.count {
                    break;
                }
                // The list the first pass counted.
                let View::List { head, tail } = arena.view(self.rest) else {
                    return Err(WalkError::Corrupt);
                };
                pairs.extend(Self::pair(arena, head)?);
                self.rest = tail;
            }
        }
        let step = self.make.run(&pairs, arena, atoms, budget);
        self.pairs = Some(pairs);
        step
    }
}

// ---------------------------------------------------------------------------
// MAP_TO_LIST
// ---------------------------------------------------------------------------

/// Makes the list of a map's entries as `{key, value}` tuples, ascending
/// by key. Built from the last entry, so that each step has the rest of
/// the list.
#[derive(Debug, Clone)]
pub(crate) struct MapToList {
    map: Word,
    /// Entries not yet in the list; `None` until the first run.
    left: Option<usize>,
    list: Word,
}

impl MapToList {
    pub(crate) fn new(map: Word) -> Self {
        Self {
            map,
            left: None,
            list: Word::NIL,
        }
    }

    /// `BadArg` if the operand is not a map.
    pub(crate) fn run(&mut self, arena: &mut Arena, budget: &mut Budget) -> Walked<Word> {
        let View::Map(map) = arena.view(self.map) else {
            return Err(WalkError::BadArg);
        };
        let mut left = self.left.unwrap_or(map.keys.len());
        self.left = Some(left);
        while left > 0 {
            if budget.is_spent() {
                return Ok(Step::Paused);
            }
            budget.charge(1);
            for _ in 0..ENTRIES_PER_REDUCTION.min(left) {
                let View::Map(map) = arena.view(self.map) else {
                    return Err(WalkError::Corrupt);
                };
                let entry = [map.keys[left - 1], map.values[left - 1]];
                let tuple = arena.tuple(&entry)?;
                self.list = arena.cons(tuple, self.list)?;
                left -= 1;
                self.left = Some(left);
            }
        }
        Ok(Step::Done(self.list))
    }
}

// ---------------------------------------------------------------------------
// BINARY_CONCAT, BINARY_SLICE
// ---------------------------------------------------------------------------

/// The lowest `bytes` bytes of `bits`.
fn low_bytes(bits: u64, bytes: usize) -> u64 {
    match bytes {
        0 => 0,
        1..=7 => bits & ((1 << (8 * bytes)) - 1),
        _ => bits,
    }
}

/// A stretch of a binary.
#[derive(Debug, Clone, Copy)]
struct Part {
    binary: Word,
    start: usize,
    len: usize,
}

impl Part {
    /// The words of the part's binary.
    fn words<'a>(&self, arena: &'a Arena) -> Result<&'a [Word], WalkError> {
        match arena.view(self.binary) {
            View::Binary(binary) => Ok(binary.words()),
            _ => Err(WalkError::Corrupt),
        }
    }

    /// Eight bytes of the binary, whose words are `words`, beginning
    /// `offset` bytes into the part, the first lowest. Bytes past the end
    /// of the binary are zero; bytes past the end of the part are whatever
    /// the binary has there.
    fn read(&self, words: &[Word], offset: usize) -> u64 {
        let word = |index: usize| words.get(index).map_or(0, |word| word.bits());
        let position = self.start + offset;
        let (index, shift) = (position / 8, 8 * (position % 8));
        if shift == 0 {
            word(index)
        } else {
            (word(index) >> shift) | (word(index + 1) << (64 - shift))
        }
    }
}

/// Makes a binary from one or two stretches of other binaries.
#[derive(Debug, Clone)]
pub(crate) struct Bytes {
    parts: [Part; 2],
    total: usize,
    /// The new binary and how many of its words are written.
    build: Option<(Partial, usize)>,
}

impl Bytes {
    /// The bytes of `first` followed by those of `second`. `BadArg` unless
    /// both are binaries; `SystemLimit` above 2³²−1 bytes.
    pub(crate) fn concat(arena: &Arena, first: Word, second: Word) -> Result<Self, WalkError> {
        let whole = |binary: Word| match arena.view(binary) {
            View::Binary(view) => Ok(Part {
                binary,
                start: 0,
                len: view.len(),
            }),
            _ => Err(WalkError::BadArg),
        };
        let parts = [whole(first)?, whole(second)?];
        let total = parts[0]
            .len
            .checked_add(parts[1].len)
            .ok_or(WalkError::SystemLimit)?;
        length_field(total)?;
        Ok(Self {
            parts,
            total,
            build: None,
        })
    }

    /// Bytes `start … start+len−1` of `binary`. `BadArg` unless `binary` is
    /// a binary and `start` and `len` are integers, not negative, with
    /// `start + len` at most its length.
    pub(crate) fn slice(
        arena: &Arena,
        binary: Word,
        start: Word,
        len: Word,
    ) -> Result<Self, WalkError> {
        let View::Binary(view) = arena.view(binary) else {
            return Err(WalkError::BadArg);
        };
        let size = |word: Word| match arena.view(word) {
            View::Integer(value) => usize::try_from(value).map_err(|_| WalkError::BadArg),
            _ => Err(WalkError::BadArg),
        };
        let (start, len) = (size(start)?, size(len)?);
        if start.checked_add(len).is_none_or(|end| end > view.len()) {
            return Err(WalkError::BadArg);
        }
        let part = Part { binary, start, len };
        let nothing = Part {
            binary,
            start: 0,
            len: 0,
        };
        Ok(Self {
            parts: [part, nothing],
            total: len,
            build: None,
        })
    }

    /// Word `index` of the new binary, from the words of the two parts'
    /// binaries.
    fn word(&self, sources: [&[Word]; 2], index: usize) -> Word {
        let offset = 8 * index;
        let [first, second] = &self.parts;
        let bits = if offset < first.len {
            let here = (first.len - offset).min(8);
            let mut bits = low_bytes(first.read(sources[0], offset), here);
            if here < 8 {
                // The word straddles the two parts.
                bits |= second.read(sources[1], 0) << (8 * here);
            }
            bits
        } else {
            second.read(sources[1], offset - first.len)
        };
        // Bytes of the last word past the length are zero.
        Word::raw(low_bytes(bits, self.total - offset))
    }

    pub(crate) fn run(&mut self, arena: &mut Arena, budget: &mut Budget) -> Walked<Word> {
        let (mut object, mut next) = match self.build {
            Some(build) => build,
            None => (arena.begin(Kind::Binary, length_field(self.total)?)?, 0),
        };
        let result = loop {
            if object.missing() == 0 {
                break Step::Done(arena.finish(object)?);
            }
            let Some(count) = block(object.missing(), budget) else {
                break Step::Paused;
            };
            let mut block = [Word::NIL; BLOCK_WORDS];
            let sources = [self.parts[0].words(arena)?, self.parts[1].words(arena)?];
            for (word, index) in block[..count].iter_mut().zip(next..) {
                *word = self.word(sources, index);
            }
            arena.extend_raw(&mut object, &block[..count])?;
            next += count;
        };
        self.build = Some((object, next));
        Ok(result)
    }
}

// ---------------------------------------------------------------------------
// BINARY_FROM_LIST
// ---------------------------------------------------------------------------

/// Makes a binary from a list of bytes. The list is walked twice: once to
/// check and count its elements, once to write them.
#[derive(Debug, Clone)]
pub(crate) struct FromList {
    list: Word,
    rest: Word,
    count: usize,
    build: Option<Partial>,
}

impl FromList {
    pub(crate) fn new(list: Word) -> Self {
        Self {
            list,
            rest: list,
            count: 0,
            build: None,
        }
    }

    fn byte(arena: &Arena, element: Word) -> Result<u8, WalkError> {
        match arena.view(element) {
            View::Integer(value) => u8::try_from(value).map_err(|_| WalkError::BadArg),
            _ => Err(WalkError::BadArg),
        }
    }

    /// `BadArg` unless the operand is a list of integers 0–255, or Nil;
    /// `SystemLimit` above 2³²−1 elements.
    pub(crate) fn run(&mut self, arena: &mut Arena, budget: &mut Budget) -> Walked<Word> {
        let mut object = match self.build {
            Some(object) => object,
            None => loop {
                match arena.view(self.rest) {
                    View::Nil => {
                        self.rest = self.list;
                        break arena.begin(Kind::Binary, length_field(self.count)?)?;
                    }
                    View::List { .. } => {}
                    _ => return Err(WalkError::BadArg),
                }
                if budget.is_spent() {
                    return Ok(Step::Paused);
                }
                budget.charge(1);
                for _ in 0..CELLS_PER_REDUCTION {
                    let View::List { head, tail } = arena.view(self.rest) else {
                        break;
                    };
                    Self::byte(arena, head)?;
                    self.rest = tail;
                    self.count += 1;
                }
            },
        };
        let result = loop {
            if object.missing() == 0 {
                break Step::Done(arena.finish(object)?);
            }
            let Some(count) = block(object.missing(), budget) else {
                break Step::Paused;
            };
            let mut block = [Word::NIL; BLOCK_WORDS];
            for word in &mut block[..count] {
                let mut bits = 0;
                for place in 0..8 {
                    let View::List { head, tail } = arena.view(self.rest) else {
                        break;
                    };
                    bits |= u64::from(Self::byte(arena, head)?) << (8 * place);
                    self.rest = tail;
                }
                *word = Word::raw(bits);
            }
            arena.extend_raw(&mut object, &block[..count])?;
        };
        self.build = Some(object);
        Ok(result)
    }
}
