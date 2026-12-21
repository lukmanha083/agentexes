//! The device's log buffer for `GET /v1/logs`: one `LogRing` of
//! `edge-proto`, where its behaviour is tested, behind a lock.

use std::sync::Mutex;

use edge_proto::LogRing;

use crate::lock;

static RING: Mutex<LogRing> = Mutex::new(LogRing::new());

/// Adds a line of `kind` (`log` from a container, `event` from the runtime).
pub fn push(kind: &'static str, text: &str) {
    lock(&RING).push(kind, text);
}

/// Sequence number of the newest line, 0 before the first.
pub fn last() -> u32 {
    lock(&RING).last()
}

/// The kept lines newer than `seq`.
pub fn after(seq: u32) -> String {
    lock(&RING).after(seq)
}
