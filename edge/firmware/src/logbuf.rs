//! The last lines containers logged and the last lifecycle events, kept in
//! RAM for `GET /v1/logs`. A line has a sequence number, so a reader asks
//! for what came after the last one it saw.

use std::collections::VecDeque;
use std::fmt::Write;
use std::sync::Mutex;

use crate::lock;

/// Lines kept; older ones are dropped.
const LINES: usize = 48;
/// Bytes kept of one line.
const LINE_BYTES: usize = 120;

struct Ring {
    last: u32,
    lines: VecDeque<(u32, &'static str, String)>,
}

static RING: Mutex<Ring> = Mutex::new(Ring {
    last: 0,
    lines: VecDeque::new(),
});

/// Adds a line of `kind` (`log` from a container, `event` from the runtime).
pub fn push(kind: &'static str, text: &str) {
    let mut end = text.len().min(LINE_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    // One line in the stream per line added, whatever the text holds.
    let text = text[..end].replace(['\n', '\r'], " ");
    let mut ring = lock(&RING);
    ring.last = ring.last.wrapping_add(1);
    if ring.lines.len() == LINES {
        ring.lines.pop_front();
    }
    let seq = ring.last;
    ring.lines.push_back((seq, kind, text));
}

/// Sequence number of the newest line, 0 before the first.
pub fn last() -> u32 {
    lock(&RING).last
}

/// The kept lines newer than `seq`, one per line: `<seq> <kind> <text>`.
/// A `seq` this boot has not reached yet is from before a restart, and gets
/// every line: a reader that follows the logs then sees that the numbers
/// began again, where it would otherwise wait for good.
pub fn after(seq: u32) -> String {
    let ring = lock(&RING);
    let seq = if seq > ring.last { 0 } else { seq };
    let mut out = String::new();
    for (n, kind, text) in ring.lines.iter().filter(|(n, ..)| *n > seq) {
        // Writing to a String cannot fail.
        let _ = writeln!(out, "{n} {kind} {text}");
    }
    out
}
