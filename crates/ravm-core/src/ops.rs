//! Operations that walk terms: comparison and copying.
//!
//! A term has no depth limit (contract 01 §5), so each operation keeps its
//! own work stack instead of using native recursion, charges a [`Budget`]
//! for the work it does, and can stop and continue (specification §9.4).
//! The state of an unfinished operation is a value: whoever started it
//! keeps that value and calls `run` again later.
//!
//! While an operation is unfinished, the arenas it reads must not change
//! and its state holds words of them.

use alloc::vec::Vec;
use core::cmp::Ordering;

use ravm_format::term::integer_against_float;

use crate::arena::{Arena, BuildError, Partial, View};
use crate::atoms::Names;
use crate::budget::{Budget, Step};
use crate::word::{Kind, Word};

/// A word that should be a term is not one. This is a defect in the caller
/// or in the runtime, never something bytecode can cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a term")]
pub struct Corrupt;

/// Words of a binary compared for one reduction.
const BINARY_WORDS_PER_REDUCTION: usize = 16;
/// Words moved into an object for one reduction.
const BLOCK_WORDS_PER_REDUCTION: usize = 16;

/// How many words a step may move with what is left of `budget`, and never
/// fewer than one block: the step itself has already been charged.
fn block_allowance(budget: Budget) -> usize {
    let blocks = usize::try_from(budget.left())
        .unwrap_or(usize::MAX)
        .saturating_add(1);
    blocks.saturating_mul(BLOCK_WORDS_PER_REDUCTION)
}

/// Charges for `words` words moved, beyond the block the step paid for.
fn charge_block(budget: &mut Budget, words: usize) {
    budget.charge(u64::try_from(words / BLOCK_WORDS_PER_REDUCTION).unwrap_or(u64::MAX));
}

/// `Corrupt` if `view` is not a term, or is an atom the shard does not have.
fn checked<'a>(view: View<'a>, atoms: &(impl Names + ?Sized)) -> Result<View<'a>, Corrupt> {
    match view {
        View::Invalid => Err(Corrupt),
        View::Atom(index) if atoms.name(index).is_none() => Err(Corrupt),
        view => Ok(view),
    }
}

// ---------------------------------------------------------------------------
// Comparison
// ---------------------------------------------------------------------------

/// Which sequence of sub-terms of a pair of terms is being compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Elements,
    Captured,
    Keys,
    Values,
}

#[derive(Debug, Clone, Copy)]
enum Frame {
    /// Two sequences of equal length, compared pairwise from `next`.
    Sequence {
        left: Word,
        right: Word,
        part: Part,
        next: usize,
    },
    /// What is left of two lists.
    List { left: Word, right: Word },
    /// Two binaries, compared from word `next`.
    Binary {
        left: Word,
        right: Word,
        next: usize,
    },
}

/// A comparison of two terms in the total order of contract 01 §3, which is
/// `Equal` exactly when the terms are equal under contract 01 §2.
///
/// The two terms may be in different arenas of the same shard.
#[derive(Debug, Clone)]
pub struct Compare {
    pending: Option<(Word, Word)>,
    stack: Vec<Frame>,
}

impl Compare {
    /// Prepares to compare `left` with `right`.
    #[must_use]
    pub fn new(left: Word, right: Word) -> Self {
        Self {
            pending: Some((left, right)),
            stack: Vec::new(),
        }
    }

    /// Compares until the result is known or `budget` is spent. `left` and
    /// `right` are the arenas of the two terms given to [`Compare::new`].
    pub fn run(
        &mut self,
        left: &Arena,
        right: &Arena,
        atoms: &(impl Names + ?Sized),
        budget: &mut Budget,
    ) -> Result<Step<Ordering>, Corrupt> {
        // In one arena the same word is the same term, whatever its size.
        let same_arena = core::ptr::eq(left, right);
        loop {
            // Knowing that nothing is left to compare is not work.
            if self.pending.is_none() && self.stack.is_empty() {
                return Ok(Step::Done(Ordering::Equal));
            }
            if budget.is_spent() {
                return Ok(Step::Paused);
            }
            budget.charge(1);
            if let Some((x, y)) = self.pending.take() {
                if same_arena && x == y {
                    // Equal without looking inside, but it must be a term.
                    checked(left.view(x), atoms)?;
                    continue;
                }
                let order = self.heads(left, right, atoms, x, y)?;
                if order != Ordering::Equal {
                    return Ok(Step::Done(order));
                }
                continue;
            }
            let Some(frame) = self.stack.last_mut() else {
                continue;
            };
            match frame {
                Frame::Sequence {
                    left: x,
                    right: y,
                    part,
                    next,
                } => {
                    let xs = sequence(left, *x, *part)?;
                    let ys = sequence(right, *y, *part)?;
                    let (Some(a), Some(b)) = (xs.get(*next), ys.get(*next)) else {
                        return Err(Corrupt);
                    };
                    self.pending = Some((*a, *b));
                    *next += 1;
                    // A frame is dropped with its last pair, so that an
                    // equal result is known without another step.
                    if *next == xs.len() {
                        if *part == Part::Keys {
                            // After the keys of two maps come their values.
                            *part = Part::Values;
                            *next = 0;
                        } else {
                            self.stack.pop();
                        }
                    }
                }
                Frame::List { left: x, right: y } => {
                    if same_arena && x == y {
                        self.stack.pop();
                        continue;
                    }
                    match (left.view(*x), right.view(*y)) {
                        (View::Nil, View::Nil) => {
                            self.stack.pop();
                        }
                        // The list that ends first is the smaller.
                        (View::Nil, View::List { .. }) => return Ok(Step::Done(Ordering::Less)),
                        (View::List { .. }, View::Nil) => return Ok(Step::Done(Ordering::Greater)),
                        (View::List { head: a, tail: xt }, View::List { head: b, tail: yt }) => {
                            self.pending = Some((a, b));
                            if xt.is_nil() && yt.is_nil() {
                                self.stack.pop();
                            } else {
                                *x = xt;
                                *y = yt;
                            }
                        }
                        _ => return Err(Corrupt),
                    }
                }
                Frame::Binary {
                    left: x,
                    right: y,
                    next,
                } => {
                    let (View::Binary(a), View::Binary(b)) = (left.view(*x), right.view(*y)) else {
                        return Err(Corrupt);
                    };
                    // Whole words of the shorter binary: within them every
                    // byte of both is real. Bytes are stored first byte
                    // lowest, so swapping gives the lexicographic order.
                    let common = a.len().min(b.len());
                    let end = (*next + BINARY_WORDS_PER_REDUCTION).min(common / 8);
                    let key = |word: &Word| word.bits().swap_bytes();
                    let (xs, ys) = (a.words(), b.words());
                    let chunk = xs.get(*next..end).zip(ys.get(*next..end)).ok_or(Corrupt)?;
                    let order = chunk.0.iter().map(key).cmp(chunk.1.iter().map(key));
                    if order != Ordering::Equal {
                        return Ok(Step::Done(order));
                    }
                    *next = end;
                    if end == common / 8 {
                        // The last bytes, then the lengths.
                        let tail = (end * 8..common)
                            .map(|i| a.get(i))
                            .cmp((end * 8..common).map(|i| b.get(i)));
                        let order = tail.then(a.len().cmp(&b.len()));
                        if order != Ordering::Equal {
                            return Ok(Step::Done(order));
                        }
                        self.stack.pop();
                    }
                }
            }
        }
    }

    /// Compares everything about two terms except their sub-terms. If that
    /// is equal and there are sub-terms, a frame for them is pushed.
    fn heads(
        &mut self,
        left: &Arena,
        right: &Arena,
        atoms: &(impl Names + ?Sized),
        x: Word,
        y: Word,
    ) -> Result<Ordering, Corrupt> {
        let vx = checked(left.view(x), atoms)?;
        let vy = checked(right.view(y), atoms)?;
        let rank = |view: &View<'_>| view.term_type().map(|ty| ty.rank()).ok_or(Corrupt);
        let ranks = rank(&vx)?.cmp(&rank(&vy)?);
        if ranks != Ordering::Equal {
            return Ok(ranks);
        }
        let mut push = |part| {
            self.stack.push(Frame::Sequence {
                left: x,
                right: y,
                part,
                next: 0,
            })
        };
        Ok(match (vx, vy) {
            (View::Integer(a), View::Integer(b)) => a.cmp(&b),
            (View::Float(a), View::Float(b)) => {
                a.get().partial_cmp(&b.get()).unwrap_or(Ordering::Equal)
            }
            (View::Integer(a), View::Float(b)) => integer_against_float(a, b.get()),
            (View::Float(a), View::Integer(b)) => integer_against_float(b, a.get()).reverse(),
            (View::Atom(a), View::Atom(b)) if a == b => Ordering::Equal,
            (View::Atom(a), View::Atom(b)) => {
                let name = |index| atoms.name(index).map(str::as_bytes).ok_or(Corrupt);
                name(a)?.cmp(name(b)?)
            }
            (View::Reference(a), View::Reference(b))
            | (View::Pid(a), View::Pid(b))
            | (View::Capability(a), View::Capability(b)) => a.cmp(&b),
            (View::Binary(_), View::Binary(_)) => {
                self.stack.push(Frame::Binary {
                    left: x,
                    right: y,
                    next: 0,
                });
                Ordering::Equal
            }
            (View::Closure(a), View::Closure(b)) => {
                let head = a
                    .module()
                    .cmp(&b.module())
                    .then(a.function.cmp(&b.function))
                    .then(a.captured.len().cmp(&b.captured.len()));
                if head == Ordering::Equal && !a.captured.is_empty() {
                    push(Part::Captured);
                }
                head
            }
            (View::Tuple(a), View::Tuple(b)) => {
                let head = a.len().cmp(&b.len());
                if head == Ordering::Equal && !a.is_empty() {
                    push(Part::Elements);
                }
                head
            }
            (View::Map(a), View::Map(b)) => {
                let head = a.keys.len().cmp(&b.keys.len());
                if head == Ordering::Equal && !a.keys.is_empty() {
                    push(Part::Keys);
                }
                head
            }
            (View::List { .. }, View::List { .. }) => {
                self.stack.push(Frame::List { left: x, right: y });
                Ordering::Equal
            }
            // Same rank and not matched above: both Nil.
            _ => Ordering::Equal,
        })
    }
}

/// The sub-terms of `word` that `part` names.
fn sequence(arena: &Arena, word: Word, part: Part) -> Result<&[Word], Corrupt> {
    match (arena.view(word), part) {
        (View::Tuple(elements), Part::Elements) => Ok(elements),
        (View::Closure(closure), Part::Captured) => Ok(closure.captured),
        (View::Map(map), Part::Keys) => Ok(map.keys),
        (View::Map(map), Part::Values) => Ok(map.values),
        _ => Err(Corrupt),
    }
}

// ---------------------------------------------------------------------------
// Copying
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Task {
    /// Copy this term of the source and push the copy.
    Visit(Word),
    /// Visit the sub-terms of this term of the source, from `next` on.
    Parts { source: Word, next: usize },
    /// Begin the copy of this term of the source. The copies of its
    /// sub-terms are on top of the pushed copies.
    Build(Word),
    /// Move the copies from `start` on into the object begun, `next` of
    /// them being there already.
    Fill {
        object: Partial,
        start: usize,
        next: usize,
    },
    /// Move the words of this binary of the source into the object begun,
    /// `next` of them being there already.
    Bytes {
        source: Word,
        object: Partial,
        next: usize,
    },
    /// Walk a list of the source: `count` heads have been visited.
    List { rest: Word, count: usize },
    /// Link the `remaining` topmost pushed copies in front of `list`.
    Cons { remaining: usize, list: Word },
}

/// A copy of a term from one arena into another arena of the same shard
/// (atoms are indices into the shard's table and are copied as they are).
///
/// The copy is a tree: a sub-term that the source shares between several
/// places is copied once for each place (contract 01 §5), so the copy can be
/// much larger than the source. It is limited by the destination's limit.
///
/// While a copy is unfinished its state holds words of the destination and
/// may have an object half built there, so nothing else may be built in the
/// destination and it must not be collected. If the copy fails, what it had
/// built stays in the destination as garbage.
#[derive(Debug, Clone)]
pub struct Copy {
    tasks: Vec<Task>,
    copies: Vec<Word>,
}

impl Copy {
    /// Prepares to copy `term`.
    #[must_use]
    pub fn new(term: Word) -> Self {
        Self {
            tasks: alloc::vec![Task::Visit(term)],
            copies: Vec::new(),
        }
    }

    /// Copies until the term is complete or `budget` is spent. `source` is
    /// the arena of the term given to [`Copy::new`].
    ///
    /// `BadArg` if the source term is not a term; otherwise the errors of
    /// building in `destination`.
    pub fn run(
        &mut self,
        source: &Arena,
        destination: &mut Arena,
        atoms: &(impl Names + ?Sized),
        budget: &mut Budget,
    ) -> Result<Step<Word>, BuildError> {
        loop {
            let Some(task) = self.tasks.last_mut() else {
                return self.copies.pop().map(Step::Done).ok_or(BuildError::BadArg);
            };
            if budget.is_spent() {
                return Ok(Step::Paused);
            }
            budget.charge(1);
            match *task {
                Task::Visit(word) => {
                    let view = checked(source.view(word), atoms).map_err(|_| BuildError::BadArg)?;
                    let copy = match view {
                        View::Integer(value) => destination.integer(value)?,
                        View::Float(value) => destination.float(value)?,
                        View::Atom(_) | View::Nil => word,
                        View::Reference(id) => destination.reference(id)?,
                        View::Pid(id) => destination.pid(id)?,
                        View::Capability(id) => destination.capability(id)?,
                        View::Binary(binary) => {
                            let length =
                                u64::try_from(binary.len()).map_err(|_| BuildError::SystemLimit)?;
                            let object = destination.begin(Kind::Binary, length)?;
                            *task = Task::Bytes {
                                source: word,
                                object,
                                next: 0,
                            };
                            continue;
                        }
                        View::Tuple(_) | View::Map(_) | View::Closure(_) => {
                            *task = Task::Build(word);
                            self.tasks.push(Task::Parts {
                                source: word,
                                next: 0,
                            });
                            continue;
                        }
                        View::List { .. } => {
                            *task = Task::List {
                                rest: word,
                                count: 0,
                            };
                            continue;
                        }
                        View::Invalid => return Err(BuildError::BadArg),
                    };
                    self.tasks.pop();
                    self.copies.push(copy);
                }
                Task::Parts { source: word, next } => {
                    let part = match source.view(word) {
                        View::Tuple(elements) => elements.get(next),
                        View::Closure(closure) => closure.captured.get(next),
                        // Keys, then values.
                        View::Map(map) => map
                            .keys
                            .get(next)
                            .or_else(|| map.values.get(next.checked_sub(map.keys.len())?)),
                        _ => return Err(BuildError::BadArg),
                    };
                    match part {
                        Some(part) => {
                            *task = Task::Parts {
                                source: word,
                                next: next + 1,
                            };
                            self.tasks.push(Task::Visit(*part));
                        }
                        None => {
                            self.tasks.pop();
                        }
                    }
                }
                Task::Build(word) => {
                    // The order of a map's keys does not depend on the
                    // arena, so the copies of the keys are still ascending.
                    let (kind, length, count) = match source.view(word) {
                        View::Tuple(elements) => (Kind::Tuple, elements.len(), elements.len()),
                        View::Closure(closure) => (
                            Kind::Closure,
                            closure.captured.len(),
                            closure.captured.len(),
                        ),
                        View::Map(map) => (Kind::Map, map.keys.len(), map.keys.len() * 2),
                        _ => return Err(BuildError::BadArg),
                    };
                    let start = self
                        .copies
                        .len()
                        .checked_sub(count)
                        .ok_or(BuildError::BadArg)?;
                    let length = u64::try_from(length).map_err(|_| BuildError::SystemLimit)?;
                    let mut object = destination.begin(kind, length)?;
                    if let View::Closure(closure) = source.view(word) {
                        destination.extend_raw(&mut object, closure.fixed_words())?;
                    }
                    *task = Task::Fill {
                        object,
                        start,
                        next: 0,
                    };
                }
                Task::Fill {
                    mut object,
                    start,
                    next,
                } => {
                    let parts = self.copies.get(start + next..).ok_or(BuildError::BadArg)?;
                    let block = &parts[..parts.len().min(block_allowance(*budget))];
                    destination.extend_terms(&mut object, block)?;
                    charge_block(budget, block.len());
                    if object.missing() == 0 {
                        let copy = destination.finish(object)?;
                        self.tasks.pop();
                        self.copies.truncate(start);
                        self.copies.push(copy);
                    } else {
                        *task = Task::Fill {
                            object,
                            start,
                            next: next + block.len(),
                        };
                    }
                }
                Task::Bytes {
                    source: word,
                    mut object,
                    next,
                } => {
                    let View::Binary(binary) = source.view(word) else {
                        return Err(BuildError::BadArg);
                    };
                    let words = binary.words().get(next..).ok_or(BuildError::BadArg)?;
                    let block = &words[..words.len().min(block_allowance(*budget))];
                    destination.extend_raw(&mut object, block)?;
                    charge_block(budget, block.len());
                    if object.missing() == 0 {
                        let copy = destination.finish(object)?;
                        self.tasks.pop();
                        self.copies.push(copy);
                    } else {
                        *task = Task::Bytes {
                            source: word,
                            object,
                            next: next + block.len(),
                        };
                    }
                }
                Task::List { rest, count } => match source.view(rest) {
                    View::List { head, tail } => {
                        *task = Task::List {
                            rest: tail,
                            count: count + 1,
                        };
                        self.tasks.push(Task::Visit(head));
                    }
                    View::Nil => {
                        *task = Task::Cons {
                            remaining: count,
                            list: Word::NIL,
                        }
                    }
                    _ => return Err(BuildError::BadArg),
                },
                // The copies of the heads are on top, the last head topmost,
                // so the list is linked from its end.
                Task::Cons { remaining: 0, list } => {
                    self.tasks.pop();
                    self.copies.push(list);
                }
                Task::Cons { remaining, list } => {
                    let head = self.copies.pop().ok_or(BuildError::BadArg)?;
                    let list = destination.cons(head, list)?;
                    *task = Task::Cons {
                        remaining: remaining - 1,
                        list,
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atoms::AtomTable;
    use ravm_format::term::{Float, Id};

    fn arena() -> Arena {
        Arena::new(1, 1 << 22)
    }

    fn order(arena: &Arena, a: Word, b: Word) -> Ordering {
        let atoms = AtomTable::default();
        match Compare::new(a, b).run(arena, arena, &atoms, &mut Budget::unlimited()) {
            Ok(Step::Done(order)) => order,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn types_are_ordered_as_contract_01_says() {
        let mut arena = arena();
        let mut atoms = AtomTable::default();
        let id = Id::new(1, 1).expect("non-zero");
        let one = arena.integer(1).expect("room");
        // Ascending: number, atom, reference, closure, capability, pid,
        // tuple, map, nil, list, binary.
        let ascending = [
            one,
            Word::atom(atoms.intern("a").expect("room")),
            arena.reference(id).expect("room"),
            arena.closure(&[0; 32], 0, &[]).expect("room"),
            arena.capability(id).expect("room"),
            arena.pid(id).expect("room"),
            arena.tuple(&[]).expect("room"),
            arena.map_from_sorted(&[], &[]).expect("room"),
            Word::NIL,
            arena.cons(one, Word::NIL).expect("room"),
            arena.binary(&[]).expect("room"),
        ];
        for (i, a) in ascending.iter().enumerate() {
            for (j, b) in ascending.iter().enumerate() {
                let run =
                    Compare::new(*a, *b).run(&arena, &arena, &atoms, &mut Budget::unlimited());
                assert_eq!(run, Ok(Step::Done(i.cmp(&j))), "{i} against {j}");
            }
        }
    }

    #[test]
    fn integers_and_floats_are_compared_exactly() {
        let mut arena = arena();
        let mut float = |value: f64| {
            arena
                .float(Float::new(value).expect("finite"))
                .expect("room")
        };
        let (one_f, big_f, half) = (float(1.0), float(9_007_199_254_740_992.0), float(0.5));
        let one = arena.integer(1).expect("room");
        let zero = arena.integer(0).expect("room");
        // 2^53 + 1 is not a float; converting it would make it equal 2^53.
        let above = arena.integer(9_007_199_254_740_993).expect("room");
        assert_eq!(order(&arena, one, one_f), Ordering::Less);
        assert_eq!(order(&arena, one_f, one), Ordering::Greater);
        assert_eq!(order(&arena, above, big_f), Ordering::Greater);
        assert_eq!(order(&arena, zero, half), Ordering::Less);
        assert_eq!(order(&arena, one, half), Ordering::Greater);
        // A boxed integer equals a small one of the same value: never the
        // case here, since a value has one form, but two boxed ones do.
        let max_a = arena.integer(i64::MAX).expect("room");
        let max_b = arena.integer(i64::MAX).expect("room");
        assert_ne!(max_a, max_b);
        assert_eq!(order(&arena, max_a, max_b), Ordering::Equal);
    }

    #[test]
    fn atoms_are_ordered_by_name_not_by_index() {
        let arena = arena();
        let mut atoms = AtomTable::default();
        // Interned in descending name order, so indices ascend the other way.
        let z = Word::atom(atoms.intern("zebra").expect("room"));
        let a = Word::atom(atoms.intern("aardvark").expect("room"));
        let prefix = Word::atom(atoms.intern("zeb").expect("room"));
        let run = |x, y| Compare::new(x, y).run(&arena, &arena, &atoms, &mut Budget::unlimited());
        assert_eq!(run(a, z), Ok(Step::Done(Ordering::Less)));
        assert_eq!(run(prefix, z), Ok(Step::Done(Ordering::Less)));
        assert_eq!(run(z, z), Ok(Step::Done(Ordering::Equal)));
        // An atom the table does not hold cannot be compared.
        assert_eq!(run(Word::atom(u32::MAX), z), Err(Corrupt));
    }

    #[test]
    fn binaries_are_compared_byte_by_byte_at_every_length() {
        let mut arena = arena();
        // Lengths around word boundaries and around one step's worth of
        // words; a difference at each position, and a proper prefix.
        for len in [0usize, 1, 7, 8, 9, 15, 16, 17, 127, 128, 129, 300] {
            let base: Vec<u8> = (0..len)
                .map(|i| u8::try_from(i % 200).expect("byte"))
                .collect();
            let a = arena.binary(&base).expect("room");
            let same = arena.binary(&base).expect("room");
            assert_eq!(order(&arena, a, same), Ordering::Equal, "length {len}");
            let mut longer = base.clone();
            longer.push(0);
            let longer = arena.binary(&longer).expect("room");
            assert_eq!(
                order(&arena, a, longer),
                Ordering::Less,
                "prefix of length {len}"
            );
            assert_eq!(order(&arena, longer, a), Ordering::Greater);
            for at in [0, len / 2, len.saturating_sub(1)] {
                if at >= len {
                    continue;
                }
                let mut greater = base.clone();
                greater[at] = 255;
                let greater = arena.binary(&greater).expect("room");
                assert_eq!(
                    order(&arena, a, greater),
                    Ordering::Less,
                    "length {len}, byte {at}"
                );
                assert_eq!(order(&arena, greater, a), Ordering::Greater);
            }
        }
        // The first differing byte decides, not a later or a higher one.
        let low_first = arena
            .binary(&[1, 255, 255, 255, 255, 255, 255, 255, 255])
            .expect("room");
        let high_first = arena.binary(&[2, 0, 0, 0, 0, 0, 0, 0, 0]).expect("room");
        assert_eq!(order(&arena, low_first, high_first), Ordering::Less);
    }

    #[test]
    fn a_long_binary_is_compared_in_slices() {
        let mut arena = arena();
        let atoms = AtomTable::default();
        let bytes = alloc::vec![7u8; 80_000];
        let a = arena.binary(&bytes).expect("room");
        let b = arena.binary(&bytes).expect("room");
        let mut state = Compare::new(a, b);
        let mut slices = 0;
        let result = loop {
            slices += 1;
            match state.run(&arena, &arena, &atoms, &mut Budget::new(10)) {
                Ok(Step::Done(order)) => break order,
                Ok(Step::Paused) => {}
                Err(error) => panic!("{error}"),
            }
        };
        assert_eq!(result, Ordering::Equal);
        // 10,000 words at 16 words a reduction, 10 reductions a slice.
        assert!((60..=70).contains(&slices), "{slices} slices");
    }

    #[test]
    fn deep_and_long_terms_need_no_native_stack() {
        let mut arena = Arena::new(1, 1 << 23);
        let atoms = AtomTable::default();
        // Two separate towers of 200,000 nested tuples, and two lists of
        // 200,000 elements.
        let tower = |arena: &mut Arena, top: i64| {
            let mut term = arena.integer(top).expect("room");
            for _ in 0..200_000 {
                term = arena.tuple(&[term]).expect("room");
            }
            term
        };
        let list = |arena: &mut Arena, last: i64| {
            let mut list = Word::NIL;
            for i in 0..200_000 {
                let head = arena.integer(if i == 0 { last } else { i }).expect("room");
                list = arena.cons(head, list).expect("room");
            }
            list
        };
        let (t1, t2, t3) = (
            tower(&mut arena, 1),
            tower(&mut arena, 1),
            tower(&mut arena, 2),
        );
        assert_eq!(order(&arena, t1, t2), Ordering::Equal);
        assert_eq!(order(&arena, t1, t3), Ordering::Less);
        let (l1, l2, l3) = (
            list(&mut arena, 0),
            list(&mut arena, 0),
            list(&mut arena, -1),
        );
        assert_eq!(order(&arena, l1, l2), Ordering::Equal);
        assert_eq!(order(&arena, l1, l3), Ordering::Greater);

        // Copies of both, made a few reductions at a time.
        let mut copies = Arena::new(1, 1 << 23);
        for term in [t1, l1] {
            let mut state = Copy::new(term);
            let copy = loop {
                match state.run(&arena, &mut copies, &atoms, &mut Budget::new(1000)) {
                    Ok(Step::Done(copy)) => break copy,
                    Ok(Step::Paused) => {}
                    Err(error) => panic!("{error}"),
                }
            };
            let run =
                Compare::new(term, copy).run(&arena, &copies, &atoms, &mut Budget::unlimited());
            assert_eq!(run, Ok(Step::Done(Ordering::Equal)));
        }
    }

    #[test]
    fn a_shared_term_is_small_to_hold_and_large_to_walk() {
        let mut arena = arena();
        let atoms = AtomTable::default();
        // Each level pairs the level below with itself: 60 levels are 60
        // tuples in memory and 2^60 leaves when walked.
        let build = |arena: &mut Arena| {
            let mut term = Word::NIL;
            for _ in 0..60 {
                term = arena.tuple(&[term, term]).expect("room");
            }
            term
        };
        let (a, b) = (build(&mut arena), build(&mut arena));
        assert_eq!(order(&arena, a, a), Ordering::Equal);
        // Comparing two separate ones cannot finish; it can be stopped.
        let mut state = Compare::new(a, b);
        for _ in 0..3 {
            let mut budget = Budget::new(10_000);
            assert_eq!(
                state.run(&arena, &arena, &atoms, &mut budget),
                Ok(Step::Paused)
            );
            assert!(budget.is_spent());
        }
        // Copying it runs into the destination's limit instead of memory.
        let mut small = Arena::new(1, 10_000);
        let result = Copy::new(a).run(&arena, &mut small, &atoms, &mut Budget::unlimited());
        assert_eq!(result, Err(BuildError::HeapLimit));
        assert!(small.used() <= 10_000);
    }

    #[test]
    fn words_that_are_not_terms_are_reported() {
        let mut arena = arena();
        let atoms = AtomTable::default();
        let bad = Word::boxed(999).expect("fits");
        let tuple = arena.tuple(&[Word::NIL]).expect("room");
        let run = |a, b| Compare::new(a, b).run(&arena, &arena, &atoms, &mut Budget::unlimited());
        assert_eq!(run(bad, tuple), Err(Corrupt));
        assert_eq!(run(tuple, bad), Err(Corrupt));
        // Also against itself, where no sub-term is looked at.
        assert_eq!(run(bad, bad), Err(Corrupt));
        assert_eq!(run(tuple, tuple), Ok(Step::Done(Ordering::Equal)));
        let mut destination = Arena::new(1, 100);
        let copy = Copy::new(bad).run(&arena, &mut destination, &atoms, &mut Budget::unlimited());
        assert_eq!(copy, Err(BuildError::BadArg));
    }

    #[test]
    fn an_equal_result_is_known_without_a_further_step() {
        let mut arena = arena();
        let atoms = AtomTable::default();
        let one = arena.integer(1).expect("room");
        let mut pairs = Vec::new();
        // Empty collections have nothing to walk: one reduction each.
        pairs.push((
            arena.tuple(&[]).expect("room"),
            arena.tuple(&[]).expect("room"),
            1,
        ));
        let (m1, m2) = (
            arena.map_from_sorted(&[], &[]).expect("room"),
            arena.map_from_sorted(&[], &[]).expect("room"),
        );
        pairs.push((m1, m2, 1));
        let (c1, c2) = (
            arena.closure(&[1; 32], 0, &[]).expect("room"),
            arena.closure(&[1; 32], 0, &[]).expect("room"),
        );
        pairs.push((c1, c2, 1));
        // {1, 1}: one step for the tuples, then for each element one step
        // to take the pair and one to compare it.
        let (t1, t2) = (
            arena.tuple(&[one, one]).expect("room"),
            arena.tuple(&[one, one]).expect("room"),
        );
        pairs.push((t1, t2, 5));
        let (l1, l2) = (
            arena.cons(one, Word::NIL).expect("room"),
            arena.cons(one, Word::NIL).expect("room"),
        );
        pairs.push((l1, l2, 3));
        for (a, b, reductions) in pairs {
            // Exactly that many reductions finish it, with nothing left...
            let mut budget = Budget::new(reductions);
            let run = Compare::new(a, b).run(&arena, &arena, &atoms, &mut budget);
            assert_eq!(
                run,
                Ok(Step::Done(Ordering::Equal)),
                "{reductions} reductions"
            );
            assert_eq!(budget.left(), 0);
            // ...and one fewer does not.
            let run =
                Compare::new(a, b).run(&arena, &arena, &atoms, &mut Budget::new(reductions - 1));
            assert_eq!(run, Ok(Step::Paused));
        }
    }

    #[test]
    fn a_large_object_is_copied_a_block_at_a_time() {
        let mut arena = arena();
        let atoms = AtomTable::default();
        let binary = arena.binary(&alloc::vec![9u8; 80_000]).expect("room");
        let elements = alloc::vec![Word::NIL; 60_000];
        let tuple = arena.tuple(&elements).expect("room");
        for (term, least_slices) in [(binary, 60), (tuple, 300)] {
            let mut destination = Arena::new(1, 1 << 20);
            let mut state = Copy::new(term);
            let mut slices = 0;
            let copy = loop {
                slices += 1;
                let before = destination.used();
                let mut budget = Budget::new(10);
                let step = state.run(&arena, &mut destination, &atoms, &mut budget);
                // Ten reductions never move more than eleven blocks.
                assert!(
                    destination.used() - before <= 11 * 16 + 1,
                    "one slice moved too much"
                );
                match step {
                    Ok(Step::Done(copy)) => break copy,
                    Ok(Step::Paused) => assert!(budget.is_spent()),
                    Err(error) => panic!("{error}"),
                }
            };
            assert!(slices >= least_slices, "{slices} slices");
            let run = Compare::new(term, copy).run(
                &arena,
                &destination,
                &atoms,
                &mut Budget::unlimited(),
            );
            assert_eq!(run, Ok(Step::Done(Ordering::Equal)));
        }
    }

    #[test]
    fn an_atom_the_shard_does_not_have_is_refused() {
        let mut arena = arena();
        let atoms = AtomTable::default();
        let unknown = Word::atom(u32::MAX);
        let holder = arena.tuple(&[unknown]).expect("room");
        let run = |a, b| Compare::new(a, b).run(&arena, &arena, &atoms, &mut Budget::unlimited());
        assert_eq!(run(unknown, unknown), Err(Corrupt));
        assert_eq!(run(unknown, Word::NIL), Err(Corrupt));
        assert_eq!(run(Word::NIL, unknown), Err(Corrupt));
        let mut destination = Arena::new(1, 100);
        for term in [unknown, holder] {
            let copy =
                Copy::new(term).run(&arena, &mut destination, &atoms, &mut Budget::unlimited());
            assert_eq!(copy, Err(BuildError::BadArg));
        }
    }

    #[test]
    fn a_spent_budget_does_no_work() {
        let mut arena = arena();
        let atoms = AtomTable::default();
        let tuple = arena.tuple(&[Word::NIL]).expect("room");
        let mut compare = Compare::new(tuple, Word::NIL);
        let paused = compare.run(&arena, &arena, &atoms, &mut Budget::new(0));
        assert_eq!(paused, Ok(Step::Paused));
        let mut destination = Arena::new(1, 100);
        let mut copy = Copy::new(tuple);
        assert_eq!(
            copy.run(&arena, &mut destination, &atoms, &mut Budget::new(0)),
            Ok(Step::Paused)
        );
        assert_eq!(destination.used(), 0);
        // And both finish when given one.
        let done = compare.run(&arena, &arena, &atoms, &mut Budget::unlimited());
        assert_eq!(done, Ok(Step::Done(Ordering::Less)));
        assert!(matches!(
            copy.run(&arena, &mut destination, &atoms, &mut Budget::unlimited()),
            Ok(Step::Done(_))
        ));
    }
}
