//! An actor's memory (contract 01 §6, specification §7.1).
//!
//! An arena is an array of words, filled from the bottom and never written
//! twice: building a term only adds words, so a term can refer only to terms
//! that existed before it (contract 01 §4). A term is one [`Word`]; for
//! anything larger than a word, that word holds the index of an object in
//! the arena.
//!
//! The arena has a size limit. Reaching it is reported as
//! [`BuildError::HeapLimit`]; it is for the caller to collect and try again,
//! or to end the actor with `heap_limit`.

use alloc::vec::Vec;

use ravm_format::term::{
    Float, HASH_BYTES, Id, MAX_CAPTURED, MAX_LENGTH, MAX_TUPLE_SIZE, Term, TermType,
};

use crate::atoms::{AtomError, AtomTable};
use crate::word::{Decoded, Kind, Word};

/// Words of module hash in a closure.
const HASH_WORDS: usize = HASH_BYTES / 8;

/// Why a term could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BuildError {
    /// The arena's limit would be exceeded.
    #[error("heap_limit")]
    HeapLimit,
    /// The term would exceed a limit of contract 01 §5.
    #[error("system_limit")]
    SystemLimit,
    /// An operand has the wrong type, such as a list tail that is not a
    /// list.
    #[error("badarg")]
    BadArg,
    /// The shard's atom table is full, or an atom name is not valid.
    #[error("atom_limit")]
    AtomLimit,
}

impl From<AtomError> for BuildError {
    fn from(_: AtomError) -> Self {
        Self::AtomLimit
    }
}

/// The bytes of a binary, held eight to a word.
#[derive(Debug, Clone, Copy)]
pub struct BinaryView<'a> {
    words: &'a [Word],
    len: usize,
}

impl<'a> BinaryView<'a> {
    /// Length in bytes.
    #[must_use]
    pub fn len(self) -> usize {
        self.len
    }

    /// Whether the binary has no bytes.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    /// The byte at `index`, if there is one.
    #[must_use]
    pub fn get(self, index: usize) -> Option<u8> {
        if index >= self.len {
            return None;
        }
        let word = self.words.get(index / 8)?;
        Some(word.bits().to_le_bytes()[index % 8])
    }

    /// The bytes as whole words, eight to a word with the first byte
    /// lowest. Bytes of the last word past the length are zero.
    pub(crate) fn words(self) -> &'a [Word] {
        self.words
    }

    /// The bytes in order.
    pub fn iter(self) -> impl Iterator<Item = u8> + 'a {
        self.words
            .iter()
            .flat_map(|word| word.bits().to_le_bytes())
            .take(self.len)
    }
}

/// The entries of a map: keys in ascending order, and their values in the
/// same order.
#[derive(Debug, Clone, Copy)]
pub struct MapView<'a> {
    /// The keys, ascending.
    pub keys: &'a [Word],
    /// `values[i]` belongs to `keys[i]`.
    pub values: &'a [Word],
}

/// The parts of a closure.
#[derive(Debug, Clone, Copy)]
pub struct ClosureView<'a> {
    hash: &'a [Word],
    fixed: &'a [Word],
    /// Index of the function in its module.
    pub function: u32,
    /// The captured terms, first captured first.
    pub captured: &'a [Word],
}

impl<'a> ClosureView<'a> {
    /// The words before the captured terms: the hash and the function
    /// index, as they are stored.
    pub(crate) fn fixed_words(&self) -> &'a [Word] {
        self.fixed
    }

    /// The hash of the closure's module.
    #[must_use]
    pub fn module(&self) -> [u8; HASH_BYTES] {
        let mut hash = [0; HASH_BYTES];
        for (bytes, word) in hash.as_chunks_mut::<8>().0.iter_mut().zip(self.hash) {
            *bytes = word.bits().to_le_bytes();
        }
        hash
    }
}

/// A term, opened one level.
#[derive(Debug, Clone, Copy)]
pub enum View<'a> {
    /// An integer, however it is stored.
    Integer(i64),
    /// A float.
    Float(Float),
    /// An atom, by its index in the shard's atom table.
    Atom(u32),
    /// The empty list.
    Nil,
    /// A non-empty list.
    List {
        /// The first element.
        head: Word,
        /// The rest: a list or Nil.
        tail: Word,
    },
    /// A tuple's elements.
    Tuple(&'a [Word]),
    /// A map's entries.
    Map(MapView<'a>),
    /// A binary's bytes.
    Binary(BinaryView<'a>),
    /// A closure.
    Closure(ClosureView<'a>),
    /// A reference.
    Reference(Id),
    /// A Pid.
    Pid(Id),
    /// A capability.
    Capability(Id),
    /// Not a term: the word does not lead to the beginning of a well-formed
    /// object of this arena. Never the case for a word this arena returned
    /// (and that was not since truncated away).
    Invalid,
}

impl View<'_> {
    /// The type of the term; `None` for [`View::Invalid`].
    #[must_use]
    pub fn term_type(&self) -> Option<TermType> {
        Some(match self {
            Self::Integer(_) => TermType::Integer,
            Self::Float(_) => TermType::Float,
            Self::Atom(_) => TermType::Atom,
            Self::Nil => TermType::Nil,
            Self::List { .. } => TermType::List,
            Self::Tuple(_) => TermType::Tuple,
            Self::Map(_) => TermType::Map,
            Self::Binary(_) => TermType::Binary,
            Self::Closure(_) => TermType::Closure,
            Self::Reference(_) => TermType::Reference,
            Self::Pid(_) => TermType::Pid,
            Self::Capability(_) => TermType::Capability,
            Self::Invalid => return None,
        })
    }
}

/// A boxed object that is being built a block at a time
/// ([`Arena::begin`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Partial {
    index: u64,
    /// Payload words not yet added.
    missing: usize,
    /// What the arena's size will be when the object is complete.
    end: usize,
}

impl Partial {
    /// Payload words not yet added.
    pub(crate) fn missing(&self) -> usize {
        self.missing
    }
}

/// One actor's memory.
#[derive(Debug, Clone)]
pub struct Arena {
    words: Vec<Word>,
    /// One bit per word, set where an object begins: a header, or the head
    /// of a list cell. A pointer is followed only if its bit is set, so an
    /// index into the middle of an object is recognised however it was
    /// obtained. Not counted against `limit`.
    starts: Vec<u64>,
    limit: usize,
    shard: u32,
}

impl Arena {
    /// An empty arena for an actor of shard `shard`, holding at most
    /// `limit` words.
    #[must_use]
    pub fn new(shard: u32, limit: usize) -> Self {
        Self {
            words: Vec::new(),
            starts: Vec::new(),
            limit,
            shard,
        }
    }

    /// Words in use.
    #[must_use]
    pub fn used(&self) -> usize {
        self.words.len()
    }

    /// The most words the arena may hold.
    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Changes the most words the arena may hold. What it already holds
    /// stays, even if that is more.
    pub(crate) fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    /// The shard this arena's actor belongs to.
    #[must_use]
    pub fn shard(&self) -> u32 {
        self.shard
    }

    /// Makes room for an object of `count` words (at least one), marks
    /// where it begins and returns that index. The caller then adds exactly
    /// `count` words.
    fn reserve(&mut self, count: usize) -> Result<u64, BuildError> {
        let start = self.words.len();
        let end = start.checked_add(count).ok_or(BuildError::HeapLimit)?;
        if end > self.limit {
            return Err(BuildError::HeapLimit);
        }
        // Memory the platform cannot provide is the same failure.
        self.words
            .try_reserve(count)
            .map_err(|_| BuildError::HeapLimit)?;
        let slot = start / 64;
        // The marks are extended over the whole object now, so that their
        // cost belongs to the object they cover and is in proportion to it,
        // not to whatever is built after a large one.
        let last = end.saturating_sub(1).max(start) / 64;
        if last >= self.starts.len() {
            let missing = last + 1 - self.starts.len();
            self.starts
                .try_reserve(missing)
                .map_err(|_| BuildError::HeapLimit)?;
            self.starts.resize(last + 1, 0);
        }
        self.starts[slot] |= 1 << (start % 64);
        u64::try_from(start).map_err(|_| BuildError::HeapLimit)
    }

    /// Whether an object begins at `index`.
    fn is_start(&self, index: u64) -> bool {
        usize::try_from(index)
            .ok()
            .and_then(|index| Some((self.starts.get(index / 64)? >> (index % 64)) & 1 == 1))
            .unwrap_or(false)
    }

    /// The two words of the list cell at `index`, if one begins there.
    fn cell(&self, index: u64) -> Option<&[Word]> {
        let cell = self.slice(index, 2)?;
        // A header also begins an object, but a boxed one.
        (self.is_start(index) && !matches!(cell[0].decode(), Decoded::Header(..))).then_some(cell)
    }

    /// The kind, length field and payload of the boxed object at `index`,
    /// if one begins there.
    fn object(&self, index: u64) -> Option<(Kind, u64, &[Word])> {
        if !self.is_start(index) {
            return None;
        }
        let Decoded::Header(kind, length) = self.slice(index, 1)?[0].decode() else {
            return None;
        };
        let payload = self.slice(index.checked_add(1)?, kind.payload_words(length)?)?;
        Some((kind, length, payload))
    }

    /// Forgets everything built after the arena held `used` words. Words
    /// handed out since then must not be used again.
    pub(crate) fn truncate(&mut self, used: usize) {
        if used >= self.words.len() {
            return;
        }
        self.words.truncate(used);
        self.starts.truncate(used.div_ceil(64));
        if !used.is_multiple_of(64)
            && let Some(last) = self.starts.last_mut()
        {
            *last &= (1 << (used % 64)) - 1;
        }
    }

    // -- For the collector (`crate::gc`) ------------------------------------

    /// The word at `index`, whatever it is.
    pub(crate) fn raw(&self, index: usize) -> Option<Word> {
        self.words.get(index).copied()
    }

    /// `count` words from `index`, whatever they are.
    pub(crate) fn raw_slice(&self, index: usize, count: usize) -> Option<&[Word]> {
        self.words.get(index..index.checked_add(count)?)
    }

    /// Replaces the word at `index`. Only the collector does this, and only
    /// to leave a forwarding word in a region it is about to discard.
    pub(crate) fn set_raw(&mut self, index: usize, word: Word) {
        if let Some(slot) = self.words.get_mut(index) {
            *slot = word;
        }
    }

    /// How many words the object has that the pointer `word` names: two for
    /// a list cell, the header and what follows it for a boxed object.
    pub(crate) fn extent(&self, word: Word) -> Option<usize> {
        match word.decode() {
            Decoded::List(index) => self.cell(index).map(<[Word]>::len),
            Decoded::Boxed(index) => self.object(index).map(|(_, _, payload)| payload.len() + 1),
            _ => None,
        }
    }

    /// Adds `words` at the end as they are. Bit `first + i` of `marks` says
    /// whether an object begins at `words[i]`. The limit is not looked at:
    /// what a collection puts back is never more than it took away.
    pub(crate) fn install(&mut self, words: &[Word], marks: &[u64], first: usize) -> Option<()> {
        let start = self.words.len();
        let Some(last) = (start + words.len()).checked_sub(1) else {
            return Some(());
        };
        self.words.try_reserve(words.len()).ok()?;
        if last / 64 >= self.starts.len() {
            self.starts
                .try_reserve(last / 64 + 1 - self.starts.len())
                .ok()?;
            self.starts.resize(last / 64 + 1, 0);
        }
        self.words.extend_from_slice(words);
        for offset in 0..words.len() {
            let mark = first + offset;
            if marks
                .get(mark / 64)
                .is_some_and(|bits| (bits >> (mark % 64)) & 1 == 1)
            {
                self.starts[(start + offset) / 64] |= 1 << ((start + offset) % 64);
            }
        }
        Some(())
    }

    /// Checks that each of `operands` is a term that already exists in this
    /// arena: an immediate value, or a pointer to the beginning of an object
    /// of the right shape. This is what keeps terms finite trees (contract
    /// 01 §4): a new object can only refer to whole objects below itself, so
    /// nothing can refer to itself, even when the caller passes a word from
    /// another arena. Such a word is not always refused: an index carries no
    /// arena, so it may happen to name a whole object here.
    fn check(&self, operands: &[Word]) -> Result<(), BuildError> {
        let exists = |word: &Word| match word.decode() {
            Decoded::SmallInt(_) | Decoded::Atom(_) | Decoded::Nil | Decoded::LocalPid(_) => true,
            Decoded::Boxed(index) => self.object(index).is_some(),
            Decoded::List(index) => self.cell(index).is_some(),
            Decoded::Invalid | Decoded::Header(..) | Decoded::Forward(_) => false,
        };
        if operands.iter().all(exists) {
            Ok(())
        } else {
            Err(BuildError::BadArg)
        }
    }

    /// Adds an object: a header and the words after it.
    fn boxed(
        &mut self,
        kind: Kind,
        length: u64,
        payload: impl FnOnce(&mut Vec<Word>),
    ) -> Result<Word, BuildError> {
        let header = Word::header(kind, length).ok_or(BuildError::SystemLimit)?;
        let count = kind.payload_words(length).ok_or(BuildError::HeapLimit)?;
        let total = count.checked_add(1).ok_or(BuildError::HeapLimit)?;
        let index = self.reserve(total)?;
        let term = Word::boxed(index).ok_or(BuildError::HeapLimit)?;
        self.words.push(header);
        payload(&mut self.words);
        debug_assert_eq!(
            self.words.len() - total,
            usize::try_from(index).unwrap_or(usize::MAX)
        );
        Ok(term)
    }

    /// Begins a boxed object whose words are added a block at a time, so
    /// that building a large one can be spread over several slices. Room
    /// for the whole object is reserved now. Until it is finished nothing
    /// else may be built in this arena, and no word refers to it.
    pub(crate) fn begin(&mut self, kind: Kind, length: u64) -> Result<Partial, BuildError> {
        let header = Word::header(kind, length).ok_or(BuildError::SystemLimit)?;
        let count = kind.payload_words(length).ok_or(BuildError::HeapLimit)?;
        let total = count.checked_add(1).ok_or(BuildError::HeapLimit)?;
        let index = self.reserve(total)?;
        Word::boxed(index).ok_or(BuildError::HeapLimit)?;
        self.words.push(header);
        Ok(Partial {
            index,
            missing: count,
            end: self.words.len() + count,
        })
    }

    /// Adds `words` to an object begun with [`Arena::begin`]. They are
    /// plain values or terms the caller has already checked.
    pub(crate) fn extend_raw(
        &mut self,
        partial: &mut Partial,
        words: &[Word],
    ) -> Result<(), BuildError> {
        // The object must still be the last thing in the arena.
        let in_place = self.words.len().checked_add(partial.missing) == Some(partial.end);
        if !in_place || words.len() > partial.missing {
            return Err(BuildError::BadArg);
        }
        self.words.extend_from_slice(words);
        partial.missing -= words.len();
        Ok(())
    }

    /// Adds terms to an object begun with [`Arena::begin`]. `BadArg` if one
    /// of them is not a term of this arena.
    pub(crate) fn extend_terms(
        &mut self,
        partial: &mut Partial,
        terms: &[Word],
    ) -> Result<(), BuildError> {
        self.check(terms)?;
        self.extend_raw(partial, terms)
    }

    /// The finished object. `BadArg` if words are still missing.
    pub(crate) fn finish(&self, partial: Partial) -> Result<Word, BuildError> {
        if partial.missing != 0 || self.words.len() < partial.end {
            return Err(BuildError::BadArg);
        }
        Word::boxed(partial.index).ok_or(BuildError::HeapLimit)
    }

    /// An integer: in the word itself if it is small, boxed otherwise.
    pub fn integer(&mut self, value: i64) -> Result<Word, BuildError> {
        match Word::small_int(value) {
            Some(word) => Ok(word),
            None => self.boxed(Kind::Integer, 0, |words| {
                words.push(Word::raw(value.cast_unsigned()));
            }),
        }
    }

    /// A float.
    pub fn float(&mut self, value: Float) -> Result<Word, BuildError> {
        self.boxed(Kind::Float, 0, |words| {
            words.push(Word::raw(value.get().to_bits()))
        })
    }

    /// A tuple of `elements`. `SystemLimit` above 65,535 elements; `BadArg`
    /// if an element is not a term of this arena.
    pub fn tuple(&mut self, elements: &[Word]) -> Result<Word, BuildError> {
        if elements.len() > MAX_TUPLE_SIZE {
            return Err(BuildError::SystemLimit);
        }
        self.check(elements)?;
        let length = u64::try_from(elements.len()).map_err(|_| BuildError::SystemLimit)?;
        self.boxed(Kind::Tuple, length, |words| {
            words.extend_from_slice(elements)
        })
    }

    /// The list whose first element is `head` and whose rest is `tail`.
    /// `BadArg` unless `tail` is a list or Nil and both are terms of this
    /// arena.
    pub fn cons(&mut self, head: Word, tail: Word) -> Result<Word, BuildError> {
        if !matches!(tail.decode(), Decoded::List(_) | Decoded::Nil) {
            return Err(BuildError::BadArg);
        }
        self.check(&[head, tail])?;
        let index = self.reserve(2)?;
        let term = Word::list(index).ok_or(BuildError::HeapLimit)?;
        self.words.extend_from_slice(&[head, tail]);
        Ok(term)
    }

    /// A binary of `bytes`. `SystemLimit` above 2³²−1 bytes.
    pub fn binary(&mut self, bytes: &[u8]) -> Result<Word, BuildError> {
        let length = u64::try_from(bytes.len()).map_err(|_| BuildError::SystemLimit)?;
        if length > MAX_LENGTH {
            return Err(BuildError::SystemLimit);
        }
        self.boxed(Kind::Binary, length, |words| {
            words.extend(bytes.chunks(8).map(|chunk| {
                let mut padded = [0; 8];
                padded[..chunk.len()].copy_from_slice(chunk);
                Word::raw(u64::from_le_bytes(padded))
            }));
        })
    }

    /// A map of the given entries. The caller guarantees that `keys` is
    /// strictly ascending in the term order and as long as `values`; this
    /// module cannot compare terms itself.
    pub(crate) fn map_from_sorted(
        &mut self,
        keys: &[Word],
        values: &[Word],
    ) -> Result<Word, BuildError> {
        debug_assert_eq!(keys.len(), values.len());
        self.check(keys)?;
        self.check(values)?;
        let length = u64::try_from(keys.len()).map_err(|_| BuildError::SystemLimit)?;
        if length > MAX_LENGTH {
            return Err(BuildError::SystemLimit);
        }
        self.boxed(Kind::Map, length, |words| {
            words.extend_from_slice(keys);
            words.extend_from_slice(values);
        })
    }

    /// A closure over function `function` of the module with hash `module`.
    /// `SystemLimit` above 255 captured terms.
    pub fn closure(
        &mut self,
        module: &[u8; HASH_BYTES],
        function: u32,
        captured: &[Word],
    ) -> Result<Word, BuildError> {
        if captured.len() > MAX_CAPTURED {
            return Err(BuildError::SystemLimit);
        }
        self.check(captured)?;
        let length = u64::try_from(captured.len()).map_err(|_| BuildError::SystemLimit)?;
        self.boxed(Kind::Closure, length, |words| {
            words.extend(
                module
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|bytes| Word::raw(u64::from_le_bytes(*bytes))),
            );
            words.push(Word::raw(u64::from(function)));
            words.extend_from_slice(captured);
        })
    }

    fn identity(&mut self, kind: Kind, id: Id) -> Result<Word, BuildError> {
        self.boxed(kind, 0, |words| {
            words.extend_from_slice(&[Word::raw(u64::from(id.shard)), Word::raw(id.serial.get())]);
        })
    }

    /// A reference.
    pub fn reference(&mut self, id: Id) -> Result<Word, BuildError> {
        self.identity(Kind::Reference, id)
    }

    /// A Pid. One of this arena's shard is held in the word itself when its
    /// serial allows.
    pub fn pid(&mut self, id: Id) -> Result<Word, BuildError> {
        if id.shard == self.shard
            && let Some(word) = Word::local_pid(id.serial.get())
        {
            return Ok(word);
        }
        self.identity(Kind::Pid, id)
    }

    /// A capability.
    pub fn capability(&mut self, id: Id) -> Result<Word, BuildError> {
        self.identity(Kind::Capability, id)
    }

    fn slice(&self, start: u64, count: usize) -> Option<&[Word]> {
        let start = usize::try_from(start).ok()?;
        self.words.get(start..start.checked_add(count)?)
    }

    /// Opens `word` one level.
    #[must_use]
    pub fn view(&self, word: Word) -> View<'_> {
        self.try_view(word).unwrap_or(View::Invalid)
    }

    fn try_view(&self, word: Word) -> Option<View<'_>> {
        Some(match word.decode() {
            Decoded::SmallInt(value) => View::Integer(value),
            Decoded::Atom(index) => View::Atom(index),
            Decoded::Nil => View::Nil,
            Decoded::LocalPid(serial) => View::Pid(Id::new(self.shard, serial)?),
            Decoded::List(index) => {
                let cell = self.cell(index)?;
                View::List {
                    head: cell[0],
                    tail: cell[1],
                }
            }
            Decoded::Boxed(index) => {
                let (kind, length, payload) = self.object(index)?;
                let count = usize::try_from(length).ok()?;
                let identity = || {
                    let shard = u32::try_from(payload[0].bits()).ok()?;
                    Id::new(shard, payload[1].bits())
                };
                match kind {
                    Kind::Integer => View::Integer(payload[0].bits().cast_signed()),
                    Kind::Float => View::Float(Float::new(f64::from_bits(payload[0].bits()))?),
                    Kind::Tuple => View::Tuple(payload),
                    Kind::Map => {
                        let (keys, values) = payload.split_at(count);
                        View::Map(MapView { keys, values })
                    }
                    Kind::Binary => View::Binary(BinaryView {
                        words: payload,
                        len: count,
                    }),
                    Kind::Closure => {
                        let (fixed, _) = payload.split_at(HASH_WORDS + 1);
                        let (hash, rest) = payload.split_at(HASH_WORDS);
                        let (function, captured) = rest.split_first()?;
                        View::Closure(ClosureView {
                            hash,
                            fixed,
                            function: u32::try_from(function.bits()).ok()?,
                            captured,
                        })
                    }
                    Kind::Reference => View::Reference(identity()?),
                    Kind::Pid => View::Pid(identity()?),
                    Kind::Capability => View::Capability(identity()?),
                }
            }
            Decoded::Invalid | Decoded::Header(..) | Decoded::Forward(_) => return None,
        })
    }

    /// Builds `term` in this arena, adding its atoms to `atoms`.
    ///
    /// For tools, tests and loading: it runs to the end in one call and is
    /// not charged. Code that runs on behalf of an actor uses the resumable
    /// operations instead.
    ///
    /// On an error the arena is as it was before the call. Atoms that were
    /// added stay in the table, which only grows.
    pub fn import(&mut self, term: &Term, atoms: &mut AtomTable) -> Result<Word, BuildError> {
        let used = self.used();
        let result = self.import_parts(term, atoms);
        if result.is_err() {
            self.truncate(used);
        }
        result
    }

    fn import_parts(&mut self, term: &Term, atoms: &mut AtomTable) -> Result<Word, BuildError> {
        enum Task<'a> {
            Visit(&'a Term),
            Tuple(usize),
            List(usize),
            Map(usize),
            Closure(&'a ravm_format::term::Closure),
        }
        let mut tasks = alloc::vec![Task::Visit(term)];
        let mut built: Vec<Word> = Vec::new();
        while let Some(task) = tasks.pop() {
            let word = match task {
                Task::Visit(term) => match term {
                    Term::Integer(value) => self.integer(*value)?,
                    Term::Float(value) => self.float(*value)?,
                    Term::Atom(atom) => Word::atom(atoms.intern(atom.as_str())?),
                    Term::Reference(id) => self.reference(*id)?,
                    Term::Pid(id) => self.pid(*id)?,
                    Term::Capability(id) => self.capability(*id)?,
                    Term::Nil => Word::NIL,
                    Term::Binary(binary) => self.binary(binary.as_bytes())?,
                    // A collection is built after its parts. Parts are
                    // pushed in reverse so that they are built in order.
                    Term::Tuple(tuple) => {
                        tasks.push(Task::Tuple(tuple.elements().len()));
                        tasks.extend(tuple.elements().iter().rev().map(Task::Visit));
                        continue;
                    }
                    Term::List(list) => {
                        tasks.push(Task::List(list.elements().len()));
                        tasks.extend(list.elements().iter().rev().map(Task::Visit));
                        continue;
                    }
                    Term::Map(map) => {
                        tasks.push(Task::Map(map.pairs().len()));
                        tasks.extend(
                            map.pairs()
                                .iter()
                                .rev()
                                .map(|(_, value)| Task::Visit(value)),
                        );
                        tasks.extend(map.pairs().iter().rev().map(|(key, _)| Task::Visit(key)));
                        continue;
                    }
                    Term::Closure(closure) => {
                        tasks.push(Task::Closure(closure));
                        tasks.extend(closure.captured().iter().rev().map(Task::Visit));
                        continue;
                    }
                },
                Task::Tuple(count) => {
                    let start = built.len().saturating_sub(count);
                    let word = self.tuple(&built[start..])?;
                    built.truncate(start);
                    word
                }
                Task::List(count) => {
                    let start = built.len().saturating_sub(count);
                    let mut list = Word::NIL;
                    for head in built.drain(start..).rev() {
                        list = self.cons(head, list)?;
                    }
                    list
                }
                Task::Map(count) => {
                    // `Term` keeps a map's pairs in ascending key order.
                    let start = built.len().saturating_sub(2 * count);
                    let (keys, values) = built[start..].split_at(count);
                    let word = self.map_from_sorted(keys, values)?;
                    built.truncate(start);
                    word
                }
                Task::Closure(closure) => {
                    let start = built.len().saturating_sub(closure.captured().len());
                    let word =
                        self.closure(closure.module(), closure.function(), &built[start..])?;
                    built.truncate(start);
                    word
                }
            };
            built.push(word);
        }
        built.pop().ok_or(BuildError::BadArg)
    }

    /// The term `word` stands for, as an owned value. `None` if `word` is
    /// not a term of this arena or names an atom `atoms` does not hold.
    ///
    /// For tools and tests, like [`Arena::import`].
    #[must_use]
    pub fn export(&self, word: Word, atoms: &AtomTable) -> Option<Term> {
        enum Task<'a> {
            Visit(Word),
            Tuple(usize),
            List(usize),
            Map(usize),
            Closure(ClosureView<'a>),
        }
        let mut tasks = alloc::vec![Task::Visit(word)];
        let mut built: Vec<Term> = Vec::new();
        while let Some(task) = tasks.pop() {
            let term = match task {
                Task::Visit(word) => match self.view(word) {
                    View::Integer(value) => Term::Integer(value),
                    View::Float(value) => Term::Float(value),
                    View::Atom(index) => Term::atom(atoms.name(index)?)?,
                    View::Nil => Term::Nil,
                    View::Reference(id) => Term::Reference(id),
                    View::Pid(id) => Term::Pid(id),
                    View::Capability(id) => Term::Capability(id),
                    View::Binary(binary) => Term::binary(binary.iter().collect())?,
                    View::Tuple(elements) => {
                        tasks.push(Task::Tuple(elements.len()));
                        tasks.extend(elements.iter().rev().map(|word| Task::Visit(*word)));
                        continue;
                    }
                    View::List { head, tail } => {
                        // Walk the whole list here: its length is not
                        // stored anywhere.
                        let mut heads = alloc::vec![head];
                        let mut rest = tail;
                        while let View::List { head, tail } = self.view(rest) {
                            heads.push(head);
                            rest = tail;
                        }
                        if !rest.is_nil() {
                            return None;
                        }
                        tasks.push(Task::List(heads.len()));
                        tasks.extend(heads.into_iter().rev().map(Task::Visit));
                        continue;
                    }
                    View::Map(map) => {
                        tasks.push(Task::Map(map.keys.len()));
                        tasks.extend(map.values.iter().rev().map(|word| Task::Visit(*word)));
                        tasks.extend(map.keys.iter().rev().map(|word| Task::Visit(*word)));
                        continue;
                    }
                    View::Closure(closure) => {
                        tasks.push(Task::Closure(closure));
                        tasks.extend(closure.captured.iter().rev().map(|word| Task::Visit(*word)));
                        continue;
                    }
                    View::Invalid => return None,
                },
                Task::Tuple(count) => {
                    let parts = built.split_off(built.len().checked_sub(count)?);
                    Term::tuple(parts)?
                }
                Task::List(count) => {
                    let parts = built.split_off(built.len().checked_sub(count)?);
                    Term::list(parts)
                }
                Task::Map(count) => {
                    let values = built.split_off(built.len().checked_sub(count)?);
                    let keys = built.split_off(built.len().checked_sub(count)?);
                    Term::map(keys.into_iter().zip(values).collect())?
                }
                Task::Closure(closure) => {
                    let parts = built.split_off(built.len().checked_sub(closure.captured.len())?);
                    let closure =
                        ravm_format::term::Closure::new(closure.module(), closure.function, parts)?;
                    Term::Closure(alloc::boxed::Box::new(closure))
                }
            };
            built.push(term);
        }
        built.pop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atoms::known;
    use crate::word::{MAX_PAYLOAD, MAX_SMALL_INT, MIN_SMALL_INT};

    fn arena() -> Arena {
        Arena::new(3, 1 << 20)
    }

    fn id(shard: u32, serial: u64) -> Id {
        Id::new(shard, serial).expect("non-zero serial")
    }

    #[test]
    fn integers_are_immediate_when_small_and_boxed_otherwise() {
        let mut arena = arena();
        for value in [0, -1, MAX_SMALL_INT, MIN_SMALL_INT] {
            let word = arena.integer(value).expect("room");
            assert!(matches!(arena.view(word), View::Integer(v) if v == value));
        }
        assert_eq!(arena.used(), 0);
        for value in [MAX_SMALL_INT + 1, MIN_SMALL_INT - 1, i64::MAX, i64::MIN] {
            let before = arena.used();
            let word = arena.integer(value).expect("room");
            assert_eq!(arena.used(), before + 2);
            assert!(matches!(arena.view(word), View::Integer(v) if v == value));
        }
    }

    #[test]
    fn each_kind_of_object_reads_back() {
        let mut arena = arena();
        let one = arena.integer(1).expect("room");
        let two = arena.integer(2).expect("room");

        let float = arena.float(Float::new(1.5).expect("finite")).expect("room");
        assert!(matches!(arena.view(float), View::Float(f) if f.get() == 1.5));

        let tuple = arena.tuple(&[one, two, Word::NIL]).expect("room");
        assert!(matches!(arena.view(tuple), View::Tuple(e) if e == [one, two, Word::NIL]));
        let empty = arena.tuple(&[]).expect("room");
        assert!(matches!(arena.view(empty), View::Tuple(e) if e.is_empty()));

        let list = arena.cons(two, Word::NIL).expect("room");
        let list = arena.cons(one, list).expect("room");
        let View::List { head, tail } = arena.view(list) else {
            panic!("a list")
        };
        assert_eq!(head, one);
        assert!(
            matches!(arena.view(tail), View::List { head, tail } if head == two && tail.is_nil())
        );
        assert_eq!(arena.cons(one, two), Err(BuildError::BadArg));
        assert_eq!(arena.cons(one, tuple), Err(BuildError::BadArg));

        let map = arena
            .map_from_sorted(&[one, two], &[tuple, list])
            .expect("room");
        let View::Map(view) = arena.view(map) else {
            panic!("a map")
        };
        assert_eq!(
            (view.keys, view.values),
            (&[one, two][..], &[tuple, list][..])
        );

        let hash: [u8; HASH_BYTES] = core::array::from_fn(|i| u8::try_from(i * 7).expect("small"));
        let closure = arena.closure(&hash, 5, &[one, list]).expect("room");
        let View::Closure(view) = arena.view(closure) else {
            panic!("a closure")
        };
        assert_eq!(
            (view.module(), view.function, view.captured),
            (hash, 5, &[one, list][..])
        );

        let reference = arena.reference(id(9, 77)).expect("room");
        assert!(matches!(arena.view(reference), View::Reference(i) if i == id(9, 77)));
        let capability = arena.capability(id(3, 1)).expect("room");
        assert!(matches!(arena.view(capability), View::Capability(i) if i == id(3, 1)));
        assert_eq!(
            arena.view(Word::atom(known::OK)).term_type(),
            Some(TermType::Atom)
        );
        assert_eq!(arena.view(Word::NIL).term_type(), Some(TermType::Nil));
    }

    #[test]
    fn binaries_keep_every_byte() {
        let mut arena = arena();
        for len in [0usize, 1, 7, 8, 9, 16, 100] {
            let bytes: Vec<u8> = (0..len)
                .map(|i| u8::try_from(i * 3 % 251).expect("byte"))
                .collect();
            let before = arena.used();
            let word = arena.binary(&bytes).expect("room");
            assert_eq!(arena.used() - before, 1 + len.div_ceil(8));
            let View::Binary(view) = arena.view(word) else {
                panic!("a binary")
            };
            assert_eq!(view.len(), len);
            assert_eq!(view.is_empty(), len == 0);
            assert_eq!(view.iter().collect::<Vec<_>>(), bytes);
            assert_eq!(view.get(len), None);
            if len > 0 {
                assert_eq!(view.get(len - 1), bytes.last().copied());
            }
        }
    }

    #[test]
    fn a_pid_of_the_arenas_shard_needs_no_memory() {
        let mut arena = arena();
        let local = arena.pid(id(3, 42)).expect("room");
        assert_eq!(arena.used(), 0);
        assert!(matches!(arena.view(local), View::Pid(i) if i == id(3, 42)));
        // Another shard's Pid, and a serial too large for a word, are boxed.
        for other in [id(4, 42), id(3, MAX_PAYLOAD + 1), id(3, u64::MAX)] {
            let before = arena.used();
            let word = arena.pid(other).expect("room");
            assert_eq!(arena.used(), before + 3);
            assert!(matches!(arena.view(word), View::Pid(i) if i == other));
        }
    }

    #[test]
    fn the_limit_is_reported_and_leaves_the_arena_unchanged() {
        let mut arena = Arena::new(0, 4);
        let one = arena.integer(1).expect("immediate");
        let tuple = arena.tuple(&[one, one]).expect("three words");
        assert_eq!(arena.used(), 3);
        assert_eq!(arena.cons(one, Word::NIL), Err(BuildError::HeapLimit));
        assert_eq!(arena.tuple(&[one]), Err(BuildError::HeapLimit));
        assert_eq!(arena.integer(i64::MAX), Err(BuildError::HeapLimit));
        assert_eq!(arena.used(), 3);
        // What fits still fits, and earlier terms are intact.
        assert!(arena.tuple(&[]).is_ok());
        assert_eq!(arena.used(), 4);
        assert!(matches!(arena.view(tuple), View::Tuple(e) if e == [one, one]));
    }

    #[test]
    fn the_limits_of_contract_01_are_enforced() {
        let mut arena = Arena::new(0, 1 << 20);
        let elements = alloc::vec![Word::NIL; MAX_TUPLE_SIZE + 1];
        assert!(arena.tuple(&elements[..MAX_TUPLE_SIZE]).is_ok());
        assert_eq!(arena.tuple(&elements), Err(BuildError::SystemLimit));
        assert!(
            arena
                .closure(&[0; HASH_BYTES], 0, &elements[..MAX_CAPTURED])
                .is_ok()
        );
        assert_eq!(
            arena.closure(&[0; HASH_BYTES], 0, &elements[..=MAX_CAPTURED]),
            Err(BuildError::SystemLimit)
        );
    }

    #[test]
    fn words_that_are_not_terms_are_invalid() {
        let mut arena = arena();
        let tuple = arena.tuple(&[Word::NIL]).expect("room");
        assert!(matches!(arena.view(Word::ZERO), View::Invalid));
        // Past the end of the arena.
        assert!(matches!(
            arena.view(Word::boxed(100).expect("fits")),
            View::Invalid
        ));
        assert!(matches!(
            arena.view(Word::list(1).expect("fits")),
            View::Invalid
        ));
        // A boxed pointer that does not land on a header.
        assert!(matches!(
            arena.view(Word::boxed(1).expect("fits")),
            View::Invalid
        ));
        // A header and a forwarding pointer are not terms.
        assert!(matches!(
            arena.view(Word::header(Kind::Tuple, 0).expect("fits")),
            View::Invalid
        ));
        assert!(matches!(
            arena.view(Word::forward(0).expect("fits")),
            View::Invalid
        ));
        // A local Pid with serial 0 was never issued.
        assert!(matches!(
            arena.view(Word::local_pid(0).expect("fits")),
            View::Invalid
        ));
        assert!(arena.view(Word::ZERO).term_type().is_none());
        // A term of another arena is not understood by this one.
        let other = Arena::new(3, 16);
        assert!(matches!(other.view(tuple), View::Invalid));
    }

    #[test]
    fn a_term_cannot_be_built_from_words_that_do_not_exist_yet() {
        // In another arena, index 0 holds a list cell and index 2 a tuple.
        let mut other = arena();
        let foreign_list = other.cons(Word::NIL, Word::NIL).expect("room");
        let foreign_tuple = other.tuple(&[]).expect("room");

        // A list pointer into a binary whose bytes spell a list pointer to
        // that same place would be a list that never ends.
        let mut crafted = arena();
        let trap = Word::list(1).expect("fits");
        let mut bytes = alloc::vec![0u8; 16];
        bytes[8..].copy_from_slice(&trap.bits().to_le_bytes());
        crafted.binary(&bytes).expect("room");
        assert!(matches!(crafted.view(trap), View::Invalid));
        assert_eq!(crafted.cons(Word::NIL, trap), Err(BuildError::BadArg));
        assert_eq!(crafted.export(trap, &AtomTable::default()), None);
        // Nor is a boxed pointer into a payload, or a pointer of the wrong
        // shape at a real object, accepted.
        let pair = crafted.cons(Word::NIL, Word::NIL).expect("room");
        assert!(matches!(crafted.view(pair), View::List { .. }));
        assert!(matches!(
            crafted.view(Word::boxed(1).expect("fits")),
            View::Invalid
        ));
        assert!(matches!(
            crafted.view(Word::list(0).expect("fits")),
            View::Invalid
        ));
        assert!(matches!(
            crafted.view(Word::boxed(3).expect("fits")),
            View::Invalid
        ));
        assert!(matches!(
            crafted.view(Word::list(4).expect("fits")),
            View::Invalid
        ));

        // Here nothing exists yet, so those words would point at the very
        // object being built: a list that is its own tail, a tuple that
        // contains itself.
        let mut arena = arena();
        assert_eq!(arena.cons(Word::NIL, foreign_list), Err(BuildError::BadArg));
        assert_eq!(arena.cons(foreign_list, Word::NIL), Err(BuildError::BadArg));
        assert_eq!(arena.tuple(&[foreign_tuple]), Err(BuildError::BadArg));
        assert_eq!(
            arena.closure(&[0; HASH_BYTES], 0, &[foreign_list]),
            Err(BuildError::BadArg)
        );
        assert_eq!(
            arena.map_from_sorted(&[foreign_tuple], &[Word::NIL]),
            Err(BuildError::BadArg)
        );
        assert_eq!(
            arena.map_from_sorted(&[Word::NIL], &[foreign_list]),
            Err(BuildError::BadArg)
        );
        // Words that are not terms at all.
        assert_eq!(arena.tuple(&[Word::ZERO]), Err(BuildError::BadArg));
        assert_eq!(
            arena.tuple(&[Word::forward(0).expect("fits")]),
            Err(BuildError::BadArg)
        );
        assert_eq!(arena.used(), 0);

        // A list cell needs both of its words to exist.
        let one_word = arena.tuple(&[]).expect("room");
        assert_eq!(
            arena.cons(Word::NIL, Word::list(0).expect("fits")),
            Err(BuildError::BadArg)
        );
        assert!(arena.tuple(&[one_word]).is_ok());
    }

    #[test]
    fn an_object_can_be_built_a_block_at_a_time() {
        let mut arena = arena();
        let one = arena.integer(1).expect("room");
        let mut partial = arena.begin(Kind::Tuple, 3).expect("room");
        let unfinished = Word::boxed(0).expect("fits");
        // Not a term until it is complete, and it cannot contain itself.
        assert!(matches!(arena.view(unfinished), View::Invalid));
        assert_eq!(
            arena.extend_terms(&mut partial, &[unfinished]),
            Err(BuildError::BadArg)
        );
        arena
            .extend_terms(&mut partial, &[one, Word::NIL])
            .expect("two of three");
        assert_eq!(partial.missing(), 1);
        assert_eq!(arena.finish(partial), Err(BuildError::BadArg));
        // More than is missing is refused.
        assert_eq!(
            arena.extend_terms(&mut partial, &[one, one]),
            Err(BuildError::BadArg)
        );
        arena.extend_terms(&mut partial, &[one]).expect("the third");
        let tuple = arena.finish(partial).expect("complete");
        assert!(matches!(arena.view(tuple), View::Tuple(e) if e == [one, Word::NIL, one]));

        // Room is reserved at the beginning, against the limit.
        let mut small = Arena::new(0, 3);
        assert_eq!(
            small.begin(Kind::Tuple, 3).err(),
            Some(BuildError::HeapLimit)
        );
        assert_eq!(small.used(), 0);
        // Building something else in between is refused afterwards.
        let mut partial = arena.begin(Kind::Tuple, 1).expect("room");
        arena.truncate(arena.used() - 1);
        assert_eq!(
            arena.extend_terms(&mut partial, &[one]),
            Err(BuildError::BadArg)
        );
    }

    #[test]
    fn truncating_forgets_objects_and_their_start_marks() {
        let mut arena = arena();
        let kept = arena.tuple(&[Word::NIL; 3]).expect("room");
        let used = arena.used();
        // 70 list cells cross a 64-word boundary of the start marks.
        let mut list = Word::NIL;
        for _ in 0..70 {
            list = arena.cons(Word::NIL, list).expect("room");
        }
        arena.truncate(used);
        assert_eq!(arena.used(), used);
        assert!(matches!(arena.view(list), View::Invalid));
        assert!(matches!(arena.view(kept), View::Tuple(e) if e.len() == 3));
        // A large object now covers where the cells began. None of those
        // places is taken for the beginning of an object.
        let binary = arena.binary(&[0xFF; 1200]).expect("room");
        assert!(matches!(arena.view(binary), View::Binary(b) if b.len() == 1200));
        for index in used + 1..arena.used() {
            let index = u64::try_from(index).expect("fits");
            assert!(matches!(
                arena.view(Word::list(index).expect("fits")),
                View::Invalid
            ));
            assert!(matches!(
                arena.view(Word::boxed(index).expect("fits")),
                View::Invalid
            ));
        }
        // Truncating to a size the arena does not have changes nothing.
        arena.truncate(usize::MAX);
        assert!(matches!(arena.view(binary), View::Binary(_)));
    }

    #[test]
    fn terms_convert_both_ways() {
        let mut atoms = AtomTable::default();
        let mut arena = arena();
        let term = Term::tuple(alloc::vec![
            Term::atom("ok").expect("atom"),
            Term::atom("a new atom").expect("atom"),
            Term::list(alloc::vec![
                Term::Integer(1),
                Term::Integer(i64::MIN),
                Term::Nil
            ]),
            Term::map(alloc::vec![
                (
                    Term::Integer(2),
                    Term::binary(b"hello, world".to_vec()).expect("binary")
                ),
                (
                    Term::atom("k").expect("atom"),
                    Term::float(-2.5).expect("float")
                ),
            ])
            .expect("map"),
            Term::Pid(id(3, 5)),
            Term::Pid(id(8, 5)),
            Term::Reference(id(1, 2)),
            Term::Capability(id(1, 3)),
            Term::Closure(alloc::boxed::Box::new(
                ravm_format::term::Closure::new([7; HASH_BYTES], 2, alloc::vec![Term::Nil])
                    .expect("closure"),
            )),
        ])
        .expect("tuple");
        let word = arena.import(&term, &mut atoms).expect("room");
        assert_eq!(arena.export(word, &atoms), Some(term));
        assert!(atoms.lookup("a new atom").is_some());
        // An atom the table does not hold cannot be named.
        assert_eq!(arena.export(Word::atom(u32::MAX), &atoms), None);
        assert_eq!(arena.export(Word::ZERO, &atoms), None);
    }

    #[test]
    fn import_reports_a_full_arena_and_a_full_atom_table() {
        let mut atoms = AtomTable::new(0);
        let mut small = Arena::new(0, 2);
        let list = Term::list(alloc::vec![Term::Integer(1), Term::Integer(2)]);
        assert_eq!(small.import(&list, &mut atoms), Err(BuildError::HeapLimit));
        // The cell that did fit is gone again, and its room can be used.
        assert_eq!(small.used(), 0);
        let cell = small.cons(Word::NIL, Word::NIL).expect("two words fit");
        assert!(matches!(small.view(cell), View::List { .. }));
        let new_atom = Term::atom("not registered").expect("atom");
        assert_eq!(
            arena().import(&new_atom, &mut atoms),
            Err(BuildError::AtomLimit)
        );
    }

    #[test]
    fn deep_terms_convert_without_native_recursion() {
        let mut atoms = AtomTable::default();
        let mut arena = Arena::new(0, 1 << 22);
        let mut term = Term::Nil;
        for _ in 0..200_000 {
            term = Term::tuple(alloc::vec![term]).expect("tuple");
        }
        let word = arena.import(&term, &mut atoms).expect("room");
        assert_eq!(arena.export(word, &atoms), Some(term));
    }
}
