//! The copying collector (specification §7.3, contract 01 §6.3).
//!
//! A collection copies what the roots can reach out of the *young* region
//! of an arena, the words at and above a floor, and puts the copies back in
//! its place, packed together. Words below the floor are the region from
//! before the current turn: they are neither moved nor written, and since
//! nothing old points to anything young they need not be read either. With
//! a floor of zero the whole arena is collected.
//!
//! It is Cheney's algorithm: copied objects wait in the new space in the
//! order they arrived, and a scan that follows behind copies what they
//! refer to. No stack is needed, however deep the terms are. An object that
//! has been copied leaves a forwarding word where it was, so everything
//! that refers to it is given the same copy and sharing is kept.
//!
//! A [`Collection`] works until it is done or the budget is spent. Until it
//! is done nothing may read or build terms in the arena, and the roots must
//! not change. The young region is destroyed as the collection goes; an
//! unfinished collection can be dropped only together with the whole young
//! region, which is what aborting a turn does.

use alloc::vec::Vec;

use crate::arena::Arena;
use crate::budget::{Budget, Step};
use crate::word::{Decoded, Kind, Word};

/// Roots looked at, or words scanned, for one reduction.
const TERMS_PER_REDUCTION: usize = 16;
/// Words of one object copied for one reduction.
const COPY_WORDS_PER_REDUCTION: usize = 64;
/// Words put back in the arena for one reduction.
const INSTALL_WORDS_PER_REDUCTION: usize = 256;

/// Why a collection could not be carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollectError {
    /// There is no memory for the copies.
    NoMemory,
    /// A root or a word of a live object is not a term.
    Corrupt,
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    /// Copying what the roots refer to: `usize` roots are done.
    Roots(usize),
    /// Copying what the copies refer to.
    Scan,
    /// Putting the copies in the place of the young region: `usize` words
    /// are back.
    Install(usize),
}

/// A collection in progress.
#[derive(Debug)]
pub(crate) struct Collection {
    floor: usize,
    /// The words taken for the copies and their marks when it began.
    reserved: usize,
    /// The copies. Word `i` will be word `floor + i` of the arena.
    to: Vec<Word>,
    /// One bit per word of `to`, set where an object begins.
    marks: Vec<u64>,
    phase: Phase,
    /// Words of `to` whose pointers are already new.
    scan: usize,
    /// Words after `scan` that are plain values, not terms.
    plain: usize,
    /// The rest of an object whose first word is copied: where it
    /// continues in the arena, and how many words are left.
    pending: Option<(usize, usize)>,
}

impl Collection {
    /// Begins a collection of the words of `arena` at and above `floor`.
    /// Room for the copies is taken now, so that it cannot run out later.
    pub(crate) fn new(arena: &Arena, floor: usize) -> Result<Self, CollectError> {
        let young = arena.used().saturating_sub(floor);
        let mut to = Vec::new();
        let mut marks = Vec::new();
        to.try_reserve_exact(young)
            .map_err(|_| CollectError::NoMemory)?;
        marks
            .try_reserve_exact(young.div_ceil(64))
            .map_err(|_| CollectError::NoMemory)?;
        Ok(Self {
            floor,
            reserved: young.saturating_add(young.div_ceil(64)),
            to,
            marks,
            phase: Phase::Roots(0),
            scan: 0,
            plain: 0,
            pending: None,
        })
    }

    /// The words taken for the copies and their marks.
    pub(crate) fn reserved(&self) -> usize {
        self.reserved
    }

    /// The word to use in place of `word`: the same word, unless it points
    /// to a young object, which is copied if it has not been yet.
    fn forward(&mut self, arena: &mut Arena, word: Word) -> Result<Word, CollectError> {
        let (index, list) = match word.decode() {
            Decoded::List(index) => (index, true),
            Decoded::Boxed(index) => (index, false),
            Decoded::Invalid | Decoded::Header(..) | Decoded::Forward(_) => {
                return Err(CollectError::Corrupt);
            }
            _ => return Ok(word),
        };
        let from = usize::try_from(index).map_err(|_| CollectError::Corrupt)?;
        if from < self.floor {
            return Ok(word);
        }
        let first = arena.raw(from).ok_or(CollectError::Corrupt)?;
        let new = if let Decoded::Forward(new) = first.decode() {
            new
        } else {
            let words = arena.extent(word).ok_or(CollectError::Corrupt)?;
            let at = self.to.len();
            let new = self
                .floor
                .checked_add(at)
                .and_then(|new| u64::try_from(new).ok())
                .ok_or(CollectError::Corrupt)?;
            let forwarding = Word::forward(new).ok_or(CollectError::Corrupt)?;
            if at / 64 >= self.marks.len() {
                self.marks.resize(at / 64 + 1, 0);
            }
            self.marks[at / 64] |= 1 << (at % 64);
            self.to.push(first);
            arena.set_raw(from, forwarding);
            self.pending = Some((from + 1, words - 1));
            new
        };
        let pointer = if list {
            Word::list(new)
        } else {
            Word::boxed(new)
        };
        pointer.ok_or(CollectError::Corrupt)
    }

    /// Works until the collection is done or `budget` is spent. `roots` are
    /// all the words outside the arena that refer into it; they are given
    /// their new values. Done, the result is how many young words are live.
    pub(crate) fn run(
        &mut self,
        arena: &mut Arena,
        roots: &mut [Word],
        budget: &mut Budget,
    ) -> Result<Step<usize>, CollectError> {
        loop {
            // An object is copied whole before anything else is, so that
            // its words are together.
            if let Some((from, left)) = self.pending {
                if left == 0 {
                    self.pending = None;
                } else {
                    if budget.is_spent() {
                        return Ok(Step::Paused);
                    }
                    budget.charge(1);
                    let count = left.min(COPY_WORDS_PER_REDUCTION);
                    let words = arena.raw_slice(from, count).ok_or(CollectError::Corrupt)?;
                    self.to.extend_from_slice(words);
                    // The marks grow with the copy, a word at most for each
                    // step, not all at once when the next object begins.
                    let covered = self.to.len().div_ceil(64);
                    if covered > self.marks.len() {
                        self.marks.resize(covered, 0);
                    }
                    self.pending = Some((from + count, left - count));
                }
                continue;
            }
            match self.phase {
                Phase::Roots(done) if done >= roots.len() => self.phase = Phase::Scan,
                Phase::Roots(mut done) => {
                    if budget.is_spent() {
                        return Ok(Step::Paused);
                    }
                    budget.charge(1);
                    for _ in 0..TERMS_PER_REDUCTION {
                        if done >= roots.len() || self.pending.is_some() {
                            break;
                        }
                        roots[done] = self.forward(arena, roots[done])?;
                        done += 1;
                    }
                    self.phase = Phase::Roots(done);
                }
                Phase::Scan if self.scan >= self.to.len() => {
                    arena.truncate(self.floor);
                    self.phase = Phase::Install(0);
                }
                Phase::Scan => {
                    if budget.is_spent() {
                        return Ok(Step::Paused);
                    }
                    budget.charge(1);
                    for _ in 0..TERMS_PER_REDUCTION {
                        if self.scan >= self.to.len() || self.pending.is_some() {
                            break;
                        }
                        if self.plain > 0 {
                            // The whole object is here: its plain words are
                            // passed in one step.
                            self.scan += self.plain;
                            self.plain = 0;
                            continue;
                        }
                        let word = self.to[self.scan];
                        if let Decoded::Header(kind, length) = word.decode() {
                            // The words of a tuple or a map are terms, and
                            // so are those of a closure after the first
                            // five; they are met one by one after this.
                            self.plain = match kind {
                                Kind::Tuple | Kind::Map => 0,
                                Kind::Closure => {
                                    kind.payload_words(0).ok_or(CollectError::Corrupt)?
                                }
                                _ => kind.payload_words(length).ok_or(CollectError::Corrupt)?,
                            };
                        } else {
                            self.to[self.scan] = self.forward(arena, word)?;
                        }
                        self.scan += 1;
                    }
                }
                Phase::Install(done) if done >= self.to.len() => {
                    return Ok(Step::Done(self.to.len()));
                }
                Phase::Install(done) => {
                    if budget.is_spent() {
                        return Ok(Step::Paused);
                    }
                    budget.charge(1);
                    let count = (self.to.len() - done).min(INSTALL_WORDS_PER_REDUCTION);
                    arena
                        .install(&self.to[done..done + count], &self.marks, done)
                        .ok_or(CollectError::NoMemory)?;
                    self.phase = Phase::Install(done + count);
                }
            }
        }
    }
}
