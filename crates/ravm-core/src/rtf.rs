//! RTF between bytes and an arena (contract 02, specification §5.4).
//!
//! [`Encode`] writes the document of a term of an arena; [`Decode`] builds
//! the term of a document in an arena. Both charge a [`Budget`] for their
//! work, in proportion to the bytes, and can stop and continue
//! (specification §9.4, contract 02 §7.3). They accept and reject exactly
//! what the one-call codec of [`ravm_format::rtf`] does, with the same
//! error for the same input.
//!
//! The decoder is a security boundary: its input may be chosen by an
//! attacker. It never panics and never recurses, reserves nothing for a
//! count the input cannot back, and leaves no trace of a document it
//! rejects: what it built is taken out of the arena again, and no atom of
//! the document is added to the shard's table (contract 02 §7).

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cmp::Ordering;

use ravm_format::rtf::{AtomTable as _, Context, DecodeError, VERSION};
use ravm_format::term::{Float, HASH_BYTES, Id, MAX_TUPLE_SIZE, TermType};
use ravm_format::wire::{self, Reader};

use crate::arena::{Arena, BuildError, Partial, View};
use crate::atoms::{AtomTable, Names, PENDING_BASE};
use crate::budget::{Budget, Step};
use crate::ops::Compare;
use crate::word::{Decoded, Kind, Word};

/// Reductions for a term's tag and fields, read or written: about twice
/// the work of a simple instruction (`calibration.md` §3).
const TERM: u64 = 2;
/// Reductions for noting an atom the table does not hold, when it is
/// first read, and again for adding it to the table at the end
/// (`calibration.md` §3).
const NEW_ATOM: u64 = 24;
/// Bytes of a binary or of an atom's name read or written for one
/// reduction.
const BYTES_PER_REDUCTION: usize = 32;
/// Words of a binary for one reduction.
const BINARY_WORDS_PER_REDUCTION: usize = BYTES_PER_REDUCTION / 8;
/// List cells counted, words put into an object, or atoms given their
/// index, for one reduction.
const WORDS_PER_REDUCTION: usize = 16;
/// The most words one step moves.
const BLOCK: usize = 64;
/// Words of a closure before its captured terms: the module hash and the
/// function index.
const FIXED_WORDS: usize = HASH_BYTES / 8 + 1;

/// How many units a step may handle with what is left of `budget`, at
/// `per_reduction` units for a reduction, and never fewer than
/// `per_reduction`: the step itself has been charged.
fn allowance(budget: Budget, per_reduction: usize) -> usize {
    usize::try_from(budget.left())
        .unwrap_or(usize::MAX)
        .saturating_add(1)
        .saturating_mul(per_reduction)
}

fn charge(budget: &mut Budget, units: usize, per_reduction: usize) {
    budget.charge(u64::try_from(units / per_reduction).unwrap_or(u64::MAX));
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

/// Why a term could not be encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EncodeError {
    /// The term contains a type the context forbids (contract 02 §5.1).
    /// `SEND` reports this as `badarg`.
    #[error("forbidden_type")]
    ForbiddenType,
    /// The encoding would exceed the size limit (contract 02 §6.3), or the
    /// memory for it could not be had. `SEND` reports this as
    /// `system_limit`.
    #[error("too_large")]
    TooLarge,
    /// The word is not a term of the arena. A defect in the caller or in
    /// the runtime, never something bytecode can cause.
    #[error("not a term")]
    NotATerm,
}

#[derive(Debug, Clone, Copy)]
enum Writing {
    /// Write this term.
    Visit(Word),
    /// Write the sub-terms of this tuple, closure or map from `next` on. A
    /// map's are its keys and values in turn.
    Parts { source: Word, next: usize },
    /// Count the cells of `list`: `count` have been counted, `rest` is what
    /// follows them.
    Count { list: Word, rest: Word, count: u64 },
    /// Write the elements of what is left of a list.
    Heads { rest: Word },
    /// Write the bytes of this binary from word `next` on.
    Bytes { source: Word, next: usize },
}

/// The encoding of a term of an arena.
///
/// The term is walked in encoding order and the first violation is
/// reported: [`EncodeError::ForbiddenType`] if a forbidden type's tag would
/// be written while the size is still within the limit,
/// [`EncodeError::TooLarge`] if the limit is passed first (contract 02
/// §5.1). The bytes are never more than the limit allows.
///
/// While an encoding is unfinished the arena must not change.
#[derive(Debug, Clone)]
pub struct Encode {
    context: Context,
    max_bytes: usize,
    out: Vec<u8>,
    /// Bytes of `out` that are not part of the term: the version byte.
    head: usize,
    tasks: Vec<Writing>,
    /// What a call gets after the encoding has ended.
    ended: Option<EncodeError>,
}

impl Encode {
    /// Prepares to encode `term` as a document for `context`: the version
    /// byte, then the term. `max_bytes` limits the term part, as every
    /// limit of contract 02 §6 does.
    #[must_use]
    pub fn document(term: Word, context: Context, max_bytes: usize) -> Self {
        Self {
            out: alloc::vec![VERSION],
            head: 1,
            ..Self::term(term, context, max_bytes)
        }
    }

    /// Prepares to encode `term` alone, without a version byte.
    #[must_use]
    pub fn term(term: Word, context: Context, max_bytes: usize) -> Self {
        Self {
            context,
            max_bytes,
            out: Vec::new(),
            head: 0,
            tasks: alloc::vec![Writing::Visit(term)],
            ended: None,
        }
    }

    /// Prepares to encode `term` alone, after the bytes of `out`.
    /// `max_bytes` limits `out` and the term together.
    #[must_use]
    pub(crate) fn onto(out: Vec<u8>, term: Word, context: Context, max_bytes: usize) -> Self {
        Self {
            out,
            ..Self::term(term, context, max_bytes)
        }
    }

    /// Bytes of the term that the limit still allows.
    fn room(&self) -> usize {
        self.max_bytes
            .saturating_sub(self.out.len().saturating_sub(self.head))
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        if bytes.len() > self.room() {
            return Err(EncodeError::TooLarge);
        }
        self.out
            .try_reserve(bytes.len())
            .map_err(|_| EncodeError::TooLarge)?;
        self.out.extend_from_slice(bytes);
        Ok(())
    }

    fn uleb(&mut self, value: u64) -> Result<(), EncodeError> {
        let (buffer, length) = wire::uleb(value);
        self.put(buffer.get(..length).unwrap_or(&buffer))
    }

    fn count32(&mut self, count: usize) -> Result<(), EncodeError> {
        let count = u32::try_from(count).map_err(|_| EncodeError::TooLarge)?;
        self.uleb(u64::from(count))
    }

    /// Encodes until the term is complete or `budget` is spent. `arena` is
    /// the arena of the term and `atoms` the table of its shard, the same
    /// on every call.
    ///
    /// After `Done` or an error the encoding has ended. Run again, it gives
    /// its error again, and [`EncodeError::NotATerm`] if it had none.
    pub fn run(
        &mut self,
        arena: &Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<Vec<u8>>, EncodeError> {
        if let Some(error) = self.ended {
            return Err(error);
        }
        let result = self.advance(arena, atoms, budget);
        match result {
            Ok(Step::Paused) => {}
            Ok(Step::Done(_)) => self.ended = Some(EncodeError::NotATerm),
            Err(error) => {
                self.ended = Some(error);
                self.out = Vec::new();
            }
        }
        result
    }

    fn advance(
        &mut self,
        arena: &Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<Vec<u8>>, EncodeError> {
        loop {
            let Some(task) = self.tasks.last_mut() else {
                return Ok(Step::Done(core::mem::take(&mut self.out)));
            };
            if budget.is_spent() {
                return Ok(Step::Paused);
            }
            match *task {
                // A term that has sub-terms pays half when it is met and
                // half when the last of them is written, so that leaving
                // many nested terms one after the other is paid for as it
                // is done.
                Writing::Visit(word) => {
                    budget.charge(TERM - 1);
                    self.tasks.pop();
                    self.visit(word, arena, atoms, budget)?;
                }
                Writing::Parts { source, next } => {
                    let part = match arena.view(source) {
                        View::Tuple(elements) => elements.get(next),
                        View::Closure(closure) => closure.captured.get(next),
                        View::Map(map) if next.is_multiple_of(2) => map.keys.get(next / 2),
                        View::Map(map) => map.values.get(next / 2),
                        _ => return Err(EncodeError::NotATerm),
                    };
                    match part.copied() {
                        Some(part) => {
                            *task = Writing::Parts {
                                source,
                                next: next + 1,
                            };
                            self.tasks.push(Writing::Visit(part));
                        }
                        None => {
                            budget.charge(1);
                            self.tasks.pop();
                        }
                    }
                }
                Writing::Count {
                    list,
                    mut rest,
                    mut count,
                } => {
                    budget.charge(1);
                    let cells = allowance(*budget, WORDS_PER_REDUCTION);
                    let mut walked = 0;
                    let whole = loop {
                        match arena.view(rest) {
                            View::Nil => break true,
                            View::List { .. } if walked == cells => break false,
                            View::List { tail, .. } => {
                                rest = tail;
                                count = count.saturating_add(1);
                                walked += 1;
                            }
                            _ => return Err(EncodeError::NotATerm),
                        }
                    };
                    charge(budget, walked, WORDS_PER_REDUCTION);
                    if whole {
                        *task = Writing::Heads { rest: list };
                        self.uleb(count)?;
                    } else {
                        *task = Writing::Count { list, rest, count };
                    }
                }
                Writing::Heads { rest } => match arena.view(rest) {
                    View::List { head, tail } => {
                        *task = Writing::Heads { rest: tail };
                        self.tasks.push(Writing::Visit(head));
                    }
                    _ => {
                        budget.charge(1);
                        self.tasks.pop();
                    }
                },
                Writing::Bytes { source, next } => {
                    budget.charge(1);
                    let View::Binary(binary) = arena.view(source) else {
                        return Err(EncodeError::NotATerm);
                    };
                    let words = binary.words().get(next..).ok_or(EncodeError::NotATerm)?;
                    let block = words
                        .len()
                        .min(allowance(*budget, BINARY_WORDS_PER_REDUCTION));
                    let done = next + block;
                    if done == binary.words().len() {
                        self.tasks.pop();
                    } else {
                        *task = Writing::Bytes { source, next: done };
                    }
                    // Room was checked and reserved for the whole binary
                    // when its length was written.
                    let mut left = binary.len().saturating_sub(next.saturating_mul(8));
                    for word in &words[..block] {
                        let bytes = word.bits().to_le_bytes();
                        let take = left.min(8);
                        self.out.extend_from_slice(&bytes[..take]);
                        left -= take;
                    }
                    charge(budget, block, BINARY_WORDS_PER_REDUCTION);
                }
            }
        }
    }

    /// Writes the tag and the fields of one term, and queues what follows
    /// them.
    fn visit(
        &mut self,
        word: Word,
        arena: &Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<(), EncodeError> {
        let view = arena.view(word);
        let ty = view.term_type().ok_or(EncodeError::NotATerm)?;
        // The tag is counted before the type is judged, so that the size
        // limit wins when both are broken at the same byte.
        self.put(&[ty.tag()])?;
        if !self.context.allows(ty) {
            return Err(EncodeError::ForbiddenType);
        }
        let has_parts = matches!(
            view,
            View::Tuple(_) | View::Map(_) | View::Closure(_) | View::List { .. }
        );
        if !has_parts {
            budget.charge(1);
        }
        let parts = Writing::Parts {
            source: word,
            next: 0,
        };
        match view {
            View::Integer(value) => self.uleb(wire::zigzag(value))?,
            View::Float(value) => self.put(&value.get().to_le_bytes())?,
            View::Atom(index) => {
                let name = atoms.name(index).ok_or(EncodeError::NotATerm)?.as_bytes();
                let length = u8::try_from(name.len()).map_err(|_| EncodeError::TooLarge)?;
                self.put(&[length])?;
                self.put(name)?;
                charge(budget, name.len(), BYTES_PER_REDUCTION);
            }
            View::Reference(id) | View::Pid(id) | View::Capability(id) => {
                self.uleb(u64::from(id.shard))?;
                self.uleb(id.serial.get())?;
            }
            View::Closure(closure) => {
                self.put(&closure.module())?;
                self.uleb(u64::from(closure.function))?;
                let count =
                    u8::try_from(closure.captured.len()).map_err(|_| EncodeError::TooLarge)?;
                self.put(&[count])?;
                self.tasks.push(parts);
            }
            View::Tuple(elements) => {
                self.count32(elements.len())?;
                self.tasks.push(parts);
            }
            View::Nil => {}
            // The count comes before the elements, and a list does not
            // know its length.
            View::List { .. } => self.tasks.push(Writing::Count {
                list: word,
                rest: word,
                count: 0,
            }),
            View::Map(map) => {
                self.count32(map.keys.len())?;
                self.tasks.push(parts);
            }
            View::Binary(binary) => {
                self.count32(binary.len())?;
                if binary.len() > self.room() {
                    return Err(EncodeError::TooLarge);
                }
                self.out
                    .try_reserve(binary.len())
                    .map_err(|_| EncodeError::TooLarge)?;
                if !binary.is_empty() {
                    self.tasks.push(Writing::Bytes {
                        source: word,
                        next: 0,
                    });
                }
            }
            View::Invalid => return Err(EncodeError::NotATerm),
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// Why a document gave no term.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DecodeFailure {
    /// The document is not one the context accepts (contract 02 §8).
    #[error("{0}")]
    Rejected(DecodeError),
    /// The term does not fit the arena, or the memory to decode it could
    /// not be had. Not a fault of the document (contract 02 §7.4).
    #[error("heap_limit")]
    HeapLimit,
    /// A defect in the caller or in the runtime: the input changed between
    /// calls, or the decoder was run again after it had ended.
    #[error("the decoder was misused")]
    Fault,
}

impl From<DecodeError> for DecodeFailure {
    fn from(error: DecodeError) -> Self {
        Self::Rejected(error)
    }
}

impl From<wire::ReadError> for DecodeFailure {
    fn from(error: wire::ReadError) -> Self {
        Self::Rejected(error.into())
    }
}

impl From<BuildError> for DecodeFailure {
    fn from(error: BuildError) -> Self {
        match error {
            BuildError::HeapLimit => Self::HeapLimit,
            BuildError::SystemLimit => Self::Rejected(DecodeError::OutOfRange),
            BuildError::BadArg | BuildError::AtomLimit => Self::Fault,
        }
    }
}

/// Memory for the decoder's own state that the platform cannot provide is
/// the same failure as an arena that is full.
fn reserve<T>(list: &mut Vec<T>, more: usize) -> Result<(), DecodeFailure> {
    list.try_reserve(more).map_err(|_| DecodeFailure::HeapLimit)
}

#[derive(Debug, Clone, Copy)]
enum Shape {
    Tuple,
    List,
    Map,
    /// Its fixed words are the topmost of `Decode::closures`.
    Closure,
}

/// A container whose head has been read and whose terms are arriving.
#[derive(Debug, Clone, Copy)]
struct Open {
    shape: Shape,
    /// Terms still to come.
    remaining: u64,
    /// Where its terms begin among the built ones.
    start: usize,
}

#[derive(Debug)]
enum Task {
    /// A term is complete: give it to the innermost open container.
    Deliver(Word),
    /// The term is a map key: it must come after the key before it.
    Key { compare: Compare, key: Word },
    /// Give the term to the innermost open container without a check.
    Add(Word),
    /// Move the built terms from `start` on into the object begun, `next`
    /// of them being there already. A map's are its keys and values in
    /// turn, and go in as all keys, then all values.
    Fill {
        object: Partial,
        map: bool,
        start: usize,
        next: usize,
    },
    /// Link the built terms from `start` on in front of `list`, the last
    /// one first.
    Cons { start: usize, list: Word },
    /// Move the bytes of the input from `next` to `end` into the binary
    /// begun.
    Bytes {
        object: Partial,
        next: usize,
        end: usize,
    },
    /// Look at the names others have added to the table since `seen`, for
    /// those of this document's new names that are among them.
    Scan,
    /// The document is accepted: add its new atoms to the table. `real`
    /// holds the indices of those added so far.
    Atoms { real: Vec<u32>, term: Word },
    /// Write the indices the new atoms were given over those they had
    /// while the document was being read, from patch `next` on.
    Patch {
        real: Vec<u32>,
        next: usize,
        term: Word,
    },
}

/// The table a decoder works with: one it may add to, or one that already
/// holds every atom of the document.
enum Table<'a> {
    Open(&'a mut AtomTable),
    Shut(&'a AtomTable),
}

impl core::ops::Deref for Table<'_> {
    type Target = AtomTable;

    fn deref(&self) -> &AtomTable {
        match self {
            Self::Open(table) => table,
            Self::Shut(table) => table,
        }
    }
}

/// The names of the atoms a decoder sees: those of the table, and those of
/// its document that the table does not hold yet.
struct Overlay<'a> {
    table: &'a AtomTable,
    pending: &'a [Box<str>],
}

impl Names for Overlay<'_> {
    fn name(&self, index: u32) -> Option<&str> {
        match index.checked_sub(PENDING_BASE) {
            Some(pending) => self
                .pending
                .get(usize::try_from(pending).ok()?)
                .map(|name| &**name),
            None => self.table.name(index),
        }
    }
}

/// The index of an atom the table does not hold yet, if `word` is one.
fn pending(word: Word) -> Option<usize> {
    match word.decode() {
        Decoded::Atom(index) => usize::try_from(index.checked_sub(PENDING_BASE)?).ok(),
        _ => None,
    }
}

/// A count of items, each at least `min_bytes` long, must fit in what is
/// left of the input (contract 02 §7.1).
fn fits(reader: &Reader<'_>, count: u64, min_bytes: u64) -> Result<(), DecodeError> {
    let remaining = u64::try_from(reader.remaining()).unwrap_or(u64::MAX);
    match count.checked_mul(min_bytes) {
        Some(needed) if needed <= remaining => Ok(()),
        _ => Err(DecodeError::Truncated),
    }
}

/// The decoding of a document into an arena.
///
/// Until it has ended, nothing else may be built in the arena and the
/// arena must not be collected: the decoder's state holds words of it, and
/// may have an object half built there. An atom of the document that the
/// table does not hold is given an index of its own while the document is
/// read; when the whole document has been accepted, and only then, the new
/// atoms are added to the table and the term is given their indices.
///
/// When it ends with an error, everything it built has been taken out of
/// the arena again, and the table is as it was. The one exception is a
/// table that others fill while the adding of an accepted document's atoms
/// is cut: that document ends with `atom_limit`, and the atoms added before
/// the cut stay.
#[derive(Debug)]
pub struct Decode {
    context: Context,
    max_bytes: usize,
    document: bool,
    /// The term is not the whole input: it begins at `position` and what
    /// follows it is not looked at.
    prefix: bool,
    started: bool,
    ended: bool,
    /// Bytes of the input read so far.
    position: usize,
    /// What the arena held when decoding began.
    floor: usize,
    open: Vec<Open>,
    built: Vec<Word>,
    /// The fixed words of the closures that are open, innermost last.
    closures: Vec<[Word; FIXED_WORDS]>,
    task: Option<Task>,
    /// Names of the atoms the table does not hold, in the order met.
    pending: Vec<Box<str>>,
    pending_index: BTreeMap<Box<str>, u32>,
    /// How many of them others are known to have added to the table since,
    /// and how many names of the table have been looked at to know it.
    registered: usize,
    seen: usize,
    /// Where in the arena a word stands that names a pending atom.
    patches: Vec<usize>,
}

impl Decode {
    /// Prepares to decode a document from `context`: a version byte, one
    /// term, and nothing after it. `max_bytes` limits the term part.
    #[must_use]
    pub fn document(context: Context, max_bytes: usize) -> Self {
        Self::new(context, max_bytes, true)
    }

    /// Prepares to decode one term that is the whole input, with no
    /// version byte: the form of a module constant (contract 03 §2.3).
    #[must_use]
    pub fn term(context: Context, max_bytes: usize) -> Self {
        Self::new(context, max_bytes, false)
    }

    /// Prepares to decode one term that begins at byte `position` of the
    /// input, with no version byte. Bytes after the term are left alone;
    /// [`Decode::position`] says where they begin.
    #[must_use]
    pub(crate) fn within_input(context: Context, position: usize) -> Self {
        Self {
            prefix: true,
            position,
            ..Self::new(context, usize::MAX, false)
        }
    }

    /// Bytes of the input read so far.
    #[must_use]
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    fn new(context: Context, max_bytes: usize, document: bool) -> Self {
        Self {
            context,
            max_bytes,
            document,
            prefix: false,
            started: false,
            ended: false,
            position: 0,
            floor: 0,
            open: Vec::new(),
            built: Vec::new(),
            closures: Vec::new(),
            task: None,
            pending: Vec::new(),
            pending_index: BTreeMap::new(),
            registered: 0,
            seen: 0,
            patches: Vec::new(),
        }
    }

    /// Decodes until the term is complete or `budget` is spent. `input`,
    /// `arena` and `atoms` must be the same on every call.
    ///
    /// After `Done` or an error the decoder has ended and is not run
    /// again.
    pub fn run(
        &mut self,
        input: &[u8],
        arena: &mut Arena,
        atoms: &mut AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<Word>, DecodeFailure> {
        self.run_on(input, arena, Table::Open(atoms), budget)
    }

    /// [`Decode::run`] for a document made in this shard, such as a message
    /// between two of its actors: the table holds every atom of it and is
    /// not changed. An atom it does not hold is a [`DecodeFailure::Fault`].
    pub(crate) fn run_known(
        &mut self,
        input: &[u8],
        arena: &mut Arena,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<Word>, DecodeFailure> {
        self.run_on(input, arena, Table::Shut(atoms), budget)
    }

    fn run_on(
        &mut self,
        input: &[u8],
        arena: &mut Arena,
        mut atoms: Table<'_>,
        budget: &mut Budget,
    ) -> Result<Step<Word>, DecodeFailure> {
        if self.ended {
            return Err(DecodeFailure::Fault);
        }
        let result = self.advance(input, arena, &mut atoms, budget);
        match result {
            Ok(Step::Paused) => {}
            Ok(Step::Done(_)) => self.ended = true,
            Err(_) => {
                self.ended = true;
                if self.started {
                    arena.truncate(self.floor);
                }
            }
        }
        result
    }

    fn advance(
        &mut self,
        input: &[u8],
        arena: &mut Arena,
        atoms: &mut Table<'_>,
        budget: &mut Budget,
    ) -> Result<Step<Word>, DecodeFailure> {
        if !self.started {
            // Decided from the length alone, before any byte is examined.
            let version = usize::from(self.document);
            if input.len().saturating_sub(version) > self.max_bytes {
                return Err(DecodeError::TooLarge.into());
            }
            if self.document {
                let version = input.first().ok_or(DecodeError::Truncated)?;
                if *version != VERSION {
                    return Err(DecodeError::BadVersion.into());
                }
                self.position = 1;
            }
            self.floor = arena.used();
            self.seen = atoms.len();
            self.started = true;
        }
        loop {
            // A term inside a longer input is one step of its reader's
            // work: passing it on when it is complete, which charges
            // nothing, does not wait for another slice.
            let free = self.prefix
                && match &self.task {
                    Some(Task::Deliver(_)) => true,
                    Some(Task::Atoms { .. }) => self.pending.is_empty(),
                    _ => false,
                };
            if !free && budget.is_spent() {
                return Ok(Step::Paused);
            }
            match self.task.take() {
                None => {
                    budget.charge(TERM);
                    self.head(input, arena, atoms, budget)?;
                }
                // Passing a finished term on is paid for by what made it.
                Some(Task::Deliver(word)) => self.deliver(word, input.len())?,
                Some(Task::Key { mut compare, key }) => {
                    let names = Overlay {
                        table: atoms,
                        pending: &self.pending,
                    };
                    let step = compare
                        .run(arena, arena, &names, budget)
                        .map_err(|_| DecodeFailure::Fault)?;
                    match step {
                        Step::Paused => {
                            self.task = Some(Task::Key { compare, key });
                            return Ok(Step::Paused);
                        }
                        Step::Done(Ordering::Less) => self.task = Some(Task::Add(key)),
                        Step::Done(_) => return Err(DecodeError::NonCanonical.into()),
                    }
                }
                Some(Task::Add(word)) => self.add(word, arena)?,
                Some(Task::Scan) => {
                    // Each name of the table is looked at once in a
                    // decoder's life.
                    let afforded = usize::try_from(budget.left()).unwrap_or(usize::MAX);
                    let end = atoms.len().min(self.seen.saturating_add(afforded.max(1)));
                    budget.charge(u64::try_from(end.saturating_sub(self.seen)).unwrap_or(u64::MAX));
                    for index in self.seen..end {
                        let ours = u32::try_from(index)
                            .ok()
                            .and_then(|index| atoms.name(index))
                            .is_some_and(|added| self.pending_index.contains_key(added));
                        if ours {
                            self.registered += 1;
                        }
                    }
                    self.seen = end;
                    if end < atoms.len() {
                        self.task = Some(Task::Scan);
                    }
                }
                Some(Task::Fill {
                    mut object,
                    map,
                    start,
                    next,
                }) => {
                    budget.charge(1);
                    let items = self.built.get(start..).ok_or(DecodeFailure::Fault)?;
                    let count = (items.len() - next)
                        .min(BLOCK)
                        .min(allowance(*budget, WORDS_PER_REDUCTION));
                    let pairs = items.len() / 2;
                    let mut block = [Word::NIL; BLOCK];
                    for (offset, slot) in block[..count].iter_mut().enumerate() {
                        let place = next + offset;
                        let source = match map {
                            false => place,
                            true if place < pairs => 2 * place,
                            true => 2 * (place - pairs) + 1,
                        };
                        *slot = items[source];
                    }
                    let block = &block[..count];
                    let at = arena.used();
                    arena.extend_terms(&mut object, block)?;
                    for (offset, word) in block.iter().enumerate() {
                        if pending(*word).is_some() {
                            reserve(&mut self.patches, 1)?;
                            self.patches.push(at + offset);
                        }
                    }
                    charge(budget, count, WORDS_PER_REDUCTION);
                    self.task = Some(if object.missing() == 0 {
                        self.built.truncate(start);
                        Task::Deliver(arena.finish(object)?)
                    } else {
                        Task::Fill {
                            object,
                            map,
                            start,
                            next: next + count,
                        }
                    });
                }
                Some(Task::Cons { start, list }) => {
                    if self.built.len() <= start {
                        self.task = Some(Task::Deliver(list));
                        continue;
                    }
                    budget.charge(1);
                    let head = self.built.pop().ok_or(DecodeFailure::Fault)?;
                    let at = arena.used();
                    let list = arena.cons(head, list)?;
                    if pending(head).is_some() {
                        reserve(&mut self.patches, 1)?;
                        self.patches.push(at);
                    }
                    self.task = Some(Task::Cons { start, list });
                }
                Some(Task::Bytes {
                    mut object,
                    next,
                    end,
                }) => {
                    budget.charge(1);
                    let bytes = input.get(next..end).ok_or(DecodeFailure::Fault)?;
                    let count = bytes
                        .len()
                        .div_ceil(8)
                        .min(BLOCK)
                        .min(allowance(*budget, BINARY_WORDS_PER_REDUCTION));
                    let mut block = [Word::NIL; BLOCK];
                    for (slot, chunk) in block[..count].iter_mut().zip(bytes.chunks(8)) {
                        let mut padded = [0; 8];
                        padded[..chunk.len()].copy_from_slice(chunk);
                        *slot = Word::raw(u64::from_le_bytes(padded));
                    }
                    arena.extend_raw(&mut object, &block[..count])?;
                    charge(budget, count, BINARY_WORDS_PER_REDUCTION);
                    self.task = Some(if object.missing() == 0 {
                        Task::Deliver(arena.finish(object)?)
                    } else {
                        Task::Bytes {
                            object,
                            next: next + count * 8,
                            end,
                        }
                    });
                }
                Some(Task::Atoms { mut real, term }) => {
                    if real.len() == self.pending.len() {
                        if real.is_empty() {
                            return Ok(Step::Done(term));
                        }
                        self.task = Some(Task::Patch {
                            real,
                            next: 0,
                            term,
                        });
                        continue;
                    }
                    if real.is_empty() {
                        // All of it before the first atom is added, so that
                        // memory cannot run out between two of them.
                        reserve(&mut real, self.pending.len())?;
                    }
                    let names = self.pending.get(real.len()..).unwrap_or_default();
                    let afforded = usize::try_from(budget.left() / NEW_ATOM).unwrap_or(usize::MAX);
                    let count = names.len().min(afforded.max(1));
                    budget.charge(NEW_ATOM.saturating_mul(count as u64));
                    for name in &names[..count] {
                        // There was room for every one of them when it was
                        // read. If others have filled the table since, the
                        // atoms added so far stay (contract 02 §7).
                        let Table::Open(table) = atoms else {
                            return Err(DecodeFailure::Fault);
                        };
                        real.push(table.intern(name).map_err(|_| DecodeError::AtomLimit)?);
                    }
                    self.task = Some(Task::Atoms { real, term });
                }
                Some(Task::Patch { real, next, term }) => {
                    budget.charge(1);
                    let given = |word: Word| {
                        let index = pending(word).and_then(|index| real.get(index));
                        index.copied().map(Word::atom)
                    };
                    let places = self.patches.get(next..).ok_or(DecodeFailure::Fault)?;
                    let count = places.len().min(allowance(*budget, WORDS_PER_REDUCTION));
                    for place in &places[..count] {
                        let word = arena.raw(*place).and_then(given);
                        arena.set_raw(*place, word.ok_or(DecodeFailure::Fault)?);
                    }
                    charge(budget, count, WORDS_PER_REDUCTION);
                    if count < places.len() {
                        self.task = Some(Task::Patch {
                            real,
                            next: next + count,
                            term,
                        });
                        continue;
                    }
                    // The term itself, if it is nothing but a new atom.
                    let term = match pending(term) {
                        Some(_) => given(term).ok_or(DecodeFailure::Fault)?,
                        None => term,
                    };
                    return Ok(Step::Done(term));
                }
            }
        }
    }

    /// Reads the tag and the fields of the next term.
    fn head(
        &mut self,
        input: &[u8],
        arena: &mut Arena,
        atoms: &Table<'_>,
        budget: &mut Budget,
    ) -> Result<(), DecodeFailure> {
        let mut reader = Reader::new(input.get(self.position..).ok_or(DecodeFailure::Fault)?);
        let tag = reader.u8()?;
        let ty = TermType::from_tag(tag).ok_or(DecodeError::BadTag)?;
        if !self.context.allows(ty) {
            return Err(DecodeError::ForbiddenType.into());
        }
        let whole = match ty {
            TermType::Integer => Some(arena.integer(wire::unzigzag(reader.uleb64()?))?),
            TermType::Float => {
                let value = f64::from_le_bytes(reader.array()?);
                let float = Float::new(value).ok_or(DecodeError::BadFloat)?;
                Some(arena.float(float)?)
            }
            TermType::Atom => {
                let length = reader.u8()?;
                if length == 0 {
                    return Err(DecodeError::BadAtom.into());
                }
                let bytes = reader.bytes(usize::from(length))?;
                let name = core::str::from_utf8(bytes).map_err(|_| DecodeError::BadAtom)?;
                let Some(index) = self.atom(name, atoms, budget)? else {
                    // Nothing was read: the term is read again.
                    return Ok(());
                };
                charge(budget, bytes.len(), BYTES_PER_REDUCTION);
                Some(Word::atom(index))
            }
            TermType::Reference | TermType::Pid | TermType::Capability => {
                let shard = reader.uleb32()?;
                let serial = reader.uleb64()?;
                let id = Id::new(shard, serial).ok_or(DecodeError::BadSerial)?;
                Some(match ty {
                    TermType::Reference => arena.reference(id)?,
                    TermType::Pid => arena.pid(id)?,
                    _ => arena.capability(id)?,
                })
            }
            TermType::Closure => {
                let module: [u8; HASH_BYTES] = reader.array()?;
                let function = reader.uleb32()?;
                let count = u64::from(reader.u8()?);
                fits(&reader, count, 1)?;
                if count == 0 {
                    Some(arena.closure(&module, function, &[])?)
                } else {
                    let mut fixed = [Word::raw(u64::from(function)); FIXED_WORDS];
                    for (word, bytes) in fixed.iter_mut().zip(module.as_chunks::<8>().0) {
                        *word = Word::raw(u64::from_le_bytes(*bytes));
                    }
                    reserve(&mut self.closures, 1)?;
                    self.closures.push(fixed);
                    self.begin(Shape::Closure, count, arena)?;
                    None
                }
            }
            TermType::Tuple => {
                let count = u64::from(reader.uleb32()?);
                if count > MAX_TUPLE_SIZE as u64 {
                    return Err(DecodeError::OutOfRange.into());
                }
                fits(&reader, count, 1)?;
                if count == 0 {
                    Some(arena.tuple(&[])?)
                } else {
                    self.begin(Shape::Tuple, count, arena)?;
                    None
                }
            }
            TermType::Nil => Some(Word::NIL),
            TermType::List => {
                let count = reader.uleb64()?;
                if count == 0 {
                    return Err(DecodeError::NonCanonical.into());
                }
                fits(&reader, count, 1)?;
                self.begin(Shape::List, count, arena)?;
                None
            }
            TermType::Map => {
                let pairs = u64::from(reader.uleb32()?);
                fits(&reader, pairs, 2)?;
                if pairs == 0 {
                    Some(arena.map_from_sorted(&[], &[])?)
                } else {
                    self.begin(Shape::Map, pairs * 2, arena)?;
                    None
                }
            }
            TermType::Binary => {
                let length = reader.uleb32()?;
                let bytes = usize::try_from(length).map_err(|_| DecodeError::Truncated)?;
                reader.bytes(bytes)?;
                let end = input.len() - reader.remaining();
                let object = arena.begin(Kind::Binary, u64::from(length))?;
                if bytes == 0 {
                    Some(arena.finish(object)?)
                } else {
                    self.task = Some(Task::Bytes {
                        object,
                        next: end - bytes,
                        end,
                    });
                    None
                }
            }
        };
        self.position = input.len() - reader.remaining();
        if let Some(word) = whole {
            self.task = Some(Task::Deliver(word));
        }
        Ok(())
    }

    /// The index of the atom `name`: the table's, or one of its own for an
    /// atom the table does not hold. `None` when [`Task::Scan`] has to run
    /// before that can be said.
    fn atom(
        &mut self,
        name: &str,
        atoms: &Table<'_>,
        budget: &mut Budget,
    ) -> Result<Option<u32>, DecodeFailure> {
        if let Some(index) = atoms.lookup(name) {
            return Ok(Some(index));
        }
        if let Table::Shut(_) = atoms {
            return Err(DecodeFailure::Fault);
        }
        // Outside input can never introduce an atom.
        if self.context == Context::External {
            return Err(DecodeError::UnknownAtom.into());
        }
        if let Some(index) = self.pending_index.get(name) {
            return Ok(Some(*index));
        }
        if self.unregistered() >= atoms.free_slots() {
            // Others may have added some of this document's names while it
            // was cut: those need no place any more. The names added since
            // are looked at first, and the atom is read again after that.
            if self.seen < atoms.len() {
                self.task = Some(Task::Scan);
                return Ok(None);
            }
            return Err(DecodeError::AtomLimit.into());
        }
        let index = u32::try_from(self.pending.len())
            .ok()
            .and_then(|index| index.checked_add(PENDING_BASE))
            .ok_or(DecodeError::AtomLimit)?;
        budget.charge(NEW_ATOM);
        reserve(&mut self.pending, 1)?;
        self.pending.push(name.into());
        self.pending_index.insert(name.into(), index);
        Ok(Some(index))
    }

    /// How many of the document's new names the table is not known to hold.
    fn unregistered(&self) -> usize {
        self.pending.len().saturating_sub(self.registered)
    }

    /// The decoder's own lists are held to the arena's limit too, so that
    /// what a document makes the shard hold is a fixed multiple of it and
    /// not of the document. A term that fits the arena is never refused
    /// here: every entry counted becomes at least a word of the term.
    fn within(&self, arena: &Arena) -> Result<(), DecodeFailure> {
        let held = self
            .built
            .len()
            .saturating_add(self.open.len())
            .saturating_add(self.closures.len().saturating_mul(FIXED_WORDS));
        if held < arena.limit() {
            Ok(())
        } else {
            Err(DecodeFailure::HeapLimit)
        }
    }

    /// Opens a container that will hold `count` terms, at least one.
    /// Nothing is reserved for `count`: memory grows only as terms arrive.
    fn begin(&mut self, shape: Shape, count: u64, arena: &Arena) -> Result<(), DecodeFailure> {
        self.within(arena)?;
        reserve(&mut self.open, 1)?;
        self.open.push(Open {
            shape,
            remaining: count,
            start: self.built.len(),
        });
        Ok(())
    }

    /// A term is complete. With nothing open it is the whole term, and
    /// must be the whole input.
    fn deliver(&mut self, word: Word, length: usize) -> Result<(), DecodeFailure> {
        let Some(top) = self.open.last() else {
            if !self.prefix && self.position != length {
                return Err(DecodeError::TrailingBytes.into());
            }
            self.task = Some(Task::Atoms {
                real: Vec::new(),
                term: word,
            });
            return Ok(());
        };
        // A map's terms are its keys and values in turn: every other one
        // is a key, and each key after the first is checked against the
        // one before it.
        let have = self.built.len() - top.start;
        let previous = match top.shape {
            Shape::Map if have.is_multiple_of(2) && have >= 2 => {
                self.built.get(top.start + have - 2)
            }
            _ => None,
        };
        self.task = Some(match previous {
            Some(previous) => Task::Key {
                compare: Compare::new(*previous, word),
                key: word,
            },
            None => Task::Add(word),
        });
        Ok(())
    }

    /// Gives a term to the innermost open container, and begins to build
    /// the container when that was its last.
    fn add(&mut self, word: Word, arena: &mut Arena) -> Result<(), DecodeFailure> {
        self.within(arena)?;
        reserve(&mut self.built, 1)?;
        self.built.push(word);
        let top = self.open.last_mut().ok_or(DecodeFailure::Fault)?;
        top.remaining -= 1;
        if top.remaining > 0 {
            return Ok(());
        }
        let Open { shape, start, .. } = self.open.pop().ok_or(DecodeFailure::Fault)?;
        let count = self.built.len() - start;
        let length = |count: usize| u64::try_from(count).map_err(|_| DecodeFailure::Fault);
        let fill = |object, map| Task::Fill {
            object,
            map,
            start,
            next: 0,
        };
        self.task = Some(match shape {
            Shape::Tuple => fill(arena.begin(Kind::Tuple, length(count)?)?, false),
            Shape::Map => fill(arena.begin(Kind::Map, length(count / 2)?)?, true),
            Shape::Closure => {
                let fixed = self.closures.pop().ok_or(DecodeFailure::Fault)?;
                let mut object = arena.begin(Kind::Closure, length(count)?)?;
                arena.extend_raw(&mut object, &fixed)?;
                fill(object, false)
            }
            Shape::List => Task::Cons {
                start,
                list: Word::NIL,
            },
        });
        Ok(())
    }
}
