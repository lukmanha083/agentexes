//! Terms: the values of RAVM (contract 01).
//!
//! [`Term`] is an owned tree, used by the toolchain, by module constants and
//! by tests. The virtual machine keeps terms in per-actor arenas instead
//! (`ravm-core`, M2); both follow the same contract.
//!
//! Terms can be nested without limit, so nothing here uses native recursion:
//! comparing, cloning, printing and dropping all use an explicit work stack.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::convert::Infallible;
use core::fmt;
use core::num::NonZeroU64;

/// Greatest number of elements in a tuple.
pub const MAX_TUPLE_SIZE: usize = 65_535;
/// Greatest number of terms a closure captures.
pub const MAX_CAPTURED: usize = 255;
/// Greatest length of an atom name, in bytes.
pub const MAX_ATOM_BYTES: usize = 255;
/// Greatest number of entries in a map, and of bytes in a binary.
pub const MAX_LENGTH: u64 = u32::MAX as u64;
/// Length of a module hash, in bytes.
pub const HASH_BYTES: usize = 32;

/// The twelve term types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermType {
    /// Signed 64-bit integer.
    Integer,
    /// Finite binary64, never −0.0.
    Float,
    /// A name.
    Atom,
    /// A unique token.
    Reference,
    /// An actor's identity.
    Pid,
    /// Permission to use a host resource.
    Capability,
    /// A function with captured terms.
    Closure,
    /// A fixed sequence of terms.
    Tuple,
    /// The empty list.
    Nil,
    /// A non-empty list.
    List,
    /// Key–value pairs with distinct keys.
    Map,
    /// A sequence of bytes.
    Binary,
}

impl TermType {
    /// The RTF tag byte of this type (contract 02 §3).
    #[must_use]
    pub fn tag(self) -> u8 {
        match self {
            Self::Integer => 0x01,
            Self::Float => 0x02,
            Self::Atom => 0x03,
            Self::Reference => 0x04,
            Self::Pid => 0x05,
            Self::Capability => 0x06,
            Self::Closure => 0x07,
            Self::Tuple => 0x08,
            Self::Nil => 0x09,
            Self::List => 0x0A,
            Self::Map => 0x0B,
            Self::Binary => 0x0C,
        }
    }

    /// The type an RTF tag byte stands for, if the tag is assigned.
    #[must_use]
    pub fn from_tag(tag: u8) -> Option<Self> {
        Some(match tag {
            0x01 => Self::Integer,
            0x02 => Self::Float,
            0x03 => Self::Atom,
            0x04 => Self::Reference,
            0x05 => Self::Pid,
            0x06 => Self::Capability,
            0x07 => Self::Closure,
            0x08 => Self::Tuple,
            0x09 => Self::Nil,
            0x0A => Self::List,
            0x0B => Self::Map,
            0x0C => Self::Binary,
            _ => return None,
        })
    }

    /// Position in the order across types (contract 01 §3.1). Integer and
    /// Float share a rank.
    #[must_use]
    pub fn rank(self) -> u8 {
        match self {
            Self::Integer | Self::Float => 0,
            Self::Atom => 1,
            Self::Reference => 2,
            Self::Closure => 3,
            Self::Capability => 4,
            Self::Pid => 5,
            Self::Tuple => 6,
            Self::Map => 7,
            Self::Nil => 8,
            Self::List => 9,
            Self::Binary => 10,
        }
    }
}

/// A float that is finite and is not −0.0 (contract 01 §1.1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Float(f64);

impl Float {
    /// Accepts `value` unless it is NaN, infinite or −0.0.
    #[must_use]
    pub fn new(value: f64) -> Option<Self> {
        let negative_zero = value == 0.0 && value.is_sign_negative();
        (value.is_finite() && !negative_zero).then_some(Self(value))
    }

    /// The value.
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

/// An atom: a name of 1–255 bytes of UTF-8 (contract 01 §1.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Atom(Box<str>);

impl Atom {
    /// Accepts `name` if it is 1–255 bytes long.
    #[must_use]
    pub fn new(name: &str) -> Option<Self> {
        (1..=MAX_ATOM_BYTES)
            .contains(&name.len())
            .then(|| Self(name.into()))
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The shape shared by Reference, Pid and Capability (contract 01 §1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id {
    /// Index of the shard that created the value.
    pub shard: u32,
    /// Serial number within that shard. Never 0.
    pub serial: NonZeroU64,
}

impl Id {
    /// Builds an identity; `None` if `serial` is 0.
    #[must_use]
    pub fn new(shard: u32, serial: u64) -> Option<Self> {
        NonZeroU64::new(serial).map(|serial| Self { shard, serial })
    }
}

/// A function of a module together with captured terms (contract 01 §1.4).
pub struct Closure {
    module: [u8; HASH_BYTES],
    function: u32,
    captured: Vec<Term>,
}

impl Closure {
    /// Builds a closure; `None` if more than 255 terms are captured.
    #[must_use]
    pub fn new(module: [u8; HASH_BYTES], function: u32, captured: Vec<Term>) -> Option<Self> {
        (captured.len() <= MAX_CAPTURED).then_some(Self {
            module,
            function,
            captured,
        })
    }

    /// Hash of the module the function belongs to.
    #[must_use]
    pub fn module(&self) -> &[u8; HASH_BYTES] {
        &self.module
    }

    /// Index of the function in its module.
    #[must_use]
    pub fn function(&self) -> u32 {
        self.function
    }

    /// The captured terms, in capture order.
    #[must_use]
    pub fn captured(&self) -> &[Term] {
        &self.captured
    }
}

/// A tuple of at most 65,535 elements.
pub struct Tuple(Vec<Term>);

impl Tuple {
    /// Builds a tuple; `None` if there are more than 65,535 elements.
    #[must_use]
    pub fn new(elements: Vec<Term>) -> Option<Self> {
        (elements.len() <= MAX_TUPLE_SIZE).then_some(Self(elements))
    }

    /// The elements, element 0 first.
    #[must_use]
    pub fn elements(&self) -> &[Term] {
        &self.0
    }
}

/// A non-empty, proper list (contract 01 §1.5).
pub struct List(Vec<Term>);

impl List {
    /// Builds a list; `None` if `elements` is empty (the empty list is
    /// [`Term::Nil`]).
    #[must_use]
    pub fn new(elements: Vec<Term>) -> Option<Self> {
        (!elements.is_empty()).then_some(Self(elements))
    }

    /// The elements, head first.
    #[must_use]
    pub fn elements(&self) -> &[Term] {
        &self.0
    }
}

/// A map: pairs with distinct keys, held in ascending key order
/// (contract 01 §1.6).
pub struct Map(Vec<(Term, Term)>);

impl Map {
    /// Builds a map from pairs in any order; `None` if two keys are equal
    /// or there are more than 2³²−1 pairs.
    #[must_use]
    pub fn new(mut pairs: Vec<(Term, Term)>) -> Option<Self> {
        if pairs.len() as u64 > MAX_LENGTH {
            return None;
        }
        pairs.sort_by(|a, b| compare(&a.0, &b.0));
        let distinct = pairs.windows(2).all(|w| match w {
            [a, b] => compare(&a.0, &b.0) == Ordering::Less,
            _ => true,
        });
        distinct.then_some(Self(pairs))
    }

    /// The pairs in ascending key order.
    #[must_use]
    pub fn pairs(&self) -> &[(Term, Term)] {
        &self.0
    }
}

/// A sequence of at most 2³²−1 bytes (contract 01 §1.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binary(Vec<u8>);

impl Binary {
    /// Builds a binary; `None` if it is longer than 2³²−1 bytes.
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        (bytes.len() as u64 <= MAX_LENGTH).then_some(Self(bytes))
    }

    /// The bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// A term (contract 01 §1).
///
/// Equality and ordering are those of contract 01 §2 and §3: there is one
/// equality, an Integer never equals a Float, and any two terms compare.
pub enum Term {
    /// Signed 64-bit integer.
    Integer(i64),
    /// Float.
    Float(Float),
    /// Atom.
    Atom(Atom),
    /// Reference.
    Reference(Id),
    /// Pid.
    Pid(Id),
    /// Capability.
    Capability(Id),
    /// Closure.
    Closure(Box<Closure>),
    /// Tuple.
    Tuple(Tuple),
    /// The empty list.
    Nil,
    /// A non-empty list.
    List(List),
    /// Map.
    Map(Map),
    /// Binary.
    Binary(Binary),
}

impl Term {
    /// An atom term; `None` if the name is not 1–255 bytes long.
    #[must_use]
    pub fn atom(name: &str) -> Option<Self> {
        Atom::new(name).map(Self::Atom)
    }

    /// A float term; `None` for NaN, an infinity or −0.0.
    #[must_use]
    pub fn float(value: f64) -> Option<Self> {
        Float::new(value).map(Self::Float)
    }

    /// A tuple term; `None` if there are more than 65,535 elements.
    #[must_use]
    pub fn tuple(elements: Vec<Term>) -> Option<Self> {
        Tuple::new(elements).map(Self::Tuple)
    }

    /// A list term. An empty vector gives [`Term::Nil`].
    #[must_use]
    pub fn list(elements: Vec<Term>) -> Self {
        List::new(elements).map_or(Self::Nil, Self::List)
    }

    /// A binary term; `None` if it is longer than 2³²−1 bytes.
    #[must_use]
    pub fn binary(bytes: Vec<u8>) -> Option<Self> {
        Binary::new(bytes).map(Self::Binary)
    }

    /// A map term; `None` if two keys are equal or there are more than
    /// 2³²−1 pairs.
    #[must_use]
    pub fn map(pairs: Vec<(Term, Term)>) -> Option<Self> {
        Map::new(pairs).map(Self::Map)
    }

    /// The type of this term.
    #[must_use]
    pub fn term_type(&self) -> TermType {
        match self {
            Self::Integer(_) => TermType::Integer,
            Self::Float(_) => TermType::Float,
            Self::Atom(_) => TermType::Atom,
            Self::Reference(_) => TermType::Reference,
            Self::Pid(_) => TermType::Pid,
            Self::Capability(_) => TermType::Capability,
            Self::Closure(_) => TermType::Closure,
            Self::Tuple(_) => TermType::Tuple,
            Self::Nil => TermType::Nil,
            Self::List(_) => TermType::List,
            Self::Map(_) => TermType::Map,
            Self::Binary(_) => TermType::Binary,
        }
    }

    /// Moves this term's direct children onto `stack`, leaving it childless.
    fn take_children(&mut self, stack: &mut Vec<Term>) {
        match self {
            Self::Closure(closure) => stack.append(&mut closure.captured),
            Self::Tuple(tuple) => stack.append(&mut tuple.0),
            Self::List(list) => stack.append(&mut list.0),
            Self::Map(map) => {
                for (key, value) in map.0.drain(..) {
                    stack.push(key);
                    stack.push(value);
                }
            }
            _ => {}
        }
    }

    fn has_children(&self) -> bool {
        match self {
            Self::Closure(closure) => !closure.captured.is_empty(),
            Self::Tuple(tuple) => !tuple.0.is_empty(),
            Self::List(list) => !list.0.is_empty(),
            Self::Map(map) => !map.0.is_empty(),
            _ => false,
        }
    }
}

/// Dropping a deep term must not recurse: children are moved to a work stack
/// and released one at a time.
impl Drop for Term {
    fn drop(&mut self) {
        if !self.has_children() {
            return;
        }
        let mut stack = Vec::new();
        self.take_children(&mut stack);
        while let Some(mut term) = stack.pop() {
            term.take_children(&mut stack);
        }
    }
}

// ---------------------------------------------------------------------------
// Building terms bottom-up without recursion
// ---------------------------------------------------------------------------

/// What a partly built container will become.
pub(crate) enum Shape {
    Tuple,
    List,
    Map,
    Closure {
        module: [u8; HASH_BYTES],
        function: u32,
    },
}

struct Partial {
    shape: Shape,
    remaining: u64,
    items: Vec<Term>,
}

/// Assembles a term from its parts in encoding order: a container is
/// announced with [`Builder::begin`] and completes by itself once it has
/// received the announced number of terms.
///
/// Callers guarantee that counts respect the limits of each shape.
pub(crate) struct Builder {
    stack: Vec<Partial>,
}

impl Builder {
    pub(crate) fn new() -> Self {
        Self { stack: Vec::new() }
    }

    /// Opens a container that will hold `count` terms (for a map, twice its
    /// number of pairs). Nothing is reserved for `count`: memory grows only
    /// as terms actually arrive, so a hostile count cannot reserve more than
    /// the input can deliver.
    pub(crate) fn begin<E>(
        &mut self,
        shape: Shape,
        count: u64,
        check_keys: &mut impl FnMut(&Term, &Term) -> Result<(), E>,
    ) -> Result<Option<Term>, E> {
        if count == 0 {
            return self.push(finish(shape, Vec::new()), check_keys);
        }
        self.stack.push(Partial {
            shape,
            remaining: count,
            items: Vec::new(),
        });
        Ok(None)
    }

    /// Adds a finished term to the innermost open container. Returns the
    /// whole term once nothing is open any more.
    ///
    /// `check_keys(previous, next)` is called for every map key after the
    /// first, with the key before it.
    pub(crate) fn push<E>(
        &mut self,
        mut term: Term,
        check_keys: &mut impl FnMut(&Term, &Term) -> Result<(), E>,
    ) -> Result<Option<Term>, E> {
        loop {
            let Some(top) = self.stack.last_mut() else {
                return Ok(Some(term));
            };
            if matches!(top.shape, Shape::Map) && top.items.len().is_multiple_of(2) {
                let previous = top
                    .items
                    .len()
                    .checked_sub(2)
                    .and_then(|i| top.items.get(i));
                if let Some(previous) = previous {
                    check_keys(previous, &term)?;
                }
            }
            top.items.push(term);
            top.remaining -= 1;
            if top.remaining > 0 {
                return Ok(None);
            }
            let Some(done) = self.stack.pop() else {
                return Ok(None);
            };
            term = finish(done.shape, done.items);
        }
    }
}

fn finish(shape: Shape, items: Vec<Term>) -> Term {
    match shape {
        Shape::Tuple => Term::Tuple(Tuple(items)),
        Shape::List => List::new(items).map_or(Term::Nil, Term::List),
        Shape::Map => {
            let mut pairs = Vec::with_capacity(items.len() / 2);
            let mut items = items.into_iter();
            while let (Some(key), Some(value)) = (items.next(), items.next()) {
                pairs.push((key, value));
            }
            Term::Map(Map(pairs))
        }
        Shape::Closure { module, function } => Term::Closure(Box::new(Closure {
            module,
            function,
            captured: items,
        })),
    }
}

impl Clone for Term {
    fn clone(&self) -> Self {
        let mut builder = Builder::new();
        let mut unchecked = |_: &Term, _: &Term| Ok::<(), Infallible>(());
        let mut stack = alloc::vec![self];
        while let Some(term) = stack.pop() {
            let step = match term {
                Self::Integer(n) => builder.push(Self::Integer(*n), &mut unchecked),
                Self::Float(f) => builder.push(Self::Float(*f), &mut unchecked),
                Self::Atom(a) => builder.push(Self::Atom(a.clone()), &mut unchecked),
                Self::Reference(id) => builder.push(Self::Reference(*id), &mut unchecked),
                Self::Pid(id) => builder.push(Self::Pid(*id), &mut unchecked),
                Self::Capability(id) => builder.push(Self::Capability(*id), &mut unchecked),
                Self::Nil => builder.push(Self::Nil, &mut unchecked),
                Self::Binary(bytes) => builder.push(Self::Binary(bytes.clone()), &mut unchecked),
                Self::Closure(closure) => {
                    stack.extend(closure.captured.iter().rev());
                    let shape = Shape::Closure {
                        module: closure.module,
                        function: closure.function,
                    };
                    builder.begin(shape, closure.captured.len() as u64, &mut unchecked)
                }
                Self::Tuple(tuple) => {
                    stack.extend(tuple.0.iter().rev());
                    builder.begin(Shape::Tuple, tuple.0.len() as u64, &mut unchecked)
                }
                Self::List(list) => {
                    stack.extend(list.0.iter().rev());
                    builder.begin(Shape::List, list.0.len() as u64, &mut unchecked)
                }
                Self::Map(map) => {
                    for (key, value) in map.0.iter().rev() {
                        stack.push(value);
                        stack.push(key);
                    }
                    builder.begin(Shape::Map, 2 * map.0.len() as u64, &mut unchecked)
                }
            };
            match step {
                Ok(Some(whole)) => return whole,
                Ok(None) => {}
                Err(never) => match never {},
            }
        }
        // Not reached: the walk above always completes the outermost term.
        Self::Nil
    }
}

// ---------------------------------------------------------------------------
// Equality and order
// ---------------------------------------------------------------------------

enum Frame<'a> {
    /// Elements pairwise; `tail` decides if every compared pair is equal.
    Elements {
        a: &'a [Term],
        b: &'a [Term],
        next: usize,
        tail: Ordering,
    },
    /// Keys of two maps of equal size, then their values.
    Keys {
        a: &'a [(Term, Term)],
        b: &'a [(Term, Term)],
        next: usize,
    },
    Values {
        a: &'a [(Term, Term)],
        b: &'a [(Term, Term)],
        next: usize,
    },
}

/// Compares two terms in the total order of contract 01 §3.
///
/// The result is `Equal` exactly when the terms are equal under contract 01
/// §2. The work is at most proportional to the size of the smaller term.
#[must_use]
pub fn compare(a: &Term, b: &Term) -> Ordering {
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut pair = Some((a, b));
    loop {
        if let Some((x, y)) = pair.take() {
            let order = compare_heads(x, y, &mut stack);
            if order != Ordering::Equal {
                return order;
            }
        }
        let Some(frame) = stack.last_mut() else {
            return Ordering::Equal;
        };
        match frame {
            Frame::Elements { a, b, next, tail } => {
                if let (Some(x), Some(y)) = (a.get(*next), b.get(*next)) {
                    *next += 1;
                    pair = Some((x, y));
                } else {
                    let tail = *tail;
                    stack.pop();
                    if tail != Ordering::Equal {
                        return tail;
                    }
                }
            }
            Frame::Keys { a, b, next } => {
                if let (Some(x), Some(y)) = (a.get(*next), b.get(*next)) {
                    *next += 1;
                    pair = Some((&x.0, &y.0));
                } else {
                    *frame = Frame::Values { a, b, next: 0 };
                }
            }
            Frame::Values { a, b, next } => {
                if let (Some(x), Some(y)) = (a.get(*next), b.get(*next)) {
                    *next += 1;
                    pair = Some((&x.1, &y.1));
                } else {
                    stack.pop();
                }
            }
        }
    }
}

/// Compares everything about two terms except their children. If the result
/// is `Equal` and the terms have children, a frame for them is pushed.
fn compare_heads<'a>(x: &'a Term, y: &'a Term, stack: &mut Vec<Frame<'a>>) -> Ordering {
    let ranks = x.term_type().rank().cmp(&y.term_type().rank());
    if ranks != Ordering::Equal {
        return ranks;
    }
    match (x, y) {
        (Term::Integer(a), Term::Integer(b)) => a.cmp(b),
        (Term::Float(a), Term::Float(b)) => a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal),
        (Term::Integer(a), Term::Float(b)) => integer_against_float(*a, b.0),
        (Term::Float(a), Term::Integer(b)) => integer_against_float(*b, a.0).reverse(),
        (Term::Atom(a), Term::Atom(b)) => a.0.as_bytes().cmp(b.0.as_bytes()),
        (Term::Reference(a), Term::Reference(b))
        | (Term::Pid(a), Term::Pid(b))
        | (Term::Capability(a), Term::Capability(b)) => a.cmp(b),
        (Term::Binary(a), Term::Binary(b)) => a.0.cmp(&b.0),
        (Term::Closure(a), Term::Closure(b)) => {
            let head = a
                .module
                .cmp(&b.module)
                .then(a.function.cmp(&b.function))
                .then(a.captured.len().cmp(&b.captured.len()));
            if head == Ordering::Equal {
                stack.push(Frame::Elements {
                    a: &a.captured,
                    b: &b.captured,
                    next: 0,
                    tail: Ordering::Equal,
                });
            }
            head
        }
        (Term::Tuple(a), Term::Tuple(b)) => {
            let head = a.0.len().cmp(&b.0.len());
            if head == Ordering::Equal {
                stack.push(Frame::Elements {
                    a: &a.0,
                    b: &b.0,
                    next: 0,
                    tail: Ordering::Equal,
                });
            }
            head
        }
        (Term::List(a), Term::List(b)) => {
            // Elements first; the shorter list is smaller only if it is a
            // prefix of the other.
            let tail = a.0.len().cmp(&b.0.len());
            stack.push(Frame::Elements {
                a: &a.0,
                b: &b.0,
                next: 0,
                tail,
            });
            Ordering::Equal
        }
        (Term::Map(a), Term::Map(b)) => {
            let head = a.0.len().cmp(&b.0.len());
            if head == Ordering::Equal {
                stack.push(Frame::Keys {
                    a: &a.0,
                    b: &b.0,
                    next: 0,
                });
            }
            head
        }
        // Same rank and not matched above: both Nil.
        _ => Ordering::Equal,
    }
}

/// Exact comparison of an Integer with a Float (contract 01 §3.3).
#[must_use]
pub fn integer_against_float(a: i64, b: f64) -> Ordering {
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    if b >= TWO_POW_63 {
        return Ordering::Less;
    }
    if b < -TWO_POW_63 {
        return Ordering::Greater;
    }
    // In range, so the cast is exactly `b` rounded toward zero.
    let truncated = b as i64;
    match a.cmp(&truncated) {
        Ordering::Equal => {
            let has_fraction = (truncated as f64) != b;
            if has_fraction && b < 0.0 {
                Ordering::Greater
            } else {
                // Either `b` lies above `a`, or they are numerically the
                // same and the Integer is the smaller.
                Ordering::Less
            }
        }
        order => order,
    }
}

impl PartialEq for Term {
    fn eq(&self, other: &Self) -> bool {
        compare(self, other) == Ordering::Equal
    }
}

impl Eq for Term {}

impl PartialOrd for Term {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Term {
    fn cmp(&self, other: &Self) -> Ordering {
        compare(self, other)
    }
}

// ---------------------------------------------------------------------------
// Printing
// ---------------------------------------------------------------------------

enum Piece<'a> {
    Term(&'a Term),
    Text(&'static str),
}

fn push_sequence<'a>(stack: &mut Vec<Piece<'a>>, items: &'a [Term], close: &'static str) {
    stack.push(Piece::Text(close));
    for (index, item) in items.iter().enumerate().rev() {
        stack.push(Piece::Term(item));
        if index > 0 {
            stack.push(Piece::Text(", "));
        }
    }
}

/// Whether `c` may appear in an atom written without quotes, after its
/// first character.
#[must_use]
pub fn is_plain_atom_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '.')
}

fn is_plain_atom(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase()) && chars.all(is_plain_atom_char)
}

/// Writes an atom name as text: bare if it starts with a lowercase ASCII
/// letter and continues with letters, digits, `_`, `@` or `.`; otherwise in
/// single quotes, with `'`, `\\` and control characters escaped. This is the
/// form RASM reads back.
pub fn write_atom(name: &str, out: &mut impl fmt::Write) -> fmt::Result {
    if is_plain_atom(name) {
        return out.write_str(name);
    }
    out.write_char('\'')?;
    for c in name.chars() {
        match c {
            '\'' => out.write_str("\\'")?,
            '\\' => out.write_str("\\\\")?,
            '\n' => out.write_str("\\n")?,
            c if c.is_control() => write!(out, "\\u{{{:x}}}", u32::from(c))?,
            c => out.write_char(c)?,
        }
    }
    out.write_char('\'')
}

/// Erlang-like notation, for tests and diagnostics.
impl fmt::Debug for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut stack = alloc::vec![Piece::Term(self)];
        while let Some(piece) = stack.pop() {
            let term = match piece {
                Piece::Text(text) => {
                    f.write_str(text)?;
                    continue;
                }
                Piece::Term(term) => term,
            };
            match term {
                Term::Integer(n) => write!(f, "{n}")?,
                Term::Float(x) => write!(f, "{:?}", x.0)?,
                Term::Atom(atom) => write_atom(&atom.0, f)?,
                Term::Reference(id) => write!(f, "#Ref<{}.{}>", id.shard, id.serial)?,
                Term::Pid(id) => write!(f, "<{}.{}>", id.shard, id.serial)?,
                Term::Capability(id) => write!(f, "#Cap<{}.{}>", id.shard, id.serial)?,
                Term::Nil => f.write_str("[]")?,
                Term::Binary(binary) => {
                    f.write_str("<<")?;
                    for (index, byte) in binary.0.iter().enumerate() {
                        if index > 0 {
                            f.write_str(",")?;
                        }
                        write!(f, "{byte}")?;
                    }
                    f.write_str(">>")?;
                }
                Term::Closure(closure) => {
                    f.write_str("#Fun<")?;
                    for byte in closure.module.iter().take(4) {
                        write!(f, "{byte:02x}")?;
                    }
                    write!(f, ".{}>[", closure.function)?;
                    push_sequence(&mut stack, &closure.captured, "]");
                }
                Term::Tuple(tuple) => {
                    f.write_str("{")?;
                    push_sequence(&mut stack, &tuple.0, "}");
                }
                Term::List(list) => {
                    f.write_str("[")?;
                    push_sequence(&mut stack, &list.0, "]");
                }
                Term::Map(map) => {
                    f.write_str("#{")?;
                    stack.push(Piece::Text("}"));
                    for (index, (key, value)) in map.0.iter().enumerate().rev() {
                        stack.push(Piece::Term(value));
                        stack.push(Piece::Text(" => "));
                        stack.push(Piece::Term(key));
                        if index > 0 {
                            stack.push(Piece::Text(", "));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(name: &str) -> Term {
        Term::atom(name).expect("valid atom")
    }

    fn float(value: f64) -> Term {
        Term::float(value).expect("valid float")
    }

    fn binary(bytes: Vec<u8>) -> Term {
        Term::binary(bytes).expect("short binary")
    }

    fn id(shard: u32, serial: u64) -> Id {
        Id::new(shard, serial).expect("non-zero serial")
    }

    #[test]
    fn floats_reject_what_the_contract_excludes() {
        assert!(Float::new(f64::NAN).is_none());
        assert!(Float::new(f64::INFINITY).is_none());
        assert!(Float::new(f64::NEG_INFINITY).is_none());
        assert!(Float::new(-0.0).is_none());
        assert!(Float::new(0.0).is_some());
    }

    #[test]
    fn constructors_enforce_limits() {
        assert!(Atom::new("").is_none());
        assert!(Atom::new(&"a".repeat(255)).is_some());
        assert!(Atom::new(&"a".repeat(256)).is_none());
        assert!(Id::new(0, 0).is_none());
        assert!(Tuple::new(alloc::vec![Term::Nil; 65_536]).is_none());
        assert!(Closure::new([0; 32], 0, alloc::vec![Term::Nil; 256]).is_none());
        assert_eq!(Term::list(Vec::new()), Term::Nil);
        let duplicate = alloc::vec![(Term::Integer(1), Term::Nil), (Term::Integer(1), Term::Nil)];
        assert!(Term::map(duplicate).is_none());
    }

    #[test]
    fn order_across_types_follows_the_contract() {
        let closure = Closure::new([0; 32], 0, Vec::new()).expect("closure");
        let ascending = [
            Term::Integer(5),
            atom("a"),
            Term::Reference(id(0, 1)),
            Term::Closure(Box::new(closure)),
            Term::Capability(id(0, 1)),
            Term::Pid(id(0, 1)),
            Term::tuple(Vec::new()).expect("tuple"),
            Term::map(Vec::new()).expect("map"),
            Term::Nil,
            Term::list(alloc::vec![Term::Integer(0)]),
            binary(Vec::new()),
        ];
        for (i, low) in ascending.iter().enumerate() {
            for high in ascending.iter().skip(i + 1) {
                assert_eq!(compare(low, high), Ordering::Less, "{low:?} < {high:?}");
                assert_eq!(compare(high, low), Ordering::Greater, "{high:?} > {low:?}");
            }
        }
    }

    #[test]
    fn integers_and_floats_compare_exactly() {
        assert!(Term::Integer(1) < float(1.0));
        assert_ne!(Term::Integer(1), float(1.0));
        assert!(Term::Integer(1) < float(1.5));
        assert!(Term::Integer(2) > float(1.5));
        assert!(Term::Integer(-1) > float(-1.5));
        assert!(Term::Integer(-2) < float(-1.5));
        assert!(float(0.5) > Term::Integer(0));
        assert!(float(-0.5) < Term::Integer(0));
        // 2^53 + 1 is not representable as a float; a lossy comparison
        // would call these equal.
        assert!(Term::Integer(9_007_199_254_740_993) > float(9_007_199_254_740_992.0));
        assert!(Term::Integer(i64::MAX) < float(9_223_372_036_854_775_808.0));
        assert!(Term::Integer(i64::MIN) < float(-9_223_372_036_854_775_808.0));
        assert!(Term::Integer(i64::MIN) > float(-1.0e19));
    }

    #[test]
    fn order_within_types_follows_the_contract() {
        assert!(atom("ab") < atom("abc"));
        assert!(atom("b") > atom("abc"));
        assert!(Term::Pid(id(1, 9)) < Term::Pid(id(2, 1)));
        let one = || Term::Integer(1);
        let two = || Term::Integer(2);
        // Tuples: size first.
        let tuple = |elements| Term::tuple(elements).expect("tuple");
        assert!(tuple(alloc::vec![two()]) < tuple(alloc::vec![one(), one()]));
        // Lists: elements first, then a prefix is smaller.
        assert!(Term::list(alloc::vec![one(), one()]) < Term::list(alloc::vec![two()]));
        assert!(Term::list(alloc::vec![one()]) < Term::list(alloc::vec![one(), one()]));
        // Maps: size, then keys, then values.
        let map = |pairs| Term::map(pairs).expect("map");
        assert!(
            map(alloc::vec![(two(), one())]) < map(alloc::vec![(one(), one()), (two(), one())])
        );
        assert!(map(alloc::vec![(one(), two())]) < map(alloc::vec![(two(), one())]));
        assert!(map(alloc::vec![(one(), one())]) < map(alloc::vec![(one(), two())]));
        assert!(binary(alloc::vec![1]) < binary(alloc::vec![1, 0]));
    }

    #[test]
    fn maps_are_held_in_key_order() {
        let map = Map::new(alloc::vec![
            (atom("b"), Term::Integer(2)),
            (Term::Integer(7), Term::Integer(1)),
            (atom("a"), Term::Integer(3)),
        ])
        .expect("distinct keys");
        let keys: Vec<&Term> = map.pairs().iter().map(|(key, _)| key).collect();
        assert_eq!(keys, [&Term::Integer(7), &atom("a"), &atom("b")]);
    }

    #[test]
    fn printing_is_erlang_like() {
        let term = Term::tuple(alloc::vec![
            atom("ok"),
            Term::list(alloc::vec![Term::Integer(1), float(1.5)]),
            Term::map(alloc::vec![(atom("Key"), binary(alloc::vec![104, 105]))]).expect("map"),
            Term::Pid(id(3, 300)),
        ])
        .expect("tuple");
        assert_eq!(
            alloc::format!("{term:?}"),
            "{ok, [1, 1.5], #{'Key' => <<104,105>>}, <3.300>}"
        );
    }

    #[test]
    fn deep_terms_do_not_use_the_native_stack() {
        let mut deep = Term::Nil;
        for _ in 0..200_000 {
            deep = Term::list(alloc::vec![deep]);
        }
        let copy = deep.clone();
        assert_eq!(deep, copy);
        assert!(alloc::format!("{deep:?}").len() > 400_000);
        drop(deep);
        drop(copy);
    }

    #[test]
    fn deep_maps_and_closures_are_dropped_without_the_native_stack() {
        let mut deep = Term::Nil;
        for _ in 0..200_000 {
            deep = Term::map(alloc::vec![(Term::Integer(0), deep)]).expect("map");
        }
        drop(deep);
        let mut deep = Term::Nil;
        for _ in 0..200_000 {
            let closure = Closure::new([0; 32], 0, alloc::vec![deep]).expect("closure");
            deep = Term::Closure(Box::new(closure));
        }
        drop(deep);
    }

    #[test]
    fn floats_and_closures_compare_by_what_they_hold() {
        assert!(float(1.0) < float(2.0));
        assert!(float(2.0) > float(1.0));
        assert_ne!(float(1.0), float(2.0));
        let closure = |function, captured| {
            Term::Closure(Box::new(
                Closure::new([0; 32], function, captured).expect("closure"),
            ))
        };
        let one = || alloc::vec![Term::Integer(1)];
        let two = || alloc::vec![Term::Integer(2)];
        assert_eq!(closure(0, one()), closure(0, one()));
        assert!(closure(0, one()) < closure(0, two()));
        assert!(closure(0, two()) < closure(1, one()));
        assert!(closure(0, two()) < closure(0, alloc::vec![Term::Integer(1); 2]));
    }
}
