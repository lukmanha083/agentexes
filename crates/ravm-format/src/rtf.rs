//! RTF, the canonical term format (contract 02).
//!
//! Every term has exactly one encoding, and [`decode_document`] accepts a
//! byte string only if it is that encoding. Decoding is a security boundary:
//! it never panics, never recurses and never reserves memory for a count the
//! input cannot back.
//!
//! This is the toolchain's decoder: it produces an owned [`Term`] in one
//! call. Charging reductions and resuming mid-document (contract 02 §7.3)
//! concern the scheduler and are implemented by the arena decoder of
//! `ravm-core` (`ravm_core::rtf`), which must accept and reject exactly what
//! this one does; both are tested against [`conformance`].

use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::term::{
    Atom, Binary, Builder, Float, HASH_BYTES, Id, MAX_TUPLE_SIZE, Shape, Term, TermType, compare,
};
use crate::wire::{self, ReadError, Reader};

/// The document version this module reads and writes.
pub const VERSION: u8 = 0x01;

/// Default `max_message_bytes` (contract 02 §6.2, Proposed).
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 1 << 20;
/// Default `max_state_bytes` (contract 02 §6.2, Proposed).
pub const DEFAULT_MAX_STATE_BYTES: usize = 8 << 20;

/// Where bytes come from or go to. It decides which term types are allowed
/// (contract 02 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// This shard's own storage. Every type is allowed.
    Storage,
    /// Another shard of the same namespace. No Capability.
    Channel,
    /// Outside the cluster. Plain data and known atoms only.
    External,
    /// A module's constant pool. Plain data only.
    Constant,
}

impl Context {
    /// Whether a term of type `ty` may appear in this context.
    #[must_use]
    pub fn allows(self, ty: TermType) -> bool {
        match ty {
            TermType::Reference | TermType::Pid | TermType::Closure => {
                matches!(self, Self::Storage | Self::Channel)
            }
            TermType::Capability => matches!(self, Self::Storage),
            _ => true,
        }
    }
}

/// Why a term could not be encoded (contract 02 §5.1, §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EncodeError {
    /// The term contains a type the context forbids. `SEND` reports this as
    /// `badarg`.
    #[error("forbidden_type")]
    ForbiddenType,
    /// The encoding would exceed the size limit. `SEND` reports this as
    /// `system_limit`.
    #[error("too_large")]
    TooLarge,
}

/// Why a document was rejected (contract 02 §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The term part exceeds the size limit for its use.
    #[error("too_large")]
    TooLarge,
    /// Unknown document version byte.
    #[error("bad_version")]
    BadVersion,
    /// The input ends early, or a count or length cannot fit in what remains.
    #[error("truncated")]
    Truncated,
    /// An unassigned tag.
    #[error("bad_tag")]
    BadTag,
    /// A non-minimal `uleb`, a list of count 0, or map keys not strictly
    /// ascending.
    #[error("non_canonical")]
    NonCanonical,
    /// A value too large for its field.
    #[error("out_of_range")]
    OutOfRange,
    /// NaN, an infinity or −0.0.
    #[error("bad_float")]
    BadFloat,
    /// An atom of length 0 or not valid UTF-8.
    #[error("bad_atom")]
    BadAtom,
    /// Serial 0.
    #[error("bad_serial")]
    BadSerial,
    /// A type the context does not allow.
    #[error("forbidden_type")]
    ForbiddenType,
    /// External context: an atom the shard does not already know.
    #[error("unknown_atom")]
    UnknownAtom,
    /// The atom table is full.
    #[error("atom_limit")]
    AtomLimit,
    /// Bytes remain after the term.
    #[error("trailing_bytes")]
    TrailingBytes,
}

impl From<ReadError> for DecodeError {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Truncated => Self::Truncated,
            ReadError::NonCanonical => Self::NonCanonical,
            ReadError::OutOfRange => Self::OutOfRange,
        }
    }
}

/// A shard's atom table, as far as the decoder needs to see it.
///
/// The decoder never adds atoms. After a document has been accepted, the
/// caller registers the atoms of the returned term (contract 02 §7.5).
pub trait AtomTable {
    /// Whether the table already holds `name`.
    fn contains(&self, name: &str) -> bool;
    /// How many more atoms the table can take before `max_atoms`.
    fn free_slots(&self) -> usize;
}

/// How to decode.
#[derive(Clone, Copy)]
pub struct DecodeOptions<'a> {
    /// Where the bytes come from.
    pub context: Context,
    /// Limit on the encoded size of the term, without the version byte.
    pub max_bytes: usize,
    /// The shard's atom table. With `None`, no atom limit applies, as a tool
    /// without a shard needs. The External context is the exception: without
    /// a table no atom is known, so every atom is rejected as `unknown_atom`.
    pub atoms: Option<&'a dyn AtomTable>,
}

impl<'a> DecodeOptions<'a> {
    /// Options for `context` with the given size limit and no atom table.
    #[must_use]
    pub fn new(context: Context, max_bytes: usize) -> Self {
        Self {
            context,
            max_bytes,
            atoms: None,
        }
    }

    /// The same options, checking atoms against `atoms`.
    #[must_use]
    pub fn with_atoms(mut self, atoms: &'a dyn AtomTable) -> Self {
        self.atoms = Some(atoms);
        self
    }
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

struct Sink<'a> {
    out: &'a mut Vec<u8>,
    start: usize,
    max_bytes: usize,
}

impl Sink<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        let written = self.out.len() - self.start;
        if bytes.len() > self.max_bytes.saturating_sub(written) {
            return Err(EncodeError::TooLarge);
        }
        self.out.extend_from_slice(bytes);
        Ok(())
    }

    fn uleb(&mut self, value: u64) -> Result<(), EncodeError> {
        let (buf, len) = wire::uleb(value);
        self.put(buf.get(..len).unwrap_or(&buf))
    }

    fn count32(&mut self, count: usize) -> Result<(), EncodeError> {
        let count = u32::try_from(count).map_err(|_| EncodeError::TooLarge)?;
        self.uleb(u64::from(count))
    }

    fn id(&mut self, id: Id) -> Result<(), EncodeError> {
        self.uleb(u64::from(id.shard))?;
        self.uleb(id.serial.get())
    }
}

/// Appends the encoding of `term` to `out`, without a version byte.
///
/// The term is walked in encoding order and the first violation is reported:
/// [`EncodeError::ForbiddenType`] if a forbidden type's tag would be written
/// while the size is still within `max_bytes`, [`EncodeError::TooLarge`] if
/// the limit is passed first. On error `out` is left as it was.
pub fn encode_term(
    term: &Term,
    context: Context,
    max_bytes: usize,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    let start = out.len();
    let mut sink = Sink {
        out,
        start,
        max_bytes,
    };
    let result = encode_into(term, context, &mut sink);
    if result.is_err() {
        out.truncate(start);
    }
    result
}

/// Where the encoder is inside a container whose head has been written.
enum Cursor<'a> {
    Elements(core::slice::Iter<'a, Term>),
    /// The pairs still to write, and the value of the pair whose key was
    /// handed out last.
    Pairs(core::slice::Iter<'a, (Term, Term)>, Option<&'a Term>),
}

impl<'a> Cursor<'a> {
    fn next(&mut self) -> Option<&'a Term> {
        match self {
            Self::Elements(elements) => elements.next(),
            Self::Pairs(pairs, value) => value.take().or_else(|| {
                let (key, next_value) = pairs.next()?;
                *value = Some(next_value);
                Some(key)
            }),
        }
    }
}

fn encode_into<'a>(
    term: &'a Term,
    context: Context,
    sink: &mut Sink<'_>,
) -> Result<(), EncodeError> {
    // Children are taken one at a time, so the walk stops at the first
    // violation without having queued the rest of a container.
    let mut open: Vec<Cursor<'a>> = Vec::new();
    let mut next = Some(term);
    while let Some(term) = next.take() {
        let ty = term.term_type();
        // The tag is counted before the type is judged, so that the size
        // limit wins when both are broken at the same byte.
        sink.put(&[ty.tag()])?;
        if !context.allows(ty) {
            return Err(EncodeError::ForbiddenType);
        }
        match term {
            Term::Integer(n) => sink.uleb(wire::zigzag(*n))?,
            Term::Float(x) => sink.put(&x.get().to_le_bytes())?,
            Term::Atom(atom) => {
                let name = atom.as_str().as_bytes();
                let len = u8::try_from(name.len()).map_err(|_| EncodeError::TooLarge)?;
                sink.put(&[len])?;
                sink.put(name)?;
            }
            Term::Reference(id) | Term::Pid(id) | Term::Capability(id) => sink.id(*id)?,
            Term::Closure(closure) => {
                sink.put(closure.module())?;
                sink.uleb(u64::from(closure.function()))?;
                let captured = closure.captured();
                let count = u8::try_from(captured.len()).map_err(|_| EncodeError::TooLarge)?;
                sink.put(&[count])?;
                open.push(Cursor::Elements(captured.iter()));
            }
            Term::Tuple(tuple) => {
                sink.count32(tuple.elements().len())?;
                open.push(Cursor::Elements(tuple.elements().iter()));
            }
            Term::Nil => {}
            Term::List(list) => {
                sink.uleb(list.elements().len() as u64)?;
                open.push(Cursor::Elements(list.elements().iter()));
            }
            Term::Map(map) => {
                sink.count32(map.pairs().len())?;
                open.push(Cursor::Pairs(map.pairs().iter(), None));
            }
            Term::Binary(binary) => {
                sink.count32(binary.as_bytes().len())?;
                sink.put(binary.as_bytes())?;
            }
        }
        while let Some(cursor) = open.last_mut() {
            next = cursor.next();
            if next.is_some() {
                break;
            }
            open.pop();
        }
    }
    Ok(())
}

/// Encodes `term` as a document: the version byte, then the term.
///
/// `max_bytes` limits the term part, as every limit of contract 02 §6 does.
pub fn encode_document(
    term: &Term,
    context: Context,
    max_bytes: usize,
) -> Result<Vec<u8>, EncodeError> {
    let mut out = alloc::vec![VERSION];
    encode_term(term, context, max_bytes, &mut out)?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// Decodes a document: a version byte, one term, and nothing after it.
pub fn decode_document(input: &[u8], options: &DecodeOptions<'_>) -> Result<Term, DecodeError> {
    // Decided from the length alone, before any byte is examined.
    if input.len().saturating_sub(1) > options.max_bytes {
        return Err(DecodeError::TooLarge);
    }
    let (version, term) = input.split_first().ok_or(DecodeError::Truncated)?;
    if *version != VERSION {
        return Err(DecodeError::BadVersion);
    }
    decode_checked(term, options)
}

/// Decodes one term that occupies exactly `input`, with no version byte.
/// This is the form of a module constant (contract 03 §2.3).
pub fn decode_term(input: &[u8], options: &DecodeOptions<'_>) -> Result<Term, DecodeError> {
    if input.len() > options.max_bytes {
        return Err(DecodeError::TooLarge);
    }
    decode_checked(input, options)
}

/// A count of items, each at least `min_bytes` long, must fit in what is
/// left of the input (contract 02 §7.1).
fn fits(reader: &Reader<'_>, count: u64, min_bytes: u64) -> Result<(), DecodeError> {
    let remaining = reader.remaining() as u64;
    match count.checked_mul(min_bytes) {
        Some(needed) if needed <= remaining => Ok(()),
        _ => Err(DecodeError::Truncated),
    }
}

fn ascending(previous: &Term, next: &Term) -> Result<(), DecodeError> {
    if compare(previous, next) == Ordering::Less {
        Ok(())
    } else {
        Err(DecodeError::NonCanonical)
    }
}

fn decode_checked(input: &[u8], options: &DecodeOptions<'_>) -> Result<Term, DecodeError> {
    let mut reader = Reader::new(input);
    let mut builder = Builder::new();
    let mut check_keys = ascending;
    // Distinct atoms of this document that the table does not hold yet.
    let mut new_atoms: BTreeSet<&str> = BTreeSet::new();
    loop {
        let tag = reader.u8()?;
        let ty = TermType::from_tag(tag).ok_or(DecodeError::BadTag)?;
        if !options.context.allows(ty) {
            return Err(DecodeError::ForbiddenType);
        }
        let step = match ty {
            TermType::Integer => {
                let value = wire::unzigzag(reader.uleb64()?);
                builder.push(Term::Integer(value), &mut check_keys)?
            }
            TermType::Float => {
                let value = f64::from_le_bytes(reader.array()?);
                let float = Float::new(value).ok_or(DecodeError::BadFloat)?;
                builder.push(Term::Float(float), &mut check_keys)?
            }
            TermType::Atom => {
                let len = reader.u8()?;
                if len == 0 {
                    return Err(DecodeError::BadAtom);
                }
                let bytes = reader.bytes(usize::from(len))?;
                let name = core::str::from_utf8(bytes).map_err(|_| DecodeError::BadAtom)?;
                let known = options.atoms.is_some_and(|table| table.contains(name));
                if !known {
                    // Outside input can never introduce an atom, whether or
                    // not the caller supplied a table.
                    if options.context == Context::External {
                        return Err(DecodeError::UnknownAtom);
                    }
                    if let Some(table) = options.atoms {
                        new_atoms.insert(name);
                        if new_atoms.len() > table.free_slots() {
                            return Err(DecodeError::AtomLimit);
                        }
                    }
                }
                let atom = Atom::new(name).ok_or(DecodeError::BadAtom)?;
                builder.push(Term::Atom(atom), &mut check_keys)?
            }
            TermType::Reference | TermType::Pid | TermType::Capability => {
                let shard = reader.uleb32()?;
                let serial = reader.uleb64()?;
                let id = Id::new(shard, serial).ok_or(DecodeError::BadSerial)?;
                let term = match ty {
                    TermType::Reference => Term::Reference(id),
                    TermType::Pid => Term::Pid(id),
                    _ => Term::Capability(id),
                };
                builder.push(term, &mut check_keys)?
            }
            TermType::Closure => {
                let module: [u8; HASH_BYTES] = reader.array()?;
                let function = reader.uleb32()?;
                let count = u64::from(reader.u8()?);
                fits(&reader, count, 1)?;
                builder.begin(Shape::Closure { module, function }, count, &mut check_keys)?
            }
            TermType::Tuple => {
                let count = u64::from(reader.uleb32()?);
                if count > MAX_TUPLE_SIZE as u64 {
                    return Err(DecodeError::OutOfRange);
                }
                fits(&reader, count, 1)?;
                builder.begin(Shape::Tuple, count, &mut check_keys)?
            }
            TermType::Nil => builder.push(Term::Nil, &mut check_keys)?,
            TermType::List => {
                let count = reader.uleb64()?;
                if count == 0 {
                    return Err(DecodeError::NonCanonical);
                }
                fits(&reader, count, 1)?;
                builder.begin(Shape::List, count, &mut check_keys)?
            }
            TermType::Map => {
                let pairs = u64::from(reader.uleb32()?);
                fits(&reader, pairs, 2)?;
                builder.begin(Shape::Map, pairs * 2, &mut check_keys)?
            }
            TermType::Binary => {
                let len = reader.uleb32()?;
                let len = usize::try_from(len).map_err(|_| DecodeError::Truncated)?;
                let bytes = reader.bytes(len)?;
                let binary = Binary::new(bytes.to_vec()).ok_or(DecodeError::OutOfRange)?;
                builder.push(Term::Binary(binary), &mut check_keys)?
            }
        };
        if let Some(term) = step {
            if reader.remaining() > 0 {
                return Err(DecodeError::TrailingBytes);
            }
            return Ok(term);
        }
    }
}

/// What every implementation of RTF is tested against: this module's
/// codec, and the arena codec of `ravm-core`, which must accept and reject
/// exactly the same documents (contract 02 §7.3).
pub mod conformance {
    use alloc::vec::Vec;

    use super::DecodeError;
    use crate::term::{Id, Term};

    /// The conformance vectors of contract 02 §3.2: a term and its
    /// document.
    ///
    /// # Panics
    ///
    /// Never: the terms are valid.
    #[must_use]
    pub fn vectors() -> Vec<(Term, Vec<u8>)> {
        let atom = |name: &str| Term::atom(name).expect("valid atom");
        alloc::vec![
            (Term::Integer(0), alloc::vec![0x01, 0x01, 0x00]),
            (Term::Integer(1), alloc::vec![0x01, 0x01, 0x02]),
            (Term::Integer(-1), alloc::vec![0x01, 0x01, 0x01]),
            (Term::Integer(300), alloc::vec![0x01, 0x01, 0xD8, 0x04]),
            (
                Term::float(1.5).expect("float"),
                alloc::vec![0x01, 0x02, 0, 0, 0, 0, 0, 0, 0xF8, 0x3F],
            ),
            (atom("ok"), alloc::vec![0x01, 0x03, 0x02, 0x6F, 0x6B]),
            (Term::Nil, alloc::vec![0x01, 0x09]),
            (
                Term::tuple(alloc::vec![atom("ok"), Term::Integer(1)]).expect("tuple"),
                alloc::vec![0x01, 0x08, 0x02, 0x03, 0x02, 0x6F, 0x6B, 0x01, 0x02],
            ),
            (
                Term::list(alloc::vec![
                    Term::Integer(1),
                    Term::Integer(2),
                    Term::Integer(3)
                ]),
                alloc::vec![0x01, 0x0A, 0x03, 0x01, 0x02, 0x01, 0x04, 0x01, 0x06],
            ),
            (
                Term::map(alloc::vec![(atom("a"), Term::Integer(1))]).expect("map"),
                alloc::vec![0x01, 0x0B, 0x01, 0x03, 0x01, 0x61, 0x01, 0x02],
            ),
            (
                Term::binary(b"hi".to_vec()).expect("short binary"),
                alloc::vec![0x01, 0x0C, 0x02, 0x68, 0x69]
            ),
            (
                Term::Pid(Id::new(3, 300).expect("serial")),
                alloc::vec![0x01, 0x05, 0x03, 0xAC, 0x02]
            ),
        ]
    }

    /// A document for each error a decoder gives in the Storage context
    /// (contract 02 §8), with that error.
    pub const REJECTED: &[(&[u8], DecodeError)] = {
        use DecodeError as E;
        &[
            (&[0x02, 0x09], E::BadVersion),
            (&[0x01, 0x00], E::BadTag),
            (&[0x01, 0x0D], E::BadTag),
            (&[0x01, 0x01, 0x80, 0x00], E::NonCanonical),
            (&[0x01, 0x0A, 0x00], E::NonCanonical),
            (&[0x01, 0x08, 0x80, 0x80, 0x04], E::OutOfRange),
            (&[0x01, 0x02, 0, 0, 0, 0, 0, 0, 0xF8, 0x7F], E::BadFloat),
            (&[0x01, 0x02, 0, 0, 0, 0, 0, 0, 0xF0, 0x7F], E::BadFloat),
            (&[0x01, 0x02, 0, 0, 0, 0, 0, 0, 0, 0x80], E::BadFloat),
            (&[0x01, 0x03, 0x00], E::BadAtom),
            (&[0x01, 0x03, 0x01, 0xFF], E::BadAtom),
            (&[0x01, 0x05, 0x03, 0x00], E::BadSerial),
            (&[0x01, 0x09, 0x09], E::TrailingBytes),
            (&[0x01, 0x08, 0x05, 0x09], E::Truncated),
            (&[0x01, 0x0B, 0x02, 0x09, 0x09, 0x09], E::Truncated),
            (&[0x01, 0x0C, 0x05, 0x00], E::Truncated),
        ]
    };
}

#[cfg(test)]
mod tests {
    use super::conformance::vectors;
    use super::*;

    const ANY: usize = usize::MAX;

    fn storage() -> DecodeOptions<'static> {
        DecodeOptions::new(Context::Storage, ANY)
    }

    fn atom(name: &str) -> Term {
        Term::atom(name).expect("valid atom")
    }

    fn binary(bytes: Vec<u8>) -> Term {
        Term::binary(bytes).expect("short binary")
    }

    fn decode(bytes: &[u8]) -> Result<Term, DecodeError> {
        decode_document(bytes, &storage())
    }

    #[test]
    fn conformance_vectors_encode_and_decode() {
        for (term, bytes) in vectors() {
            assert_eq!(
                encode_document(&term, Context::Storage, ANY).as_deref(),
                Ok(&bytes[..])
            );
            assert_eq!(decode(&bytes).as_ref(), Ok(&term), "{bytes:02X?}");
        }
    }

    #[test]
    fn every_truncation_of_a_vector_is_rejected() {
        for (_, bytes) in vectors() {
            for len in 0..bytes.len() {
                let cut = bytes.get(..len).expect("prefix");
                assert_eq!(decode(cut), Err(DecodeError::Truncated), "{cut:02X?}");
            }
        }
    }

    #[test]
    fn each_error_has_a_witness() {
        for (bytes, error) in conformance::REJECTED {
            assert_eq!(decode(bytes), Err(*error), "{bytes:02X?}");
        }
    }

    #[test]
    fn map_keys_must_ascend_in_term_order() {
        // #{2 => [], 1 => []}: descending.
        assert_eq!(
            decode(&[0x01, 0x0B, 0x02, 0x01, 0x04, 0x09, 0x01, 0x02, 0x09]),
            Err(DecodeError::NonCanonical)
        );
        // Duplicate key.
        assert_eq!(
            decode(&[0x01, 0x0B, 0x02, 0x01, 0x02, 0x09, 0x01, 0x02, 0x09]),
            Err(DecodeError::NonCanonical)
        );
        // Integer 256 before atom `a`: term order, although the atom's
        // bytes sort first.
        let ordered = [
            0x01, 0x0B, 0x02, 0x01, 0x80, 0x04, 0x09, 0x03, 0x01, 0x61, 0x09,
        ];
        assert!(decode(&ordered).is_ok());
        let by_bytes = [
            0x01, 0x0B, 0x02, 0x03, 0x01, 0x61, 0x09, 0x01, 0x80, 0x04, 0x09,
        ];
        assert_eq!(decode(&by_bytes), Err(DecodeError::NonCanonical));
    }

    #[test]
    fn too_large_is_decided_before_anything_else() {
        let options = DecodeOptions::new(Context::Storage, 2);
        // Bad version and bad contents, but four bytes of term: too large.
        assert_eq!(
            decode_document(&[0xFF, 0, 0, 0, 0], &options),
            Err(DecodeError::TooLarge)
        );
        // Exactly at the limit: the version byte is not counted.
        assert_eq!(
            decode_document(&[0x01, 0x01, 0x02], &options),
            Ok(Term::Integer(1))
        );
    }

    #[test]
    fn contexts_restrict_types_on_both_sides() {
        let reference = Term::Reference(Id::new(1, 1).expect("serial"));
        let capability = Term::Capability(Id::new(1, 1).expect("serial"));
        let closure = Term::Closure(alloc::boxed::Box::new(
            crate::term::Closure::new([7; 32], 2, alloc::vec![Term::Nil]).expect("closure"),
        ));
        let allowed = |term: &Term, context| {
            let encoded = encode_document(term, Context::Storage, ANY).expect("storage");
            let decoded = decode_document(&encoded, &DecodeOptions::new(context, ANY));
            let sent = encode_document(term, context, ANY);
            match (decoded, sent) {
                (Ok(_), Ok(_)) => true,
                (Err(DecodeError::ForbiddenType), Err(EncodeError::ForbiddenType)) => false,
                other => panic!("encoder and decoder disagree: {other:?}"),
            }
        };
        for context in [
            Context::Storage,
            Context::Channel,
            Context::External,
            Context::Constant,
        ] {
            let identity = matches!(context, Context::Storage | Context::Channel);
            assert_eq!(allowed(&reference, context), identity);
            assert_eq!(allowed(&closure, context), identity);
            assert_eq!(allowed(&capability, context), context == Context::Storage);
            assert!(allowed(&Term::Integer(1), context));
        }
        // A forbidden type is found wherever it is.
        let nested = Term::list(alloc::vec![Term::Nil, capability]);
        assert_eq!(
            encode_document(&nested, Context::Channel, ANY),
            Err(EncodeError::ForbiddenType)
        );
    }

    #[test]
    fn the_encoder_reports_the_first_violation() {
        let capability = Term::Capability(Id::new(1, 1).expect("serial"));
        let big = binary(alloc::vec![0; 100]);
        let size_first = Term::list(alloc::vec![big.clone(), capability.clone()]);
        let type_first = Term::list(alloc::vec![capability, big]);
        assert_eq!(
            encode_document(&size_first, Context::Channel, 50),
            Err(EncodeError::TooLarge)
        );
        assert_eq!(
            encode_document(&type_first, Context::Channel, 50),
            Err(EncodeError::ForbiddenType)
        );
        // The walk stops at the violation: a long list that cannot fit is
        // rejected at its first element.
        let long = Term::list(alloc::vec![Term::Nil; 100_000]);
        assert_eq!(
            encode_document(&long, Context::Storage, 4),
            Err(EncodeError::TooLarge)
        );
        // A failed encoding leaves the output untouched.
        let mut out = alloc::vec![0xAA];
        assert!(encode_term(&size_first, Context::Channel, 50, &mut out).is_err());
        assert_eq!(out, [0xAA]);
    }

    #[test]
    fn encoder_and_decoder_measure_size_the_same_way() {
        let term = binary(alloc::vec![0; 10]);
        let size = encode_document(&term, Context::Storage, ANY)
            .expect("encode")
            .len()
            - 1;
        assert_eq!(size, 12);
        let exact = encode_document(&term, Context::Storage, size).expect("fits exactly");
        assert!(decode_document(&exact, &DecodeOptions::new(Context::Storage, size)).is_ok());
        assert_eq!(
            encode_document(&term, Context::Storage, size - 1),
            Err(EncodeError::TooLarge)
        );
        assert_eq!(
            decode_document(&exact, &DecodeOptions::new(Context::Storage, size - 1)),
            Err(DecodeError::TooLarge)
        );
    }

    struct Table {
        known: &'static [&'static str],
        free: usize,
    }

    impl AtomTable for Table {
        fn contains(&self, name: &str) -> bool {
            self.known.contains(&name)
        }
        fn free_slots(&self) -> usize {
            self.free
        }
    }

    #[test]
    fn external_input_cannot_introduce_atoms() {
        let table = Table {
            known: &["ok"],
            free: 100,
        };
        let options = DecodeOptions::new(Context::External, ANY).with_atoms(&table);
        assert!(decode_document(&[0x01, 0x03, 0x02, 0x6F, 0x6B], &options).is_ok());
        assert_eq!(
            decode_document(&[0x01, 0x03, 0x01, 0x61], &options),
            Err(DecodeError::UnknownAtom)
        );
        // Without a table nothing is known, so nothing is accepted.
        let no_table = DecodeOptions::new(Context::External, ANY);
        assert_eq!(
            decode_document(&[0x01, 0x03, 0x02, 0x6F, 0x6B], &no_table),
            Err(DecodeError::UnknownAtom)
        );
        assert!(decode_document(&[0x01, 0x01, 0x02], &no_table).is_ok());
    }

    #[test]
    fn the_atom_limit_counts_distinct_new_atoms() {
        let table = Table {
            known: &["ok"],
            free: 1,
        };
        let options = DecodeOptions::new(Context::Channel, ANY).with_atoms(&table);
        let encode = |names: &[&str]| {
            let list = Term::list(names.iter().map(|name| atom(name)).collect());
            encode_document(&list, Context::Channel, ANY).expect("encode")
        };
        assert!(decode_document(&encode(&["ok", "a", "a", "ok"]), &options).is_ok());
        assert_eq!(
            decode_document(&encode(&["a", "b"]), &options),
            Err(DecodeError::AtomLimit)
        );
    }

    #[test]
    fn a_bare_term_has_no_version_byte() {
        let options = DecodeOptions::new(Context::Constant, ANY);
        assert_eq!(decode_term(&[0x01, 0x02], &options), Ok(Term::Integer(1)));
        assert_eq!(
            decode_term(&[0x01, 0x02, 0x09], &options),
            Err(DecodeError::TrailingBytes)
        );
        assert_eq!(decode_term(&[], &options), Err(DecodeError::Truncated));
    }

    #[test]
    fn deep_nesting_is_decoded_without_recursion() {
        let depth = 200_000;
        let mut bytes = alloc::vec![VERSION];
        for _ in 0..depth {
            bytes.extend([0x08, 0x01]);
        }
        bytes.push(0x09);
        let term = decode(&bytes).expect("deep tuple");
        assert_eq!(encode_document(&term, Context::Storage, ANY), Ok(bytes));
    }

    #[test]
    fn hostile_counts_reserve_nothing() {
        // Each level claims as many elements as bytes remain. A decoder that
        // reserved by count would need memory quadratic in the input.
        let depth: u32 = 50_000;
        let mut body = Vec::new();
        for level in 0..depth {
            let remaining = u64::from(2 * (depth - level));
            body.push(0x0A);
            wire::write_uleb(&mut body, remaining.min(60_000));
        }
        let mut bytes = alloc::vec![VERSION];
        bytes.extend(body);
        assert_eq!(decode(&bytes), Err(DecodeError::Truncated));
    }

    #[test]
    fn the_default_limits_are_those_of_the_contract() {
        assert_eq!(DEFAULT_MAX_MESSAGE_BYTES, 1_048_576);
        assert_eq!(DEFAULT_MAX_STATE_BYTES, 8_388_608);
    }

    #[test]
    fn a_tuple_has_at_most_65_535_elements() {
        let tuple = |count: u64| {
            let mut bytes = alloc::vec![VERSION, 0x08];
            wire::write_uleb(&mut bytes, count);
            bytes.extend((0..count).map(|_| 0x09));
            decode(&bytes)
        };
        assert!(tuple(65_535).is_ok());
        assert_eq!(tuple(65_536), Err(DecodeError::OutOfRange));
    }
}
