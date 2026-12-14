//! The 64-bit word (contract 01 §6.1 and §6.2).
//!
//! A term is one word. Its low three bits are a tag; the rest is a value or
//! the index of an object in the owning actor's arena. The same type also
//! holds the words inside an object that are not terms: a header, the bits
//! of a float, eight bytes of a binary.

/// Bits used by the tag.
const TAG_BITS: u32 = 3;
const TAG_MASK: u64 = (1 << TAG_BITS) - 1;

const TAG_HEADER: u64 = 0b000;
const TAG_SMALL_INT: u64 = 0b001;
const TAG_ATOM: u64 = 0b010;
const TAG_NIL: u64 = 0b011;
const TAG_LIST: u64 = 0b100;
const TAG_BOXED: u64 = 0b101;
const TAG_LOCAL_PID: u64 = 0b110;
const TAG_FORWARD: u64 = 0b111;

/// Bits of a header that hold the object kind, above the tag.
const KIND_BITS: u32 = 8;
const KIND_MASK: u64 = (1 << KIND_BITS) - 1;
const LENGTH_SHIFT: u32 = TAG_BITS + KIND_BITS;

/// The smallest integer held in a word without allocating: −2⁶⁰.
pub const MIN_SMALL_INT: i64 = -(1 << 60);
/// The greatest integer held in a word without allocating: 2⁶⁰ − 1.
pub const MAX_SMALL_INT: i64 = (1 << 60) - 1;
/// The greatest value that fits beside a tag: an arena index, or the serial
/// of a Pid held in the word itself.
pub const MAX_PAYLOAD: u64 = (1 << (64 - TAG_BITS)) - 1;
/// The greatest length a header can hold.
pub const MAX_HEADER_LENGTH: u64 = (1 << (64 - LENGTH_SHIFT)) - 1;

/// What a boxed object is: the kind field of its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An integer outside the small range. One word: the `i64`.
    Integer = 1,
    /// A float. One word: its bits.
    Float = 2,
    /// A tuple. One term per element.
    Tuple = 3,
    /// A map. The keys in ascending order, then the values in that order.
    Map = 4,
    /// A binary. Its bytes, eight to a word, first byte lowest.
    Binary = 5,
    /// A closure. Four words of module hash, the function index, then the
    /// captured terms.
    Closure = 6,
    /// A reference. Two words: shard, serial.
    Reference = 7,
    /// A Pid that does not fit a word. Two words: shard, serial.
    Pid = 8,
    /// A capability. Two words: shard, serial.
    Capability = 9,
}

impl Kind {
    fn from_bits(bits: u64) -> Option<Self> {
        Some(match bits {
            1 => Self::Integer,
            2 => Self::Float,
            3 => Self::Tuple,
            4 => Self::Map,
            5 => Self::Binary,
            6 => Self::Closure,
            7 => Self::Reference,
            8 => Self::Pid,
            9 => Self::Capability,
            _ => return None,
        })
    }

    /// How many words follow a header of this kind with length field
    /// `length`. `None` if that does not fit a `usize`.
    #[must_use]
    pub fn payload_words(self, length: u64) -> Option<usize> {
        let words = match self {
            Self::Integer | Self::Float => 1,
            Self::Reference | Self::Pid | Self::Capability => 2,
            Self::Tuple => length,
            Self::Map => length.checked_mul(2)?,
            Self::Binary => length.div_ceil(8),
            Self::Closure => length.checked_add(CLOSURE_FIXED_WORDS)?,
        };
        usize::try_from(words).ok()
    }
}

/// Words of a closure before its captured terms: the hash and the function.
const CLOSURE_FIXED_WORDS: u64 = 5;

/// One 64-bit word of an arena.
///
/// A word that came from one arena must not be used with another: an index
/// is relative to the arena that issued it, and nothing in the word says
/// which arena that was.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Word(u64);

/// A word taken apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decoded {
    /// A zero word, or a header with an unknown kind.
    Invalid,
    /// The first word of a boxed object.
    Header(Kind, u64),
    SmallInt(i64),
    Atom(u32),
    Nil,
    /// Index of a two-word cell: head, tail.
    List(u64),
    /// Index of a header.
    Boxed(u64),
    /// Serial of a Pid of the arena's own shard.
    LocalPid(u64),
    /// Where the collector moved an object to.
    Forward(u64),
}

impl Word {
    /// The empty list.
    pub const NIL: Self = Self(TAG_NIL);
    /// An all-zero word. Never a valid term, so memory that was not written
    /// is detected rather than misread.
    #[cfg(test)]
    pub(crate) const ZERO: Self = Self(0);

    /// An integer in the small range; `None` outside it.
    #[must_use]
    pub fn small_int(value: i64) -> Option<Self> {
        (MIN_SMALL_INT..=MAX_SMALL_INT)
            .contains(&value)
            .then(|| Self((value.cast_unsigned() << TAG_BITS) | TAG_SMALL_INT))
    }

    /// The atom with index `index` in the shard's atom table.
    #[must_use]
    pub fn atom(index: u32) -> Self {
        Self((u64::from(index) << TAG_BITS) | TAG_ATOM)
    }

    /// The integer, if this word holds one itself.
    #[must_use]
    pub fn small(self) -> Option<i64> {
        match self.decode() {
            Decoded::SmallInt(value) => Some(value),
            _ => None,
        }
    }

    /// Whether this is the empty list.
    #[must_use]
    pub fn is_nil(self) -> bool {
        self == Self::NIL
    }

    fn with_payload(payload: u64, tag: u64) -> Option<Self> {
        (payload <= MAX_PAYLOAD).then_some(Self((payload << TAG_BITS) | tag))
    }

    pub(crate) fn list(index: u64) -> Option<Self> {
        Self::with_payload(index, TAG_LIST)
    }

    pub(crate) fn boxed(index: u64) -> Option<Self> {
        Self::with_payload(index, TAG_BOXED)
    }

    pub(crate) fn local_pid(serial: u64) -> Option<Self> {
        Self::with_payload(serial, TAG_LOCAL_PID)
    }

    #[allow(dead_code)] // Used by the collector.
    pub(crate) fn forward(index: u64) -> Option<Self> {
        Self::with_payload(index, TAG_FORWARD)
    }

    pub(crate) fn header(kind: Kind, length: u64) -> Option<Self> {
        (length <= MAX_HEADER_LENGTH).then_some(Self(
            (length << LENGTH_SHIFT) | ((kind as u64) << TAG_BITS) | TAG_HEADER,
        ))
    }

    /// A word that holds plain bits, not a term.
    pub(crate) const fn raw(bits: u64) -> Self {
        Self(bits)
    }

    /// The 64 bits.
    pub(crate) const fn bits(self) -> u64 {
        self.0
    }

    pub(crate) fn decode(self) -> Decoded {
        let payload = self.0 >> TAG_BITS;
        match self.0 & TAG_MASK {
            TAG_HEADER => match Kind::from_bits(payload & KIND_MASK) {
                Some(kind) => Decoded::Header(kind, self.0 >> LENGTH_SHIFT),
                None => Decoded::Invalid,
            },
            // An arithmetic shift restores the sign.
            TAG_SMALL_INT => Decoded::SmallInt(self.0.cast_signed() >> TAG_BITS),
            TAG_ATOM => match u32::try_from(payload) {
                Ok(index) => Decoded::Atom(index),
                Err(_) => Decoded::Invalid,
            },
            TAG_NIL if payload == 0 => Decoded::Nil,
            TAG_NIL => Decoded::Invalid,
            TAG_LIST => Decoded::List(payload),
            TAG_BOXED => Decoded::Boxed(payload),
            TAG_LOCAL_PID => Decoded::LocalPid(payload),
            _ => Decoded::Forward(payload),
        }
    }
}

impl core::fmt::Debug for Word {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Word({:#018x}: {:?})", self.0, self.decode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_integers_keep_their_value_and_sign() {
        for value in [0, 1, -1, 42, -42, MAX_SMALL_INT, MIN_SMALL_INT] {
            let word = Word::small_int(value).expect("in range");
            assert_eq!(word.decode(), Decoded::SmallInt(value));
        }
        assert_eq!(Word::small_int(MAX_SMALL_INT + 1), None);
        assert_eq!(Word::small_int(MIN_SMALL_INT - 1), None);
        assert_eq!(Word::small_int(i64::MAX), None);
        assert_eq!(Word::small_int(i64::MIN), None);
    }

    #[test]
    fn each_tag_decodes_to_what_was_encoded() {
        assert_eq!(Word::NIL.decode(), Decoded::Nil);
        assert_eq!(Word::atom(0).decode(), Decoded::Atom(0));
        assert_eq!(Word::atom(u32::MAX).decode(), Decoded::Atom(u32::MAX));
        assert_eq!(Word::list(7).map(Word::decode), Some(Decoded::List(7)));
        assert_eq!(
            Word::boxed(MAX_PAYLOAD).map(Word::decode),
            Some(Decoded::Boxed(MAX_PAYLOAD))
        );
        assert_eq!(
            Word::local_pid(9).map(Word::decode),
            Some(Decoded::LocalPid(9))
        );
        assert_eq!(
            Word::forward(3).map(Word::decode),
            Some(Decoded::Forward(3))
        );
        assert_eq!(Word::boxed(MAX_PAYLOAD + 1), None);
        assert_eq!(
            Word::header(Kind::Tuple, 65_535).map(Word::decode),
            Some(Decoded::Header(Kind::Tuple, 65_535))
        );
        assert_eq!(
            Word::header(Kind::Binary, MAX_HEADER_LENGTH).map(Word::decode),
            Some(Decoded::Header(Kind::Binary, MAX_HEADER_LENGTH))
        );
        assert_eq!(Word::header(Kind::Binary, MAX_HEADER_LENGTH + 1), None);
    }

    #[test]
    fn a_zero_word_is_not_a_term() {
        assert_eq!(Word::ZERO.decode(), Decoded::Invalid);
        // A header with an unassigned kind, and a Nil with stray bits.
        assert_eq!(Word::raw(200 << TAG_BITS).decode(), Decoded::Invalid);
        assert_eq!(
            Word::raw((1 << TAG_BITS) | TAG_NIL).decode(),
            Decoded::Invalid
        );
    }

    #[test]
    fn payload_sizes_follow_the_layout() {
        assert_eq!(Kind::Integer.payload_words(0), Some(1));
        assert_eq!(Kind::Float.payload_words(0), Some(1));
        assert_eq!(Kind::Tuple.payload_words(3), Some(3));
        assert_eq!(Kind::Map.payload_words(3), Some(6));
        assert_eq!(Kind::Binary.payload_words(0), Some(0));
        assert_eq!(Kind::Binary.payload_words(8), Some(1));
        assert_eq!(Kind::Binary.payload_words(9), Some(2));
        assert_eq!(Kind::Closure.payload_words(2), Some(7));
        assert_eq!(Kind::Pid.payload_words(0), Some(2));
        assert_eq!(Kind::Map.payload_words(u64::MAX), None);
    }
}
