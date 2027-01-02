//! The trace of a shard (contract 10 §5): what happened in it, as
//! records of sizes and identities, for whoever its host lets see them.
//!
//! A trace is no part of what a shard does: it is charged to nobody,
//! counted in no budget and stored nowhere, and a shard with one does
//! what it does without (§5.3). It is bounded by
//! [`crate::shard::Config::max_trace_records`]: the oldest record goes
//! for a new one, and is counted.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::num::NonZeroU64;

/// The slices of actors ([`Traced::Slice`]).
pub const SLICES: u8 = 1;
/// The ends of turns ([`Traced::Turn`]).
pub const TURNS: u8 = 2;
/// The messages: sent, taken, and arrived from another shard.
pub const MESSAGES: u8 = 4;
/// The host calls and their replies.
pub const CALLS: u8 = 8;
/// The exits of actors.
pub const EXITS: u8 = 16;
/// Every kind of record.
pub const ALL: u8 = SLICES | TURNS | MESSAGES | CALLS | EXITS;
/// The most actors a trace can be of alone.
pub const MAX_TRACED: usize = 64;

/// A record of a trace (contract 10 §5.2). None holds a term.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Traced {
    /// The shard was told a later time, before the next record.
    Time(u64),
    /// An actor ran for a slice: what it spent of it, and what its last
    /// instruction cost beyond it.
    Slice {
        /// The actor.
        serial: NonZeroU64,
        /// What it spent.
        reductions: u64,
        /// What its last instruction cost beyond the slice.
        beyond: u64,
    },
    /// A turn ended.
    Turn {
        /// The actor.
        serial: NonZeroU64,
        /// The number of the turn (contract 05 §2.1).
        turn: u64,
        /// 0 committed, 1 aborted, 2 the actor ended with it.
        outcome: u8,
        /// What the turn spent.
        reductions: u64,
    },
    /// The effect of a `SEND` was applied, at the commit of its turn.
    Sent {
        /// The sender.
        from: NonZeroU64,
        /// The shard of the receiver.
        shard: u32,
        /// The receiver.
        to: NonZeroU64,
        /// The size of the message.
        bytes: usize,
    },
    /// An actor took a message from its mailbox.
    Taken {
        /// The actor.
        serial: NonZeroU64,
        /// The size of the message.
        bytes: usize,
    },
    /// A message of another shard arrived, in a batch.
    Arrived {
        /// The shard it came from.
        shard: u32,
        /// The receiver.
        to: NonZeroU64,
        /// The size of the message.
        bytes: usize,
        /// Whether it was delivered, or dropped.
        delivered: bool,
    },
    /// A `HOST_CALL` passed its checks.
    Call {
        /// The actor.
        serial: NonZeroU64,
        /// The function, by its number (contract 09 §9.3).
        function: u8,
        /// The Reference of a request, 0 for an immediate call.
        reference: u64,
    },
    /// The reply of a request was delivered.
    Reply {
        /// The actor.
        serial: NonZeroU64,
        /// The Reference of the request.
        reference: u64,
        /// Whether the result is `{ok, _}`.
        ok: bool,
    },
    /// An actor ended.
    Exit {
        /// The actor.
        serial: NonZeroU64,
        /// How, as in contract 07 §3.6.
        how: u8,
    },
}

/// What a shard holds of its trace.
#[derive(Debug, Default)]
pub(crate) struct Trace {
    /// The kinds of record that are made: none, and the trace is off.
    what: u8,
    /// The actors that are traced alone, in order; none is every actor.
    only: Vec<NonZeroU64>,
    records: VecDeque<Traced>,
    /// How many were dropped since the records were last taken.
    lost: u64,
    /// The time of the last record [`Traced::Time`].
    told: Option<u64>,
}

impl Trace {
    /// Traces the kinds `what` from now on, of `only` alone if there are
    /// any.
    pub(crate) fn set(&mut self, what: u8, only: &[NonZeroU64]) {
        self.what = what & ALL;
        self.only = only.to_vec();
        self.only.sort_unstable();
    }

    /// Whether a record of `kind` about `serial` is made.
    #[inline]
    pub(crate) fn wants(&self, kind: u8, serial: NonZeroU64) -> bool {
        self.what & kind != 0 && (self.only.is_empty() || self.only.binary_search(&serial).is_ok())
    }

    /// Holds `record`, made at the time `now`, and at most `most`
    /// records with it.
    #[cold]
    #[inline(never)]
    pub(crate) fn push(&mut self, now: u64, most: usize, record: Traced) {
        if self.told.is_none_or(|told| now > told) {
            self.told = Some(now);
            self.hold(most, Traced::Time(now));
        }
        self.hold(most, record);
    }

    fn hold(&mut self, most: usize, record: Traced) {
        while self.records.len() >= most.max(1) {
            self.records.pop_front();
            self.lost = self.lost.saturating_add(1);
        }
        if most == 0 {
            self.lost = self.lost.saturating_add(1);
        } else {
            self.records.push_back(record);
        }
    }

    /// How many were dropped, and the records, which are forgotten.
    pub(crate) fn take(&mut self) -> (u64, Vec<Traced>) {
        (
            core::mem::take(&mut self.lost),
            core::mem::take(&mut self.records).into(),
        )
    }
}
