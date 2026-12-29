//! A process between its bytes in the store and its memory (contract 06
//! §4).
//!
//! [`Persist`] writes the continuation of a process that stands at its
//! start or in front of a receive; [`Restore`] builds the process again
//! from those bytes. Both charge a [`Budget`] and can stop and continue,
//! like the RTF codec they use for the terms.
//!
//! The decoder is a security boundary in the sense of contract 02 §7: its
//! input is whatever the store gives back. It never panics, reserves
//! nothing for a count the input cannot back, and accepts only what the
//! encoder would write again byte for byte.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use ravm_format::instr::Opcode;
use ravm_format::rtf::{Context, DecodeError, VERSION as RTF_VERSION};
use ravm_format::term::{HASH_BYTES, Id};
use ravm_format::wire::{self, Reader};

use super::{FRAME_WORDS, Frame, MIN_YOUNG_WORDS, Process, Timeout};
use crate::atoms::AtomTable;
use crate::budget::{Budget, Step};
use crate::code::{Function, Release};
use crate::rtf::{Decode, DecodeFailure, Encode, EncodeError};
use crate::word::Word;

/// The version of the continuation's layout (contract 06 §4.2).
pub const VERSION: u8 = 1;
/// Reductions for a frame's fields, written or read: as for a term's
/// (`calibration.md` §3).
const FRAME: u64 = 2;
/// Reductions for a module hash, written or read and looked up.
const HASH: u64 = 1;
/// Reductions for a continuation that is written, besides what its
/// frames and terms cost: the rows the shard writes of the actor and
/// those it removes, and the memory it builds anew, which are charged
/// nowhere else (`calibration.md` §11).
const WRITTEN: u64 = 96;

const START: u8 = 0;
const RECEIVE: u8 = 1;
const RECEIVE_REF: u8 = 2;

/// Where a stored process stands (contract 06 §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// It has not begun its first turn.
    Start,
    /// In front of `RECEIVE`.
    Receive,
    /// In front of `RECEIVE_REF`, for this reference.
    ReceiveRef(Id),
}

fn slots(code: &Function) -> usize {
    code.arity.saturating_add(code.locals)
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

/// Why a continuation could not be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PersistError {
    /// It would be longer than the limit, or the memory for it could not
    /// be had (contract 06 §4.5). The actor exits with `system_limit`.
    #[error("too_large")]
    TooLarge,
    /// The process is not at its start or in front of a receive, or is not
    /// in a state that validated code can produce. A defect in the caller
    /// or in the runtime, never something bytecode can cause.
    #[error("{0}")]
    Fault(&'static str),
}

#[derive(Debug, Clone, Copy)]
enum Writing {
    /// Finding the modules of the frames from this one on.
    Modules(usize),
    Head,
    /// Writing the hashes from this one on.
    Hashes(usize),
    /// Writing the fields of this frame.
    Frame(usize),
    /// Writing the terms of this frame from stack position `next` up to
    /// `end`.
    Terms {
        frame: usize,
        next: usize,
        end: usize,
    },
    Ended,
}

/// The encoding of a process's continuation.
///
/// While it is unfinished the process must not run.
#[derive(Debug)]
pub struct Persist {
    turn: u64,
    max_bytes: usize,
    out: Vec<u8>,
    stage: Writing,
    /// The modules the frames use, as indices of the release, in the order
    /// of their first use; and where each stands in that order.
    modules: Vec<usize>,
    index: BTreeMap<usize, u32>,
    term: Option<Encode>,
}

impl Persist {
    /// Prepares to write the continuation of a process that has committed
    /// `turn` turns: at its start if that is 0, in front of its receive
    /// otherwise. The whole of it may be `max_bytes` long.
    #[must_use]
    pub fn new(turn: u64, max_bytes: usize) -> Self {
        Self {
            turn,
            max_bytes,
            out: Vec::new(),
            stage: Writing::Modules(0),
            modules: Vec::new(),
            index: BTreeMap::new(),
            term: None,
        }
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), PersistError> {
        if bytes.len() > self.max_bytes.saturating_sub(self.out.len()) {
            return Err(PersistError::TooLarge);
        }
        self.out
            .try_reserve(bytes.len())
            .map_err(|_| PersistError::TooLarge)?;
        self.out.extend_from_slice(bytes);
        Ok(())
    }

    fn uleb(&mut self, value: u64) -> Result<(), PersistError> {
        let (buffer, length) = wire::uleb(value);
        self.put(buffer.get(..length).unwrap_or(&buffer))
    }

    fn count(&mut self, count: usize) -> Result<(), PersistError> {
        let count = u32::try_from(count).map_err(|_| PersistError::TooLarge)?;
        self.uleb(u64::from(count))
    }

    /// Writes until the continuation is complete or `budget` is spent.
    /// `process`, `release` and `atoms` must be the same on every call.
    ///
    /// After `Done` or an error the encoding has ended and is not run
    /// again.
    pub fn run(
        &mut self,
        process: &Process,
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<Vec<u8>>, PersistError> {
        let result = self.advance(process, release, atoms, budget);
        if !matches!(result, Ok(Step::Paused)) {
            self.stage = Writing::Ended;
            self.term = None;
        }
        result
    }

    fn advance(
        &mut self,
        process: &Process,
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<Vec<u8>>, PersistError> {
        const STATE: PersistError = PersistError::Fault("the process cannot be stored here");
        let frames = &process.frames;
        let code = |frame: &Frame| {
            release
                .module(frame.module)
                .and_then(|module| module.code(frame.function))
                .ok_or(PersistError::Fault("a frame names no function"))
        };
        // The operands of the receive are on the stack still, and are not
        // part of what is stored (contract 06 §4.2).
        let operands = match process.waiting {
            None => 0,
            Some((None, _)) => 1,
            Some((Some(_), _)) => 2,
        };
        let top = process
            .stack
            .len()
            .checked_sub(operands)
            .ok_or(PersistError::Fault("the operand stack is too short"))?;
        loop {
            // What is left when nothing more is charged is done in the
            // slice that paid for the last of the work.
            let free = match self.stage {
                Writing::Modules(next) | Writing::Frame(next) => next >= frames.len(),
                Writing::Hashes(next) => next >= self.modules.len(),
                Writing::Terms { next, end, .. } => next >= end,
                Writing::Head | Writing::Ended => false,
            };
            if !free && budget.is_spent() {
                return Ok(Step::Paused);
            }
            match self.stage {
                Writing::Modules(next) => {
                    let Some(frame) = frames.get(next) else {
                        self.stage = Writing::Head;
                        continue;
                    };
                    budget.charge(HASH);
                    if !self.index.contains_key(&frame.module) {
                        let place = u32::try_from(self.modules.len())
                            .map_err(|_| PersistError::TooLarge)?;
                        self.modules
                            .try_reserve(1)
                            .map_err(|_| PersistError::TooLarge)?;
                        self.modules.push(frame.module);
                        self.index.insert(frame.module, place);
                    }
                    self.stage = Writing::Modules(next + 1);
                }
                Writing::Head => {
                    budget.charge(FRAME + WRITTEN);
                    let newest = frames.last().ok_or(STATE)?;
                    let busy = process.walk.is_some()
                        || process.collection.is_some()
                        || process.raising.is_some()
                        || process.incoming.is_some()
                        || process.finished.is_some();
                    if busy || (self.turn == 0) != process.waiting.is_none() {
                        return Err(STATE);
                    }
                    if self.turn == 0 && (frames.len() != 1 || newest.pc != 0) {
                        return Err(STATE);
                    }
                    self.put(&[VERSION, RTF_VERSION])?;
                    self.uleb(self.turn)?;
                    match process.waiting {
                        None => self.put(&[START])?,
                        Some((None, _)) => self.put(&[RECEIVE])?,
                        Some((Some(reference), _)) => {
                            self.put(&[RECEIVE_REF])?;
                            self.uleb(u64::from(reference.shard))?;
                            self.uleb(reference.serial.get())?;
                        }
                    }
                    self.count(self.modules.len())?;
                    self.stage = Writing::Hashes(0);
                }
                Writing::Hashes(next) => {
                    let Some(module) = self.modules.get(next) else {
                        self.count(frames.len())?;
                        self.stage = Writing::Frame(0);
                        continue;
                    };
                    budget.charge(HASH);
                    let hash = *release
                        .module(*module)
                        .ok_or(PersistError::Fault("a frame names no module"))?
                        .hash();
                    self.put(&hash)?;
                    self.stage = Writing::Hashes(next + 1);
                }
                Writing::Frame(index) => {
                    let Some(frame) = frames.get(index) else {
                        self.stage = Writing::Ended;
                        return Ok(Step::Done(core::mem::take(&mut self.out)));
                    };
                    budget.charge(FRAME);
                    let code = code(frame)?;
                    let end = frames.get(index + 1).map_or(top, |above| above.base);
                    let first = frame.base.saturating_add(slots(code));
                    let height = end.checked_sub(first).ok_or(STATE)?;
                    let (Some(offset), Some(under)) =
                        (code.offsets.get(frame.pc), code.under.get(frame.pc))
                    else {
                        return Err(STATE);
                    };
                    let expected = if self.turn == 0 { 0 } else { *under };
                    if u32::try_from(height) != Ok(expected) {
                        return Err(STATE);
                    }
                    let module = *self.index.get(&frame.module).ok_or(STATE)?;
                    self.uleb(u64::from(module))?;
                    self.uleb(u64::from(frame.function))?;
                    self.uleb(u64::from(*offset))?;
                    self.uleb(u64::from(expected))?;
                    self.stage = Writing::Terms {
                        frame: index,
                        next: frame.base,
                        end,
                    };
                }
                Writing::Terms { frame, next, end } => {
                    if next >= end {
                        self.stage = Writing::Frame(frame + 1);
                        continue;
                    }
                    let mut term = match self.term.take() {
                        Some(term) => term,
                        None => {
                            let word = *process.stack.get(next).ok_or(STATE)?;
                            let out = core::mem::take(&mut self.out);
                            Encode::onto(out, word, Context::Storage, self.max_bytes)
                        }
                    };
                    match term.run(&process.arena, atoms, budget) {
                        Ok(Step::Paused) => {
                            self.term = Some(term);
                            return Ok(Step::Paused);
                        }
                        Ok(Step::Done(out)) => {
                            self.out = out;
                            self.stage = Writing::Terms {
                                frame,
                                next: next + 1,
                                end,
                            };
                        }
                        Err(EncodeError::TooLarge) => return Err(PersistError::TooLarge),
                        // Storage takes every type (contract 02 §5.1).
                        Err(EncodeError::ForbiddenType | EncodeError::NotATerm) => {
                            return Err(PersistError::Fault("a slot holds no term"));
                        }
                    }
                }
                Writing::Ended => {
                    return Err(PersistError::Fault("the encoding has ended"));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// The identities of the modules the continuation `state` names (§4.2),
/// of which `state` may be the beginning only; `None` if they cannot be
/// read from it.
pub(crate) fn named(state: &[u8]) -> Option<Vec<[u8; HASH_BYTES]>> {
    let mut reader = Reader::new(state);
    if reader.u8().ok()? != VERSION || reader.u8().ok()? != RTF_VERSION {
        return None;
    }
    reader.uleb64().ok()?;
    match reader.u8().ok()? {
        START | RECEIVE => {}
        RECEIVE_REF => {
            reader.uleb32().ok()?;
            reader.uleb64().ok()?;
        }
        _ => return None,
    }
    let modules = usize::try_from(reader.uleb32().ok()?).ok()?;
    if modules > reader.remaining() / HASH_BYTES {
        return None;
    }
    (0..modules).map(|_| reader.array().ok()).collect()
}

/// Why bytes gave no process (contract 06 §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RestoreError {
    /// The layout or its terms are of a version this build does not read.
    #[error("bad_version")]
    BadVersion,
    /// The bytes are not a continuation the encoder writes.
    #[error("malformed")]
    Malformed,
    /// A term is not one the RTF decoder accepts from storage.
    #[error("{0}")]
    Term(DecodeError),
    /// A module is not in the release.
    #[error("no_module")]
    NoModule,
    /// A frame names no function, or no instruction a stored frame can
    /// stand at, or has another height than that instruction has.
    #[error("bad_frame")]
    BadFrame,
    /// The frames and their terms do not fit the process's memory, or the
    /// memory to decode them could not be had.
    #[error("no_room")]
    NoRoom,
    /// A defect in the caller: the decoder was run again after it had
    /// ended.
    #[error("the decoder was misused")]
    Fault,
}

impl From<wire::ReadError> for RestoreError {
    fn from(_: wire::ReadError) -> Self {
        Self::Malformed
    }
}

/// A process built from its continuation.
#[derive(Debug)]
pub struct Restored {
    /// The process, at its start or in front of its receive.
    pub process: Process,
    /// The turns it has committed.
    pub turn: u64,
    /// Where it stands.
    pub place: Place,
}

#[derive(Debug, Clone, Copy)]
enum Reading {
    Head,
    /// Reading the hashes: this many are still to come.
    Hashes(u32),
    Count,
    Frame,
    /// Reading the terms of the newest frame: this many are still to come.
    Terms(usize),
    Ended,
}

/// The decoding of a continuation into a process.
#[derive(Debug)]
pub struct Restore {
    process: Option<Process>,
    stage: Reading,
    /// Bytes of the input read so far.
    position: usize,
    turn: u64,
    place: Place,
    /// The modules named, as indices of the release, and where each
    /// stands in the input.
    modules: Vec<usize>,
    index: BTreeMap<usize, u32>,
    /// How many of them a frame has used. They are used in their order.
    used: usize,
    /// Frames still to come, the one being read among them.
    frames: u32,
    term: Option<Box<Decode>>,
}

impl Restore {
    /// Prepares to build a process of shard `shard` whose terms and frames
    /// may hold `limit` words together.
    #[must_use]
    pub fn new(shard: u32, limit: usize) -> Self {
        Self {
            process: Some(Process::new(shard, limit)),
            stage: Reading::Head,
            position: 0,
            turn: 0,
            place: Place::Start,
            modules: Vec::new(),
            index: BTreeMap::new(),
            used: 0,
            frames: 0,
            term: None,
        }
    }

    /// Decodes until the process is complete or `budget` is spent. `input`,
    /// `release` and `atoms` must be the same on every call. `atoms` holds
    /// every atom of a continuation its shard stored (contract 06 §5.2);
    /// one it does not hold is rejected as `unknown_atom`.
    ///
    /// After `Done` or an error the decoder has ended and is not run
    /// again.
    pub fn run(
        &mut self,
        input: &[u8],
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<Restored>, RestoreError> {
        let result = self.advance(input, release, atoms, budget);
        if !matches!(result, Ok(Step::Paused)) {
            self.stage = Reading::Ended;
            self.process = None;
            self.term = None;
        }
        result
    }

    fn advance(
        &mut self,
        input: &[u8],
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<Restored>, RestoreError> {
        loop {
            // As in the encoder: what charges nothing does not wait for
            // another slice.
            let free = match self.stage {
                Reading::Hashes(0) | Reading::Count | Reading::Terms(0) => true,
                Reading::Frame => self.frames == 0,
                _ => false,
            };
            if !free && budget.is_spent() {
                return Ok(Step::Paused);
            }
            let process = self.process.as_mut().ok_or(RestoreError::Fault)?;
            let rest = input.get(self.position..).ok_or(RestoreError::Fault)?;
            let mut reader = Reader::new(rest);
            match self.stage {
                Reading::Head => {
                    budget.charge(FRAME);
                    if reader.u8()? != VERSION || reader.u8()? != RTF_VERSION {
                        return Err(RestoreError::BadVersion);
                    }
                    self.turn = reader.uleb64()?;
                    self.place = match reader.u8()? {
                        START => Place::Start,
                        RECEIVE => Place::Receive,
                        RECEIVE_REF => {
                            let shard = reader.uleb32()?;
                            let serial = reader.uleb64()?;
                            Place::ReceiveRef(
                                Id::new(shard, serial).ok_or(RestoreError::Malformed)?,
                            )
                        }
                        _ => return Err(RestoreError::Malformed),
                    };
                    if (self.place == Place::Start) != (self.turn == 0) {
                        return Err(RestoreError::Malformed);
                    }
                    let modules = reader.uleb32()?;
                    if modules == 0 {
                        return Err(RestoreError::Malformed);
                    }
                    self.stage = Reading::Hashes(modules);
                }
                Reading::Hashes(0) => self.stage = Reading::Count,
                Reading::Hashes(left) => {
                    budget.charge(HASH);
                    let hash: [u8; HASH_BYTES] = reader.array()?;
                    let module = release.by_hash(&hash).ok_or(RestoreError::NoModule)?;
                    let place =
                        u32::try_from(self.modules.len()).map_err(|_| RestoreError::Malformed)?;
                    if self.index.insert(module, place).is_some() {
                        return Err(RestoreError::Malformed);
                    }
                    self.modules
                        .try_reserve(1)
                        .map_err(|_| RestoreError::NoRoom)?;
                    self.modules.push(module);
                    self.stage = Reading::Hashes(left - 1);
                }
                Reading::Count => {
                    self.frames = reader.uleb32()?;
                    let enough = usize::try_from(self.frames)
                        .is_ok_and(|frames| frames >= self.modules.len());
                    if self.frames == 0 || !enough {
                        return Err(RestoreError::Malformed);
                    }
                    if self.place == Place::Start && self.frames != 1 {
                        return Err(RestoreError::Malformed);
                    }
                    self.stage = Reading::Frame;
                }
                Reading::Frame => {
                    if self.frames == 0 {
                        return self.finish(input.len());
                    }
                    budget.charge(FRAME);
                    let named =
                        usize::try_from(reader.uleb32()?).map_err(|_| RestoreError::Malformed)?;
                    let function = reader.uleb32()?;
                    let offset = reader.uleb32()?;
                    let height = reader.uleb32()?;
                    // The modules are named in the order of their first
                    // use.
                    if named > self.used {
                        return Err(RestoreError::Malformed);
                    }
                    let module = *self.modules.get(named).ok_or(RestoreError::Malformed)?;
                    self.used = self.used.max(named + 1);
                    let code = release
                        .module(module)
                        .and_then(|module| module.code(function))
                        .ok_or(RestoreError::BadFrame)?;
                    let pc = code
                        .offsets
                        .binary_search(&offset)
                        .map_err(|_| RestoreError::BadFrame)?;
                    let (Some(op), Some(under)) = (code.ops.get(pc), code.under.get(pc)) else {
                        return Err(RestoreError::BadFrame);
                    };
                    let newest = self.frames == 1;
                    if self.place == Place::Start {
                        if offset != 0 || height != 0 {
                            return Err(RestoreError::Malformed);
                        }
                    } else {
                        let stands = match (newest, self.place) {
                            (true, Place::ReceiveRef(_)) => op.opcode == Opcode::ReceiveRef,
                            (true, _) => op.opcode == Opcode::Receive,
                            (false, _) => matches!(
                                op.opcode,
                                Opcode::Call | Opcode::CallExt | Opcode::CallClosure
                            ),
                        };
                        if !stands || height != *under {
                            return Err(RestoreError::BadFrame);
                        }
                    }
                    // What `Process::enter` does for a call, without the
                    // call.
                    let under_frames = process.frames.last().map_or(0, |frame| frame.extent);
                    let count = process.frames.len() + 1;
                    let extent = under_frames
                        .checked_add(slots(code))
                        .and_then(|extent| extent.checked_add(code.max_stack));
                    let total = extent
                        .and_then(|extent| extent.checked_add(count.checked_mul(FRAME_WORDS)?))
                        .and_then(|total| total.checked_add(process.arena.used()));
                    let extent = match (extent, total) {
                        (Some(extent), Some(total)) if total <= process.limit => extent,
                        _ => return Err(RestoreError::NoRoom),
                    };
                    process
                        .stack
                        .try_reserve(slots(code).saturating_add(code.max_stack))
                        .map_err(|_| RestoreError::NoRoom)?;
                    process
                        .frames
                        .try_reserve(1)
                        .map_err(|_| RestoreError::NoRoom)?;
                    process.frames.push(Frame {
                        module,
                        function,
                        pc,
                        base: process.stack.len(),
                        extent,
                    });
                    process.fit();
                    let height = usize::try_from(height).map_err(|_| RestoreError::BadFrame)?;
                    self.frames -= 1;
                    self.stage = Reading::Terms(slots(code).saturating_add(height));
                }
                Reading::Terms(0) => self.stage = Reading::Frame,
                Reading::Terms(left) => {
                    let mut term = self.term.take().unwrap_or_else(|| {
                        Box::new(Decode::within_input(Context::Storage, self.position))
                    });
                    match term.run_known(input, &mut process.arena, atoms, budget) {
                        Ok(Step::Paused) => {
                            self.term = Some(term);
                            return Ok(Step::Paused);
                        }
                        Ok(Step::Done(word)) => {
                            // Room for it was reserved with its frame.
                            process.stack.push(word);
                            self.position = term.position();
                            self.stage = Reading::Terms(left - 1);
                        }
                        Err(DecodeFailure::Rejected(error)) => {
                            return Err(RestoreError::Term(error));
                        }
                        Err(DecodeFailure::HeapLimit) => return Err(RestoreError::NoRoom),
                        // An atom the table does not hold.
                        Err(DecodeFailure::Fault) => {
                            return Err(RestoreError::Term(DecodeError::UnknownAtom));
                        }
                    }
                    continue;
                }
                Reading::Ended => return Err(RestoreError::Fault),
            }
            self.position = self.position.saturating_add(reader.position());
        }
    }

    /// Every frame has been read.
    fn finish(&mut self, length: usize) -> Result<Step<Restored>, RestoreError> {
        if self.position != length || self.used != self.modules.len() {
            return Err(RestoreError::Malformed);
        }
        let mut process = self.process.take().ok_or(RestoreError::Fault)?;
        // The receive finds its operands where it left them. It does not
        // look at them again: what they said is in `waiting`.
        let (operands, reference) = match self.place {
            Place::Start => (0, None),
            Place::Receive => (1, None),
            Place::ReceiveRef(reference) => (2, Some(reference)),
        };
        if operands > 0 {
            let top = process.stack.len();
            process.stack.resize(top + operands, Word::NIL);
            process.waiting = Some((reference, Timeout::Infinity));
        }
        // What was decoded is all live, as after a collection: the next
        // one begins when the process has grown as it would have then.
        let young = process.arena.used().saturating_mul(2).max(MIN_YOUNG_WORDS);
        process.collect_at = young;
        process.collected = true;
        Ok(Step::Done(Restored {
            process,
            turn: self.turn,
            place: self.place,
        }))
    }
}

// ---------------------------------------------------------------------------
// Both, for a commit
// ---------------------------------------------------------------------------

/// Why a process could not be stored and built again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettleError {
    /// Its continuation is over the limit, or what decoding it gives does
    /// not fit the process's memory (contract 06 §4.5).
    SystemLimit,
    Fault(&'static str),
}

#[derive(Debug)]
enum Settling {
    Writing(Persist),
    Reading(Vec<u8>, Box<Restore>),
}

/// What the commit of a durable actor does to its process (contract 06
/// §4.4): the continuation is written, and the process becomes what
/// decoding it gives.
#[derive(Debug)]
pub(crate) struct Settle(Settling);

impl Settle {
    /// For a process that has committed `turn` turns, this one counted.
    pub(crate) fn new(turn: u64, max_bytes: usize) -> Self {
        Self(Settling::Writing(Persist::new(turn, max_bytes)))
    }

    /// Goes on until both are done or `budget` is spent. Gives the process
    /// as it is from now on, and its continuation.
    pub(crate) fn run(
        &mut self,
        process: &Process,
        release: &Release,
        atoms: &AtomTable,
        budget: &mut Budget,
    ) -> Result<Step<(Process, Vec<u8>)>, SettleError> {
        if let Settling::Writing(persist) = &mut self.0 {
            match persist.run(process, release, atoms, budget) {
                Ok(Step::Paused) => return Ok(Step::Paused),
                Ok(Step::Done(bytes)) => {
                    let restore = Box::new(Restore::new(process.arena.shard(), process.limit));
                    self.0 = Settling::Reading(bytes, restore);
                }
                Err(PersistError::TooLarge) => return Err(SettleError::SystemLimit),
                Err(PersistError::Fault(what)) => return Err(SettleError::Fault(what)),
            }
        }
        let Settling::Reading(bytes, restore) = &mut self.0 else {
            return Err(SettleError::Fault("a continuation was not written"));
        };
        match restore.run(bytes, release, atoms, budget) {
            Ok(Step::Paused) => Ok(Step::Paused),
            Ok(Step::Done(mut restored)) => {
                // The release is not in a continuation.
                restored.process.binding = process.binding;
                restored.process.bound = process.bound;
                Ok(Step::Done((restored.process, core::mem::take(bytes))))
            }
            Err(RestoreError::NoRoom) => Err(SettleError::SystemLimit),
            Err(_) => Err(SettleError::Fault("a continuation does not decode")),
        }
    }
}
