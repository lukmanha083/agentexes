//! What crosses between two shards (contract 08): the records of a
//! channel, and the batch they cross in.
//!
//! A record is kept and stored as its **body**: its kind and its fields,
//! without its position (contract 08 §7.1). A batch puts a position in
//! front of each body (§5.1).

use alloc::vec::Vec;

use ravm_format::wire::{Reader, write_uleb};

/// The version of the batch layout this build reads and sends (§9).
pub const VERSION: u8 = 0x01;
/// The newest version of a batch this build reads: that of the level of
/// a rehearsal is laid out as the one before it (contract 10 §6.5).
pub const NEWEST: u8 = if cfg!(feature = "rehearsal") {
    0x02
} else {
    VERSION
};

/// The version of a batch that a shard of a level writes (contract 10
/// §6.1).
#[must_use]
pub const fn version(level: u32) -> u8 {
    if level > 1 { NEWEST } else { VERSION }
}

/// The most bytes a batch has (§5.3).
pub const MAX_BATCH_BYTES: usize = 4 << 20;
/// The most bytes the head of a batch has: two versions and three
/// numbers of 32 bits.
pub const MAX_HEAD_BYTES: usize = 2 + 3 * 5;

/// The position of a record (§2.1): the incarnation of its sender, and
/// the number of the record in that incarnation.
pub type Position = (u64, u64);

/// A message (§3).
pub const MESSAGE: u8 = 0x01;
/// The last kind of record there is (§3).
const LAST_KIND: u8 = 0x09;

/// Why a batch is not taken (§6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BatchError {
    /// Its version, or that of its terms, is not one this build reads.
    #[error("bad_version")]
    Version,
    /// It is not the layout of contract 08 §5.
    #[error("bad_batch")]
    Malformed,
}

/// The body of a message for the actor `to`, whose document is
/// `document`.
#[must_use]
pub fn message(to: u64, document: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(document.len() + 16);
    body.push(MESSAGE);
    write_uleb(&mut body, to);
    write_uleb(&mut body, document.len() as u64);
    body.extend_from_slice(document);
    body
}

/// A message's body, read: the serial of its receiver, and its document.
#[must_use]
pub fn read_message(body: &[u8]) -> Option<(u64, &[u8])> {
    let mut reader = Reader::new(body);
    if reader.u8().ok()? != MESSAGE {
        return None;
    }
    let to = reader.uleb64().ok()?;
    let length = usize::try_from(reader.uleb64().ok()?).ok()?;
    let document = reader.bytes(length).ok()?;
    (to != 0 && reader.remaining() == 0).then_some((to, document))
}

/// A record (§3) as its fields: serials of actors and of references, and
/// the document of a term, version byte included. `from` is an actor of
/// the shard that made the record, `to` one of the shard it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body<'a> {
    /// A message for `to`.
    Message {
        /// The serial of an actor of the shard the record is for.
        to: u64,
        /// The document of the message.
        document: &'a [u8],
    },
    /// An `EXIT_SIGNAL` of `from` at `to`.
    Signal {
        /// The serial of an actor of the shard that made the record.
        from: u64,
        /// The serial of an actor of the shard the record is for.
        to: u64,
        /// The document of the reason.
        reason: &'a [u8],
    },
    /// The exit of `from`, which was linked with `to`; or the answer to
    /// a link whose target is not there.
    Exit {
        /// The serial of an actor of the shard that made the record.
        from: u64,
        /// The serial of an actor of the shard the record is for.
        to: u64,
        /// The document of the reason.
        reason: &'a [u8],
    },
    /// The exit of `from`, which `to` monitored; or the answer to a
    /// monitor whose target is not there.
    Down {
        /// The serial of a reference of the receiver: the monitor.
        reference: u64,
        /// The serial of an actor of the shard that made the record.
        from: u64,
        /// The serial of an actor of the shard the record is for.
        to: u64,
        /// The document of the reason.
        reason: &'a [u8],
    },
    /// `from` has linked `to`.
    Link {
        /// The serial of an actor of the shard that made the record.
        from: u64,
        /// The serial of an actor of the shard the record is for.
        to: u64,
    },
    /// `from` has unlinked `to`.
    Unlink {
        /// The serial of an actor of the shard that made the record.
        from: u64,
        /// The serial of an actor of the shard the record is for.
        to: u64,
    },
    /// The answer of `from` to an unlink of `to`.
    Unlinked {
        /// The serial of an actor of the shard that made the record.
        from: u64,
        /// The serial of an actor of the shard the record is for.
        to: u64,
    },
    /// `from` monitors `to`.
    Monitor {
        /// The serial of a reference of the sender: the monitor.
        reference: u64,
        /// The serial of an actor of the shard that made the record.
        from: u64,
        /// The serial of an actor of the shard the record is for.
        to: u64,
    },
    /// `from` holds its monitor on `to` no more.
    Demonitor {
        /// The serial of a reference of the sender: the monitor.
        reference: u64,
        /// The serial of an actor of the shard that made the record.
        from: u64,
        /// The serial of an actor of the shard the record is for.
        to: u64,
    },
}

impl<'a> Body<'a> {
    /// The body as it is stored and sent.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let (kind, serials, term): (u8, &[u64], Option<&[u8]>) = match self {
            Self::Message { to, document } => (0x01, &[*to], Some(document)),
            Self::Signal { from, to, reason } => (0x02, &[*from, *to], Some(reason)),
            Self::Exit { from, to, reason } => (0x03, &[*from, *to], Some(reason)),
            Self::Down {
                reference,
                from,
                to,
                reason,
            } => (0x04, &[*reference, *from, *to], Some(reason)),
            Self::Link { from, to } => (0x05, &[*from, *to], None),
            Self::Unlink { from, to } => (0x06, &[*from, *to], None),
            Self::Unlinked { from, to } => (0x07, &[*from, *to], None),
            Self::Monitor {
                reference,
                from,
                to,
            } => (0x08, &[*reference, *from, *to], None),
            Self::Demonitor {
                reference,
                from,
                to,
            } => (LAST_KIND, &[*reference, *from, *to], None),
        };
        let mut body = Vec::with_capacity(term.map_or(0, <[u8]>::len) + 32);
        body.push(kind);
        for serial in serials {
            write_uleb(&mut body, *serial);
        }
        if let Some(term) = term {
            write_uleb(&mut body, term.len() as u64);
            body.extend_from_slice(term);
        }
        body
    }

    /// Reads a body that is exactly one of §3.
    #[must_use]
    pub fn read(body: &'a [u8]) -> Option<Self> {
        let mut reader = Reader::new(body);
        let kind = reader.u8().ok()?;
        let mut serial = || reader.uleb64().ok().filter(|serial| *serial != 0);
        let (first, second) = (serial()?, if kind == 0x01 { 1 } else { serial()? });
        let third = match kind {
            0x04 | 0x08 | LAST_KIND => serial()?,
            _ => 1,
        };
        let term = match kind {
            0x01..=0x04 => {
                let length = usize::try_from(reader.uleb64().ok()?).ok()?;
                reader.bytes(length).ok()?
            }
            _ => &[],
        };
        if reader.remaining() != 0 {
            return None;
        }
        Some(match kind {
            0x01 => Self::Message {
                to: first,
                document: term,
            },
            0x02 => Self::Signal {
                from: first,
                to: second,
                reason: term,
            },
            0x03 => Self::Exit {
                from: first,
                to: second,
                reason: term,
            },
            0x04 => Self::Down {
                reference: first,
                from: second,
                to: third,
                reason: term,
            },
            0x05 => Self::Link {
                from: first,
                to: second,
            },
            0x06 => Self::Unlink {
                from: first,
                to: second,
            },
            0x07 => Self::Unlinked {
                from: first,
                to: second,
            },
            0x08 => Self::Monitor {
                reference: first,
                from: second,
                to: third,
            },
            LAST_KIND => Self::Demonitor {
                reference: first,
                from: second,
                to: third,
            },
            _ => return None,
        })
    }
}

/// Reads one body from `reader`, and says whether it is one of §3: its
/// kind is known, no serial of it is 0, and its term is all there.
fn skip_body(reader: &mut Reader) -> Option<()> {
    let kind = reader.u8().ok()?;
    // How many serials stand in front of the term, and whether there is
    // a term.
    let (serials, term) = match kind {
        0x01 => (1, true),
        0x02 | 0x03 => (2, true),
        0x04 => (3, true),
        0x05..=0x07 => (2, false),
        0x08 | LAST_KIND => (3, false),
        _ => return None,
    };
    for _ in 0..serials {
        if reader.uleb64().ok()? == 0 {
            return None;
        }
    }
    if term {
        let length = usize::try_from(reader.uleb64().ok()?).ok()?;
        reader.bytes(length).ok()?;
    }
    Some(())
}

/// The size the term of `body` counts as for the limits of its channel
/// (§8): the encoded size (contract 02 §6.1) of the document of a
/// message and of the reason of a signal, an exit and a down, and 0 for
/// a record that has no term, or is none.
#[must_use]
pub fn term_bytes(body: &[u8]) -> usize {
    match Body::read(body) {
        Some(
            Body::Message { document: term, .. }
            | Body::Signal { reason: term, .. }
            | Body::Exit { reason: term, .. }
            | Body::Down { reason: term, .. },
        ) => term.len().saturating_sub(1),
        _ => 0,
    }
}

/// Whether `body` is exactly one body of §3.
#[must_use]
pub fn is_body(body: &[u8]) -> bool {
    let mut reader = Reader::new(body);
    skip_body(&mut reader).is_some() && reader.remaining() == 0
}

/// A batch that was read: who sent it, whom it is for, and where each of
/// its records is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    /// The index of the sender.
    pub from: u32,
    /// The index of the receiver.
    pub to: u32,
    /// Each record: its position, and where its body is in the batch.
    pub records: Vec<(Position, core::ops::Range<usize>)>,
}

/// Reads a batch (§5.1): everything of it but its terms, which are read
/// when their records are applied (§6.1).
pub fn read(bytes: &[u8]) -> Result<Batch, BatchError> {
    // Whatever is too long is no batch, whatever version it says.
    if bytes.len() > MAX_BATCH_BYTES {
        return Err(BatchError::Malformed);
    }
    let mut reader = Reader::new(bytes);
    let versions = reader
        .u8()
        .and_then(|version| Ok((version, reader.u8()?)))
        .map_err(|_| BatchError::Malformed)?;
    if !(VERSION..=NEWEST).contains(&versions.0) || versions.1 != ravm_format::rtf::VERSION {
        return Err(BatchError::Version);
    }
    parse(&mut reader).ok_or(BatchError::Malformed)
}

/// For how many records room is made before one is read.
const RESERVED: usize = 256;

fn parse(reader: &mut Reader) -> Option<Batch> {
    let from = reader.uleb32().ok()?;
    let to = reader.uleb32().ok()?;
    let count = reader.uleb32().ok()?;
    if from == to || count == 0 {
        return None;
    }
    // Little is reserved on the word of a count: the records that are
    // there make room for themselves.
    let mut records = Vec::with_capacity(usize::try_from(count).ok()?.min(RESERVED));
    let mut last = (0, 0);
    for _ in 0..count {
        let position = (reader.uleb64().ok()?, reader.uleb64().ok()?);
        if position.0 == 0 || position.1 == 0 || position <= last {
            return None;
        }
        last = position;
        let start = reader.position();
        skip_body(reader)?;
        records.push((position, start..reader.position()));
    }
    (reader.remaining() == 0).then_some(Batch { from, to, records })
}

/// The head of a batch from `from` to `to` with `records` records.
#[must_use]
pub fn head(from: u32, to: u32, records: usize) -> Vec<u8> {
    let mut batch = alloc::vec![VERSION, ravm_format::rtf::VERSION];
    write_uleb(&mut batch, u64::from(from));
    write_uleb(&mut batch, u64::from(to));
    write_uleb(&mut batch, records as u64);
    batch
}

/// Adds the record at `position` with the body `body` to `batch`.
pub fn push(batch: &mut Vec<u8>, position: Position, body: &[u8]) {
    write_uleb(batch, position.0);
    write_uleb(batch, position.1);
    batch.extend_from_slice(body);
}

/// How many bytes the record at `position` with the body `body` is in a
/// batch.
#[must_use]
pub fn record_bytes(position: Position, body: &[u8]) -> usize {
    let uleb = |value: u64| ravm_format::wire::uleb(value).1;
    uleb(position.0) + uleb(position.1) + body.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(records: &[(Position, Vec<u8>)]) -> Vec<u8> {
        let mut batch = head(1, 2, records.len());
        for (position, body) in records {
            push(&mut batch, *position, body);
        }
        batch
    }

    #[test]
    fn a_batch_is_read_as_it_was_written() {
        let bodies = [message(7, &[1, 2, 3]), message(u64::MAX, &[])];
        let bytes = batch(&[((1, 1), bodies[0].clone()), ((2, 9), bodies[1].clone())]);
        let read = read(&bytes).expect("is a batch");
        assert_eq!((read.from, read.to), (1, 2));
        let found: Vec<_> = read
            .records
            .iter()
            .map(|(position, range)| (*position, bytes[range.clone()].to_vec()))
            .collect();
        assert_eq!(
            found,
            [((1, 1), bodies[0].clone()), ((2, 9), bodies[1].clone())]
        );
        assert_eq!(read_message(&bodies[0]), Some((7, &[1u8, 2, 3][..])));
        assert_eq!(record_bytes((1, 300), &bodies[0]), 1 + 2 + bodies[0].len());
    }

    #[test]
    fn every_kind_of_record_is_read_and_no_other() {
        // One serial, two or three, with a term behind them or without.
        let serials = [0, 1, 2, 2, 3, 2, 2, 2, 3, 3, 0];
        for kind in 0..=10u8 {
            let mut body = alloc::vec![kind];
            body.extend(core::iter::repeat_n(5, serials[usize::from(kind)]));
            if (1..=4).contains(&kind) {
                body.extend([2, 0xAA, 0xBB]);
            }
            assert_eq!(is_body(&body), (1..=9).contains(&kind), "kind {kind}");
            // What is read is what was written.
            let read = Body::read(&body);
            assert_eq!(read.is_some(), is_body(&body), "kind {kind}");
            if let Some(read) = read {
                assert_eq!(read.encode(), body, "kind {kind}");
            }
            // One byte more is no body, nor one fewer.
            body.push(0);
            assert!(!is_body(&body), "kind {kind} with a byte more");
            assert_eq!(Body::read(&body), None, "kind {kind} with a byte more");
            body.truncate(body.len() - 2);
            assert!(!is_body(&body), "kind {kind} with a byte fewer");
            assert_eq!(Body::read(&body), None, "kind {kind} with a byte fewer");
        }
        // A serial is never 0.
        assert!(!is_body(&[MESSAGE, 0, 0]));
        assert!(!is_body(&[0x05, 1, 0]));
        assert_eq!(read_message(&[MESSAGE, 0, 0]), None);
        assert_eq!(read_message(&[0x02, 1, 1, 0]), None);
        assert_eq!(Body::read(&[0x05, 1, 0]), None);
        assert_eq!(Body::read(&[0x08, 1, 0, 1]), None);
        // Each field where the contract has it.
        assert_eq!(
            Body::read(&[0x04, 7, 8, 9, 1, 0xCC]),
            Some(Body::Down {
                reference: 7,
                from: 8,
                to: 9,
                reason: &[0xCC]
            })
        );
        assert_eq!(
            Body::read(&[0x09, 7, 8, 9]),
            Some(Body::Demonitor {
                reference: 7,
                from: 8,
                to: 9
            })
        );
        assert_eq!(
            Body::read(&[0x03, 8, 9, 0]),
            Some(Body::Exit {
                from: 8,
                to: 9,
                reason: &[]
            })
        );
    }

    #[test]
    fn what_is_not_a_batch_is_refused() {
        let body = message(1, &[9]);
        let good = batch(&[((1, 1), body.clone()), ((1, 2), body.clone())]);
        assert!(read(&good).is_ok());
        // Another version, of the batch or of its terms.
        for at in 0..2 {
            let mut other = good.clone();
            other[at] = NEWEST + 1;
            assert_eq!(read(&other), Err(BatchError::Version));
        }
        // Cut anywhere, or with a byte more.
        for cut in 0..good.len() {
            assert_eq!(read(&good[..cut]), Err(BatchError::Malformed), "{cut}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(read(&longer), Err(BatchError::Malformed));
        // No record; a shard that sends to itself.
        assert_eq!(read(&head(1, 2, 0)), Err(BatchError::Malformed));
        let mut own = head(3, 3, 1);
        push(&mut own, (1, 1), &body);
        assert_eq!(read(&own), Err(BatchError::Malformed));
        // Positions that do not grow, or have a 0.
        for positions in [
            [(1, 2), (1, 2)],
            [(2, 1), (1, 9)],
            [(0, 1), (1, 1)],
            [(1, 0), (1, 1)],
        ] {
            let bytes = batch(&[(positions[0], body.clone()), (positions[1], body.clone())]);
            assert_eq!(read(&bytes), Err(BatchError::Malformed), "{positions:?}");
        }
        // A `uleb` that is not minimal.
        let mut padded = alloc::vec![VERSION, ravm_format::rtf::VERSION, 0x81, 0x00, 2, 1];
        push(&mut padded, (1, 1), &body);
        assert_eq!(read(&padded), Err(BatchError::Malformed));
        // More than a batch may be, whatever it says of itself.
        let long = alloc::vec![9u8; MAX_BATCH_BYTES + 1];
        assert_eq!(read(&long), Err(BatchError::Malformed));
        assert!(head(u32::MAX, u32::MAX - 1, u32::MAX as usize).len() <= MAX_HEAD_BYTES);
    }
}
