//! The logs of `GET /v1/logs` as both ends see them: the buffer a device
//! keeps its last lines in, and the line format a reader takes apart.

use std::collections::VecDeque;
use std::fmt::Write;

/// Lines a device keeps; older ones are dropped.
pub const LOG_LINES: usize = 48;
/// Bytes kept of one line.
pub const LOG_LINE_BYTES: usize = 120;

/// The last lines containers logged and the last lifecycle events. A line
/// has a sequence number, so a reader asks for what came after the last one
/// it saw.
#[derive(Debug, Default)]
pub struct LogRing {
    last: u32,
    lines: VecDeque<(u32, &'static str, String)>,
}

impl LogRing {
    /// An empty buffer.
    pub const fn new() -> LogRing {
        LogRing {
            last: 0,
            lines: VecDeque::new(),
        }
    }

    /// Adds a line of `kind` (`log` from a container, `event` from the
    /// runtime). Text past [`LOG_LINE_BYTES`] is cut, and line breaks
    /// become spaces: one line in the stream per line added.
    pub fn push(&mut self, kind: &'static str, text: &str) {
        let mut end = text.len().min(LOG_LINE_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let text = text[..end].replace(['\n', '\r'], " ");
        self.last = self.last.wrapping_add(1);
        if self.lines.len() == LOG_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back((self.last, kind, text));
    }

    /// Sequence number of the newest line, 0 before the first.
    pub fn last(&self) -> u32 {
        self.last
    }

    /// The kept lines newer than `seq`, one per line: `<seq> <kind> <text>`.
    /// A `seq` not reached yet is from before a restart, and gets every
    /// line: a reader that follows the logs then sees that the numbers
    /// began again, where it would otherwise wait for good.
    pub fn after(&self, seq: u32) -> String {
        let seq = if seq > self.last { 0 } else { seq };
        let mut out = String::new();
        for (n, kind, text) in self.lines.iter().filter(|(n, ..)| *n > seq) {
            // Writing to a String cannot fail.
            let _ = writeln!(out, "{n} {kind} {text}");
        }
        out
    }
}

/// One line of [`LogRing::after`] taken apart: its sequence number, kind
/// and text.
pub fn parse_log_line(line: &str) -> Option<(u32, &str, &str)> {
    let (seq, rest) = line.split_once(' ')?;
    let (kind, text) = rest.split_once(' ').unwrap_or((rest, ""));
    Some((seq.parse().ok()?, kind, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_back_after_a_sequence_number() {
        let mut ring = LogRing::new();
        assert_eq!((ring.last(), ring.after(0)), (0, String::new()));
        ring.push("event", "started run=1");
        ring.push("log", "hello");
        assert_eq!(ring.last(), 2);
        assert_eq!(ring.after(0), "1 event started run=1\n2 log hello\n");
        assert_eq!(ring.after(1), "2 log hello\n");
        assert_eq!(ring.after(2), "");
    }

    #[test]
    fn a_number_from_before_a_restart_gets_every_line() {
        let mut ring = LogRing::new();
        ring.push("log", "a");
        assert_eq!(ring.after(9999), "1 log a\n");
    }

    #[test]
    fn a_full_ring_drops_its_oldest_line() {
        let mut ring = LogRing::new();
        for n in 1..=LOG_LINES + 2 {
            ring.push("log", &n.to_string());
        }
        let kept = ring.after(0);
        assert_eq!(kept.lines().count(), LOG_LINES);
        assert_eq!(kept.lines().next(), Some("3 log 3"));
        // A reader two lines behind the oldest sees the gap in the numbers.
        assert_eq!(
            parse_log_line(kept.lines().next().expect("a line")),
            Some((3, "log", "3"))
        );
    }

    #[test]
    fn a_line_is_cut_at_a_character_and_stays_one_line() {
        let mut ring = LogRing::new();
        // 61 two-byte characters: the cut at 120 bytes falls between two.
        ring.push("log", &"é".repeat(61));
        ring.push("log", "one\ntwo\r\nthree");
        let kept = ring.after(0);
        let mut lines = kept.lines();
        assert_eq!(
            lines.next(),
            Some(format!("1 log {}", "é".repeat(60)).as_str())
        );
        assert_eq!(lines.next(), Some("2 log one two  three"));
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn lines_are_taken_apart() {
        assert_eq!(
            parse_log_line("7 log done, hash 12"),
            Some((7, "log", "done, hash 12"))
        );
        assert_eq!(parse_log_line("8 log"), Some((8, "log", "")));
        assert_eq!(parse_log_line("x log y"), None);
        assert_eq!(parse_log_line(""), None);
    }
}
