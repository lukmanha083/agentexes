//! Rows put into a sheet or taken out of it: the rows below get another
//! number, and every reference to them, in the formulas of all sheets, in
//! named ranges, merged cells, rules and links, is written anew as Excel
//! writes it (specification §5.18).
//!
//! A formula is not parsed here but searched for references, so that one
//! with a function `xlsxcalc` does not know is rewritten too. What is not
//! known to be right afterwards is refused: nothing is written then.

use std::collections::BTreeMap;

use crate::Error;
use crate::sheet::{COLUMNS, ROWS, column, escaped, push_number};
use crate::xml::{Tag, attribute, attributes, next_tag, unescape};

/// What is done to the rows of a sheet. Rows are counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// `count` empty rows before the row `at`.
    Insert {
        /// The first new row.
        at: usize,
        /// How many.
        count: usize,
    },
    /// The rows from `at` on are taken out.
    Delete {
        /// The first row that goes.
        at: usize,
        /// How many.
        count: usize,
    },
    /// Rows were added below `last`, the last row the sheet had: no cell
    /// has another place, but what ended at that row takes the new rows in.
    Extend {
        /// The last row before.
        last: usize,
        /// How many rows were added.
        count: usize,
    },
}

impl Change {
    /// The number a row has afterwards; `None` if it is not there any more.
    fn row(self, row: usize) -> Option<usize> {
        match self {
            Change::Insert { at, count } if row >= at => Some(row + count).filter(|&r| r <= ROWS),
            Change::Delete { at, count } if row >= at + count => Some(row - count),
            Change::Delete { at, .. } if row >= at => None,
            _ => Some(row),
        }
    }

    /// The rows a range of rows covers afterwards: one that rows are put
    /// into grows, one that loses rows shrinks.
    fn range(self, first: usize, last: usize) -> Option<(usize, usize)> {
        match self {
            Change::Insert { at, count } => {
                let a = if first >= at { first + count } else { first };
                let b = if last >= at {
                    (last + count).min(ROWS)
                } else {
                    last
                };
                (a <= ROWS).then_some((a, b))
            }
            Change::Extend { last: end, count } => {
                let grown = if last == end && first <= end {
                    (last + count).min(ROWS)
                } else {
                    last
                };
                Some((first, grown))
            }
            Change::Delete { at, count } => {
                let end = at + count;
                let a = if first < at {
                    first
                } else if first >= end {
                    first - count
                } else {
                    at
                };
                let b = if last < at {
                    last
                } else if last >= end {
                    last - count
                } else {
                    at - 1
                };
                (a <= b).then_some((a, b))
            }
        }
    }

    /// The row that is where a row was that is not there any more.
    fn stand_in(self) -> usize {
        match self {
            Change::Insert { at, .. } | Change::Delete { at, .. } => at.clamp(1, ROWS),
            Change::Extend { last, .. } => last.clamp(1, ROWS),
        }
    }
}

/// One end of a reference: `$B$7`, `B`, `7`.
#[derive(Clone, Copy)]
struct End {
    /// The column from 1, whether it is fixed (`$`), and where its letters are.
    col: Option<(usize, bool, (usize, usize))>,
    /// The row from 1, whether it is fixed, and where its digits are.
    row: Option<(usize, bool, (usize, usize))>,
}

/// The end of a reference that `text[from..to]` is, if it is one.
fn end(text: &[u8], from: usize, to: usize) -> Option<End> {
    let token = text.get(from..to)?;
    let mut at = 0;
    let mut dollar = token.first() == Some(&b'$');
    at += usize::from(dollar);
    let letters = at;
    while token.get(at).is_some_and(u8::is_ascii_alphabetic) {
        at += 1;
    }
    let mut col = None;
    if at > letters {
        if at - letters > 3 {
            return None;
        }
        let value = token[letters..at].iter().fold(0usize, |n, b| {
            n * 26 + usize::from(b.to_ascii_uppercase() - b'A') + 1
        });
        if value > COLUMNS {
            return None;
        }
        col = Some((value, dollar, (from + letters, from + at)));
        dollar = token.get(at) == Some(&b'$');
        at += usize::from(dollar);
    }
    let digits = at;
    while token.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    let mut row = None;
    if at > digits {
        if at - digits > 7 || token[digits] == b'0' {
            return None;
        }
        let value = token[digits..at]
            .iter()
            .fold(0usize, |n, b| n * 10 + usize::from(b - b'0'));
        if value > ROWS {
            return None;
        }
        row = Some((value, dollar, (from + digits, from + at)));
    } else if dollar {
        return None;
    }
    (at == token.len() && (col.is_some() || row.is_some())).then_some(End { col, row })
}

/// The sheet a reference is on.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    /// The sheet the formula is on.
    Own,
    /// A sheet of this workbook, by name.
    Sheet(String),
    /// A sheet of another workbook.
    Elsewhere,
    /// The sheets from one to another (`Jan:Mar!B2`).
    Through(String, String),
}

/// A reference in a formula: `text[from..to]`, without the name of its sheet.
struct Found {
    from: usize,
    to: usize,
    place: Place,
    first: End,
    second: Option<End>,
}

fn in_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'$' | b'\\' | b'?') || b >= 0x80
}

fn name_end(text: &[u8], mut at: usize) -> usize {
    while text.get(at).is_some_and(|&b| in_name(b)) {
        at += 1;
    }
    at
}

/// Reads the reference that begins at `at`, if one does, and gives where
/// to read on.
fn reference(text: &[u8], at: usize, place: Place, found: &mut Vec<Found>) -> usize {
    let to = name_end(text, at);
    let Some(first) = end(text, at, to) else {
        return to;
    };
    // Spaces may stand around the colon of a range (`A1 : A3`).
    let spaces = |mut at: usize| {
        while matches!(text.get(at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            at += 1;
        }
        at
    };
    let colon = spaces(to);
    if text.get(colon) == Some(&b':') {
        let begins = spaces(colon + 1);
        let last = name_end(text, begins);
        let alike = |second: &End| {
            first.col.is_some() == second.col.is_some()
                && first.row.is_some() == second.row.is_some()
        };
        if last > begins
            && !matches!(text.get(last), Some(b'!' | b'('))
            && let Some(second) = end(text, begins, last).filter(alike)
        {
            found.push(Found {
                from: at,
                to: last,
                place,
                first,
                second: Some(second),
            });
            return last;
        }
    }
    // A column or a row by itself is a name or a number.
    if first.col.is_some() && first.row.is_some() {
        found.push(Found {
            from: at,
            to,
            place,
            first,
            second: None,
        });
    }
    to
}

/// The references in a formula, in their order.
fn references(text: &[u8]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0;
    // Whether what was read last names another workbook (`[1]`).
    let mut outside = false;
    while let Some(&b) = text.get(at) {
        let was_outside = std::mem::take(&mut outside);
        match b {
            b'"' => {
                at += 1;
                while text.get(at).is_some_and(|&b| b != b'"') {
                    at += 1;
                }
                at += 1;
            }
            b'\'' => {
                let mut name = Vec::new();
                let mut to = at + 1;
                loop {
                    match text.get(to) {
                        None => return found,
                        Some(b'\'') if text.get(to + 1) == Some(&b'\'') => {
                            name.push(b'\'');
                            to += 2;
                        }
                        Some(b'\'') => break,
                        Some(&b) => {
                            name.push(b);
                            to += 1;
                        }
                    }
                }
                if text.get(to + 1) != Some(&b'!') {
                    at = to + 1;
                    continue;
                }
                let name = String::from_utf8_lossy(&name).into_owned();
                let place = if name.contains('[') {
                    Place::Elsewhere
                } else if let Some((from, through)) = name.split_once(':') {
                    Place::Through(from.to_string(), through.to_string())
                } else {
                    Place::Sheet(name)
                };
                at = reference(text, to + 2, place, &mut found);
            }
            b'[' => {
                let mut depth = 0usize;
                while let Some(&b) = text.get(at) {
                    at += 1;
                    match b {
                        b'[' => depth += 1,
                        b']' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                outside = true;
            }
            b'#' => {
                at += 1;
                while text
                    .get(at)
                    .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'/')
                {
                    at += 1;
                }
                at += usize::from(matches!(text.get(at), Some(b'!' | b'?')));
            }
            b if in_name(b) => {
                let to = name_end(text, at);
                let name =
                    |from: usize, to: usize| String::from_utf8_lossy(&text[from..to]).into_owned();
                match text.get(to) {
                    Some(b'!') => {
                        let place = if was_outside {
                            Place::Elsewhere
                        } else {
                            Place::Sheet(name(at, to))
                        };
                        at = reference(text, to + 1, place, &mut found);
                    }
                    Some(b'(') => at = to + 1,
                    Some(b':')
                        if name_end(text, to + 1) > to + 1
                            && text.get(name_end(text, to + 1)) == Some(&b'!') =>
                    {
                        let last = name_end(text, to + 1);
                        let place = if was_outside {
                            Place::Elsewhere
                        } else {
                            Place::Through(name(at, to), name(to + 1, last))
                        };
                        at = reference(text, last + 1, place, &mut found);
                    }
                    _ => at = reference(text, at, Place::Own, &mut found),
                }
            }
            _ => at += 1,
        }
    }
    found
}

/// `text` with each of `edits` (from, to, what is put there), which are in
/// their order.
fn replaced(text: &[u8], edits: &[(usize, usize, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 8);
    let mut done = 0;
    for (from, to, with) in edits {
        out.extend_from_slice(&text[done..*from]);
        out.extend_from_slice(with);
        done = *to;
    }
    out.extend_from_slice(&text[done..]);
    out
}

/// Appends a formula as the text of an element: quotes stay as they are.
fn in_text(formula: &[u8], out: &mut Vec<u8>) {
    for &b in formula {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            0..=8 | 11..=31 => {}
            b => out.push(b),
        }
    }
}

fn digits(value: usize) -> Vec<u8> {
    let mut out = Vec::new();
    push_number(value, &mut out);
    out
}

fn letters(col: usize) -> Vec<u8> {
    let (letters, count) = column(col - 1);
    letters[..count].to_vec()
}

/// The formula a cell has that shares the formula `text` of a cell `rows`
/// above and `cols` to the left of it: what is not fixed moves along.
fn translated(text: &[u8], rows: isize, cols: isize) -> Result<Vec<u8>, Error> {
    if rows == 0 && cols == 0 {
        return Ok(text.to_vec());
    }
    let outside = || Error::new("a formula that cells share names a cell outside the sheet");
    let mut edits = Vec::new();
    for found in references(text) {
        for end in [Some(found.first), found.second].into_iter().flatten() {
            if let Some((col, false, (from, to))) = end.col {
                let col = col
                    .checked_add_signed(cols)
                    .filter(|c| (1..=COLUMNS).contains(c))
                    .ok_or_else(outside)?;
                edits.push((from, to, letters(col)));
            }
            if let Some((row, false, (from, to))) = end.row {
                let row = row
                    .checked_add_signed(rows)
                    .filter(|r| (1..=ROWS).contains(r))
                    .ok_or_else(outside)?;
                edits.push((from, to, digits(row)));
            }
        }
    }
    Ok(replaced(text, &edits))
}

/// Where the value of an attribute is in `part`, which it was read from.
fn offset(part: &[u8], value: &[u8]) -> Result<usize, Error> {
    (value.as_ptr() as usize)
        .checked_sub(part.as_ptr() as usize)
        .filter(|at| at + value.len() <= part.len())
        .ok_or_else(|| Error::new("the sheet cannot be changed"))
}

/// The sheet `part` without an extension that holds a list of conditional
/// formats with none in it, and without a list of extensions that holds
/// nothing then: Excel takes a file with either for damaged.
fn pruned(part: &[u8]) -> Vec<u8> {
    let mut gone: Vec<(usize, usize)> = Vec::new();
    // The extension that was opened last, and the list: where it began,
    // how many extensions it keeps, whether one was taken from it.
    let mut extension = None;
    let mut list: Option<(usize, usize, bool)> = None;
    let mut at = 0;
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        match (tag.name, tag.closing) {
            (b"extLst", false) if !tag.empty => list = Some((tag.from, 0, false)),
            (b"extLst", true) => {
                if let Some((from, 0, true)) = list.take() {
                    gone.retain(|(began, _)| *began < from);
                    gone.push((from, tag.to));
                }
            }
            (b"ext", false) => {
                extension = Some(tag.from);
                if let Some((_, kept, _)) = list.as_mut() {
                    *kept += 1;
                }
            }
            (b"conditionalFormattings", false) if !tag.empty => {
                let closes = |from: usize, name: &[u8]| {
                    next_tag(part, from).filter(|next| {
                        next.closing
                            && next.name == name
                            && part[from..next.from].iter().all(u8::is_ascii_whitespace)
                    })
                };
                let end = closes(tag.to, b"conditionalFormattings")
                    .and_then(|inner| closes(inner.to, b"ext"));
                let opened = extension.filter(|&from| {
                    next_tag(part, from).is_some_and(|open| {
                        part[open.to..tag.from].iter().all(u8::is_ascii_whitespace)
                    })
                });
                if let (Some(end), Some(from)) = (end, opened) {
                    gone.push((from, end.to));
                    at = end.to;
                    if let Some((_, kept, taken)) = list.as_mut() {
                        *kept = kept.saturating_sub(1);
                        *taken = true;
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::with_capacity(part.len());
    let mut done = 0;
    for (from, to) in gone {
        if from >= done {
            out.extend_from_slice(&part[done..from]);
            done = to;
        }
    }
    out.extend_from_slice(&part[done..]);
    out
}

/// The content of the element `tag` opens, if it is text alone, and where
/// the tag is that closes it.
fn content<'a>(part: &'a [u8], tag: &Tag) -> Option<(&'a [u8], usize)> {
    if tag.empty || tag.closing {
        return None;
    }
    let close = next_tag(part, tag.to)?;
    (close.closing && close.name == tag.name).then(|| (&part[tag.to..close.from], close.from))
}

/// The row above new rows, whose look they are given.
struct Above {
    number: usize,
    /// The name of its tag, and of the tags of its cells.
    name: Vec<u8>,
    cell: Vec<u8>,
    /// Its attributes that are a look.
    look: Vec<u8>,
    /// Its cells that have a style: the letters of the column, the style.
    cells: Vec<(Vec<u8>, Vec<u8>)>,
}

/// An element whose children may go (`mergeCells`): where its opening tag
/// is in what was written, and how many children stayed and went.
struct Holder {
    from: usize,
    to: usize,
    kept: usize,
    dropped: usize,
}

/// A change to the rows of one sheet of a workbook.
pub struct Shift<'a> {
    change: Change,
    /// The sheet whose rows change.
    target: &'a str,
    /// The sheets of the workbook in their order.
    sheets: &'a [String],
    /// How many references name only rows that are taken out (`#REF!`).
    pub broken: usize,
    /// The first place that has one.
    pub first_broken: Option<String>,
    /// Whether the caller rewrites the drawing of the target, what lies on
    /// the sheet, with [`Shift::anchors`]; a sheet with one is refused
    /// otherwise.
    pub drawing: bool,
    /// Whether the ranges that are read take in rows added below them.
    joined: bool,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

impl<'a> Shift<'a> {
    /// A change to the rows of the sheet `target`, one of `sheets`.
    pub fn new(change: Change, target: &'a str, sheets: &'a [String]) -> Self {
        Shift {
            change,
            target,
            sheets,
            broken: 0,
            first_broken: None,
            drawing: false,
            joined: false,
        }
    }

    /// Whether the sheets from `from` to `through` include the target; a
    /// name that is no sheet counts as one that may.
    fn among(&self, from: &str, through: &str) -> bool {
        let place = |name: &str| self.sheets.iter().position(|sheet| same(sheet, name));
        let target = place(self.target);
        match (place(from), place(through), target) {
            (Some(a), Some(b), Some(t)) => (a.min(b)..=a.max(b)).contains(&t),
            _ => true,
        }
    }

    /// The formula `text`, of a cell of the target (`own`) or of another
    /// sheet, with its references to the target as they are afterwards;
    /// `None` if it stays as it is. And whether it names the target at all.
    fn formula(
        &mut self,
        text: &[u8],
        own: bool,
        at: &dyn Fn() -> String,
    ) -> Result<(Option<Vec<u8>>, bool), Error> {
        if !own && !text.contains(&b'!') {
            return Ok((None, false));
        }
        let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
        let mut touched = false;
        for found in references(text) {
            let ours = match &found.place {
                Place::Own => own,
                Place::Sheet(name) => same(name, self.target),
                Place::Elsewhere => false,
                Place::Through(from, through) => {
                    if self.among(from, through) {
                        return Err(Error::new(format!(
                            "{} has a reference through several sheets ({from}:{through}), which is not rewritten; nothing was written",
                            at()
                        )));
                    }
                    false
                }
            };
            if !ours {
                continue;
            }
            touched = true;
            let rows = (found.first.row, found.second.and_then(|second| second.row));
            let alive = match rows {
                (Some((row, _, place)), None) if found.second.is_none() => {
                    self.change.row(row).map(|new| {
                        if new != row {
                            edits.push((place.0, place.1, digits(new)));
                        }
                    })
                }
                (Some((first, _, a)), Some((last, _, b))) => {
                    // `A9:A2` is the range `A2:A9`.
                    let (low, high) = (first.min(last), first.max(last));
                    self.change.range(low, high).map(|(new_low, new_high)| {
                        let (new_first, new_last) = if first <= last {
                            (new_low, new_high)
                        } else {
                            (new_high, new_low)
                        };
                        if new_first != first {
                            edits.push((a.0, a.1, digits(new_first)));
                        }
                        if new_last != last {
                            edits.push((b.0, b.1, digits(new_last)));
                        }
                    })
                }
                // Whole columns.
                _ => Some(()),
            };
            if alive.is_none() {
                edits.push((found.from, found.to, b"#REF!".to_vec()));
                self.broken += 1;
                if self.first_broken.is_none() {
                    self.first_broken = Some(at());
                }
            }
        }
        Ok(((!edits.is_empty()).then(|| replaced(text, &edits)), touched))
    }

    /// One range of a list (`A1:B7`) as it is afterwards; `None` if all of
    /// it is taken out. With `stay`, a single cell is then the cell that is
    /// where it was.
    fn span(&self, item: &[u8], stay: bool) -> Result<Option<Vec<u8>>, Error> {
        let unknown = || {
            Error::new(format!(
                "the sheet has a range that is not understood ({}); nothing was written",
                String::from_utf8_lossy(&item[..item.len().min(40)])
            ))
        };
        let Some(colon) = item.iter().position(|&b| b == b':') else {
            let cell = end(item, 0, item.len()).ok_or_else(unknown)?;
            let (Some(_), Some((row, _, place))) = (cell.col, cell.row) else {
                return Err(unknown());
            };
            let new = match self.change.row(row) {
                Some(new) => new,
                None if stay => self.change.stand_in(),
                None => return Ok(None),
            };
            return Ok(Some(replaced(item, &[(place.0, place.1, digits(new))])));
        };
        let first = end(item, 0, colon).ok_or_else(unknown)?;
        let second = end(item, colon + 1, item.len()).ok_or_else(unknown)?;
        match (first.row, second.row) {
            (Some((a, _, at_a)), Some((b, _, at_b))) if a <= b => {
                // Only what is said of the rows of a sheet takes rows added
                // below it in: not cells shown as one, nor a link.
                let new = match self.change {
                    Change::Extend { .. } if !self.joined => Some((a, b)),
                    _ => self.change.range(a, b),
                };
                Ok(new.map(|(new_a, new_b)| {
                    replaced(
                        item,
                        &[
                            (at_a.0, at_a.1, digits(new_a)),
                            (at_b.0, at_b.1, digits(new_b)),
                        ],
                    )
                }))
            }
            (None, None) => Ok(Some(item.to_vec())),
            _ => Err(unknown()),
        }
    }

    /// For the ranges of a rule, how far the first cell that is left of
    /// them is below and right of the first cell they had: the formulas of
    /// a rule are written for the first cell, and where that is taken out
    /// they are those of the cell that is first afterwards.
    fn lift(&self, value: &[u8]) -> (isize, isize) {
        let Change::Delete { at, count } = self.change else {
            return (0, 0);
        };
        let corners = |item: &[u8]| {
            let colon = item.iter().position(|&b| b == b':');
            let first = end(item, 0, colon.unwrap_or(item.len()))?;
            let last = match colon {
                Some(colon) => end(item, colon + 1, item.len())?,
                None => first,
            };
            Some((first.row?.0, first.col?.0, last.row?.0))
        };
        let mut items = value.split(|&b| b == b' ').filter(|item| !item.is_empty());
        let Some((row, col, last)) = items.next().and_then(corners) else {
            return (0, 0);
        };
        if row < at || row >= at + count {
            return (0, 0);
        }
        let left = if last >= at + count {
            Some((at + count, col))
        } else {
            items
                .filter_map(corners)
                .find(|&(_, _, last)| last < at || last >= at + count)
                .map(|(first, col, _)| {
                    let first = if first >= at && first < at + count {
                        at + count
                    } else {
                        first
                    };
                    (first, col)
                })
        };
        left.map_or((0, 0), |(new_row, new_col)| {
            (
                new_row as isize - row as isize,
                new_col as isize - col as isize,
            )
        })
    }

    /// A list of ranges (`A1:B7 D4`) as it is afterwards; empty if all of
    /// them are taken out.
    fn list(&self, value: &[u8], stay: bool) -> Result<Vec<u8>, Error> {
        let mut out = Vec::with_capacity(value.len() + 8);
        for item in value.split(|&b| b == b' ').filter(|item| !item.is_empty()) {
            if let Some(new) = self.span(item, stay)? {
                if !out.is_empty() {
                    out.push(b' ');
                }
                out.extend_from_slice(&new);
            }
        }
        Ok(out)
    }

    /// The part of a sheet named `name` as it is afterwards: of the target
    /// (`own`), its rows, cells and ranges too; of another sheet, the
    /// formulas that name the target.
    pub fn sheet(&mut self, part: &[u8], name: &str, own: bool) -> Result<Vec<u8>, Error> {
        if !own && !part.contains(&b'!') {
            return Ok(part.to_vec());
        }
        let refused = |what: &str| {
            Error::new(format!(
                "the sheet \"{name}\" has {what}, which rows put in or taken out would make wrong; nothing was written"
            ))
        };
        let mut out: Vec<u8> = Vec::with_capacity(part.len() + part.len() / 16);
        // Up to here `part` was written or left out.
        let mut done = 0;
        let mut at = 0;
        let mut in_data = false;
        // The row that is open: its number, its number afterwards, and
        // where it begins in `out` if it is taken out.
        let (mut row, mut next_row, mut new_row) = (0usize, 1usize, 0usize);
        let mut dead: Option<usize> = None;
        let (mut col, mut next_col) = (0usize, 1usize);
        let mut filled = false;
        let mut above: Option<Above> = None;
        // The formulas cells share, by their number: the text, the row and
        // the column of the cell that has it; `None` for one left shared.
        type Master = Option<(Vec<u8>, usize, usize)>;
        let mut masters: BTreeMap<Vec<u8>, Master> = BTreeMap::new();
        let mut holder: Option<Holder> = None;
        // How far the formulas of the rule that is read are moved first.
        let mut lift = (0isize, 0isize);
        // The element that is being left out, to its end.
        let mut skipping: Option<Vec<u8>> = None;
        let mut extension = false;
        // Inside a conditional format of the newer kind there.
        let mut newer = false;
        // Whether such a one was left out.
        let mut emptied = false;

        // The rows that are new, with the look of the row above them.
        let change = self.change;
        let fill = |out: &mut Vec<u8>, above: &Option<Above>| {
            let (Change::Insert { at, count }, Some(above)) = (change, above) else {
                return;
            };
            if above.number + 1 != at {
                return;
            }
            for row in at..at + count {
                out.push(b'<');
                out.extend_from_slice(&above.name);
                out.extend_from_slice(b" r=\"");
                push_number(row, out);
                out.push(b'"');
                out.extend_from_slice(&above.look);
                if above.cells.is_empty() {
                    out.extend_from_slice(b"/>");
                    continue;
                }
                out.push(b'>');
                for (letters, style) in &above.cells {
                    out.push(b'<');
                    out.extend_from_slice(&above.cell);
                    out.extend_from_slice(b" r=\"");
                    out.extend_from_slice(letters);
                    push_number(row, out);
                    out.extend_from_slice(b"\" s=\"");
                    out.extend_from_slice(style);
                    out.extend_from_slice(b"\"/>");
                }
                out.extend_from_slice(b"</");
                out.extend_from_slice(&above.name);
                out.push(b'>');
            }
        };
        // The name of a tag as it is written, with its prefix.
        let written = |tag: &Tag| -> Vec<u8> {
            let length = tag.to - tag.from - 2 - usize::from(tag.empty) - tag.attributes.len();
            part[tag.from + 1..tag.from + 1 + length].to_vec()
        };

        while let Some(tag) = next_tag(part, at) {
            at = tag.to;
            if let Some(element) = &skipping {
                if tag.closing && tag.name == element.as_slice() {
                    done = tag.to;
                    skipping = None;
                }
                continue;
            }
            // Leaves the element `tag` opens out.
            macro_rules! leave_out {
                () => {{
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.to;
                    if !tag.empty {
                        skipping = Some(tag.name.to_vec());
                    }
                }};
            }
            // Writes the value of an attribute anew.
            macro_rules! set {
                ($value:expr, $new:expr) => {{
                    let value: &[u8] = $value;
                    let from = offset(part, value)?;
                    out.extend_from_slice(&part[done..from]);
                    out.extend_from_slice($new);
                    done = from + value.len();
                }};
            }
            match (tag.name, tag.closing) {
                (b"sheetData", false) => in_data = !tag.empty,
                (b"sheetData", true) => {
                    in_data = false;
                    if own && !filled {
                        out.extend_from_slice(&part[done..tag.from]);
                        done = tag.from;
                        fill(&mut out, &above);
                        filled = true;
                    }
                }
                (b"row", false) if in_data => {
                    row = attribute(tag.attributes, b"r")
                        .and_then(|r| std::str::from_utf8(r).ok()?.parse().ok())
                        .unwrap_or(next_row);
                    next_row = row + 1;
                    next_col = 1;
                    new_row = row;
                    if !own {
                        continue;
                    }
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.from;
                    match self.change {
                        Change::Insert { at, .. } => {
                            if row >= at && !filled {
                                fill(&mut out, &above);
                                filled = true;
                            }
                            new_row = self.change.row(row).ok_or_else(|| {
                                Error::new(format!(
                                    "the rows of the sheet \"{name}\" would go past the last row a sheet can have; nothing was written"
                                ))
                            })?;
                            if row + 1 == at {
                                let mut look = Vec::new();
                                for (key, value) in attributes(tag.attributes) {
                                    if matches!(
                                        key,
                                        b"s" | b"customFormat" | b"ht" | b"customHeight" | b"spans"
                                    ) {
                                        look.push(b' ');
                                        look.extend_from_slice(key);
                                        look.extend_from_slice(b"=\"");
                                        look.extend_from_slice(value);
                                        look.push(b'"');
                                    }
                                }
                                above = Some(Above {
                                    number: row,
                                    name: written(&tag),
                                    cell: b"c".to_vec(),
                                    look,
                                    cells: Vec::new(),
                                });
                            }
                        }
                        Change::Delete { .. } => match self.change.row(row) {
                            Some(new) => new_row = new,
                            None => dead = Some(out.len()),
                        },
                        Change::Extend { .. } => {}
                    }
                    if new_row != row {
                        match attribute(tag.attributes, b"r") {
                            Some(value) => set!(value, &digits(new_row)),
                            None => {
                                let after = tag.from + 1 + written(&tag).len();
                                out.extend_from_slice(&part[done..after]);
                                out.extend_from_slice(b" r=\"");
                                push_number(new_row, &mut out);
                                out.push(b'"');
                                done = after;
                            }
                        }
                    }
                    if tag.empty
                        && let Some(from) = dead.take()
                    {
                        out.truncate(from);
                        done = tag.to;
                    }
                }
                (b"row", true) if in_data => {
                    if let Some(from) = dead.take() {
                        out.truncate(from);
                        done = tag.to;
                    }
                }
                (b"c", false) if in_data => {
                    let place = attribute(tag.attributes, b"r");
                    let count = place.map_or(0, |r| {
                        r.iter().take_while(|b| b.is_ascii_alphabetic()).count()
                    });
                    col = place
                        .and_then(|r| end(r, 0, count))
                        .and_then(|end| Some(end.col?.0))
                        .unwrap_or(next_col);
                    next_col = col + 1;
                    if !own {
                        continue;
                    }
                    if let (Some(above), Some(style)) =
                        (above.as_mut(), attribute(tag.attributes, b"s"))
                        && above.number == row
                        && (1..=COLUMNS).contains(&col)
                    {
                        above.cell = written(&tag);
                        above.cells.push((letters(col), style.to_vec()));
                    }
                    if new_row != row
                        && let Some(place) = place
                    {
                        set!(&place[count..], &digits(new_row));
                    }
                }
                (b"f", false) if in_data => {
                    let kind = attribute(tag.attributes, b"t");
                    let text = content(part, &tag);
                    if text.is_none() && !tag.empty {
                        return Err(refused("a formula that is not plain text"));
                    }
                    let raw = text.map_or(&b""[..], |(raw, _)| raw);
                    let close = text.map_or(tag.to, |(_, close)| close);
                    let (cell_row, cell_col) = (new_row, col);
                    let here = || {
                        let mut place = letters(cell_col.clamp(1, COLUMNS));
                        push_number(cell_row, &mut place);
                        format!("{name}!{}", String::from_utf8_lossy(&place))
                    };
                    let mut formula = Vec::new();
                    unescape(raw, &mut formula);
                    // Whether the cell is written as one with a formula of
                    // its own, and the text of that formula.
                    let mut plain = false;
                    match kind {
                        Some(b"dataTable") if own => return Err(refused("a data table")),
                        Some(b"array") if own => {
                            let range = attribute(tag.attributes, b"ref").unwrap_or_default();
                            let cut = || {
                                refused(
                                    "a formula over several cells (an array formula) where the rows change",
                                )
                            };
                            let colon = range.iter().position(|&b| b == b':');
                            let rows = |from: usize, to: usize| {
                                end(range, from, to).and_then(|end| Some(end.row?.0))
                            };
                            let (first, last) = match colon {
                                Some(colon) => (rows(0, colon), rows(colon + 1, range.len())),
                                None => (rows(0, range.len()), rows(0, range.len())),
                            };
                            let (Some(first), Some(last)) = (first, last) else {
                                return Err(cut());
                            };
                            let whole = match self.change {
                                Change::Insert { at, .. } => !(first < at && at <= last),
                                Change::Delete { at, count } => {
                                    last < at
                                        || first >= at + count
                                        || (first >= at && last < at + count)
                                }
                                Change::Extend { .. } => true,
                            };
                            if !whole {
                                return Err(cut());
                            }
                            if dead.is_none() && !range.is_empty() {
                                let new = self.list(range, false)?;
                                set!(range, &new);
                            }
                        }
                        Some(b"shared") => {
                            let number = attribute(tag.attributes, b"si")
                                .unwrap_or_default()
                                .to_vec();
                            if !formula.is_empty() && attribute(tag.attributes, b"ref").is_some() {
                                // The cell that has the text.
                                let touched = own || self.touches(&formula)?;
                                plain = touched;
                                masters
                                    .insert(number, touched.then(|| (formula.clone(), row, col)));
                            } else if formula.is_empty() {
                                match masters.get(&number) {
                                    Some(Some((master, master_row, master_col))) => {
                                        formula = translated(
                                            master,
                                            row as isize - *master_row as isize,
                                            col as isize - *master_col as isize,
                                        )?;
                                        plain = true;
                                    }
                                    Some(None) => continue,
                                    None => {
                                        return Err(refused(
                                            "a formula cells share whose text comes after them",
                                        ));
                                    }
                                }
                            } else {
                                // A cell of the group with a text of its own.
                                plain = own || self.touches(&formula)?;
                            }
                        }
                        _ => {}
                    }
                    if dead.is_some() || formula.is_empty() {
                        continue;
                    }
                    let (new, _) = self.formula(&formula, own, &here)?;
                    if plain {
                        out.extend_from_slice(&part[done..tag.from]);
                        out.push(b'<');
                        out.extend_from_slice(&written(&tag));
                        for (key, value) in attributes(tag.attributes) {
                            if !matches!(key, b"t" | b"ref" | b"si") {
                                let quote = if value.contains(&b'"') { b'\'' } else { b'"' };
                                out.push(b' ');
                                out.extend_from_slice(key);
                                out.push(b'=');
                                out.push(quote);
                                out.extend_from_slice(value);
                                out.push(quote);
                            }
                        }
                        out.push(b'>');
                        in_text(new.as_deref().unwrap_or(&formula), &mut out);
                        if text.is_some() {
                            done = close;
                        } else {
                            out.extend_from_slice(b"</");
                            out.extend_from_slice(&written(&tag));
                            out.push(b'>');
                            done = tag.to;
                        }
                    } else if let Some(new) = new {
                        out.extend_from_slice(&part[done..tag.to]);
                        in_text(&new, &mut out);
                        done = close;
                    }
                }
                // The formulas of a rule for a look or for what a cell may hold.
                (b"formula" | b"formula1" | b"formula2", false) if !in_data && !extension => {
                    let Some((raw, close)) = content(part, &tag) else {
                        continue;
                    };
                    let mut formula = Vec::new();
                    unescape(raw, &mut formula);
                    let here = || format!("a rule of the sheet \"{name}\"");
                    // A rule whose first cell went is that of the cell
                    // which is first now.
                    let lifted = if own && lift != (0, 0) {
                        formula = translated(&formula, lift.0, lift.1)?;
                        true
                    } else {
                        false
                    };
                    let (new, _) = self.formula(&formula, own, &here)?;
                    if let Some(new) = new.or(lifted.then_some(formula)) {
                        out.extend_from_slice(&part[done..tag.to]);
                        in_text(&new, &mut out);
                        done = close;
                    }
                }
                // A link on a cell, and the cell of the workbook it leads to.
                (b"hyperlink", false) if !in_data && !extension => {
                    let mut values: Vec<(usize, &[u8], Vec<u8>)> = Vec::new();
                    let mut gone = false;
                    if own && let Some(value) = attribute(tag.attributes, b"ref") {
                        let new = self.list(value, false)?;
                        gone = new.is_empty();
                        values.push((offset(part, value)?, value, new));
                    }
                    if gone {
                        leave_out!();
                        if let Some(held) = holder.as_mut() {
                            held.dropped += 1;
                        }
                        continue;
                    }
                    if let Some(value) = attribute(tag.attributes, b"location") {
                        let mut to = Vec::new();
                        unescape(value, &mut to);
                        let here = || format!("a link of the sheet \"{name}\"");
                        if let (Some(new), _) = self.formula(&to, own, &here)? {
                            let mut shown = Vec::new();
                            escaped(&new, &mut shown);
                            values.push((offset(part, value)?, value, shown));
                        }
                    }
                    values.sort_by_key(|(from, _, _)| *from);
                    for (_, value, new) in &values {
                        set!(value, new);
                    }
                    if let Some(held) = holder.as_mut() {
                        held.kept += 1;
                    }
                }
                // A formula in an extension of another sheet (a rule or a
                // small chart of a newer kind) that names the target; the
                // cells such a thing is for are that sheet's own.
                (b"f", false) if !in_data && !own => {
                    let Some((raw, close)) = content(part, &tag) else {
                        if tag.empty {
                            continue;
                        }
                        return Err(refused("a formula that is not plain text"));
                    };
                    let mut formula = Vec::new();
                    unescape(raw, &mut formula);
                    let here = || format!("a rule of the sheet \"{name}\"");
                    if let (Some(new), _) = self.formula(&formula, false, &here)? {
                        out.extend_from_slice(&part[done..tag.to]);
                        in_text(&new, &mut out);
                        done = close;
                    }
                }
                _ if in_data || !own => {}
                (b"extLst", closing) => {
                    extension = !closing && !tag.empty;
                    newer = false;
                }
                (b"conditionalFormatting", closing) if extension => {
                    newer = !closing && !tag.empty;
                    if !newer {
                        continue;
                    }
                    // A rule all of whose cells go is left out, as the
                    // older rule it may belong to is.
                    let (mut ahead, mut cells, mut end) = (tag.to, None, None);
                    while let Some(next) = next_tag(part, ahead) {
                        ahead = next.to;
                        if next.name == b"conditionalFormatting" {
                            end = next.closing.then_some(next.to);
                            break;
                        }
                        if next.name == b"sqref" && !next.closing {
                            cells = content(part, &next).map(|(value, _)| value);
                        }
                    }
                    let (Some(cells), Some(end)) = (cells, end) else {
                        return Err(refused("rules or small charts of a newer kind"));
                    };
                    if !cells.contains(&b'<') && self.list(cells, false)?.is_empty() {
                        out.extend_from_slice(&part[done..tag.from]);
                        done = end;
                        at = end;
                        newer = false;
                        emptied = true;
                    }
                }
                // Bars of the newer kind: their cells are rewritten, and
                // their ends if those are numbers. A rule all of whose
                // cells go, or one with a formula, keeps the sheet refused.
                (b"sqref", false) if extension && newer => {
                    let value = content(part, &tag).map(|(value, _)| value);
                    let Some(value) = value.filter(|value| !value.contains(&b'<')) else {
                        return Err(refused("rules or small charts of a newer kind"));
                    };
                    self.joined = true;
                    let new = self.list(value, false);
                    self.joined = false;
                    let new = new?;
                    if new.is_empty() {
                        return Err(refused("rules or small charts of a newer kind"));
                    }
                    set!(value, &new);
                }
                (b"f", false)
                    if extension
                        && newer
                        && content(part, &tag).is_some_and(|(value, _)| {
                            std::str::from_utf8(value)
                                .is_ok_and(|text| text.trim().parse::<f64>().is_ok())
                        }) => {}
                (b"sqref" | b"f", false) if extension => {
                    return Err(refused("rules or small charts of a newer kind"));
                }
                (_, false)
                    if extension
                        && (attribute(tag.attributes, b"ref").is_some()
                            || attribute(tag.attributes, b"sqref").is_some()) =>
                {
                    return Err(refused(&format!(
                        "ranges of a kind that is not rewritten ({})",
                        String::from_utf8_lossy(tag.name)
                    )));
                }
                _ if extension => {}
                (b"dimension", false) => {
                    if let Some(value) = attribute(tag.attributes, b"ref") {
                        let new = self.list(value, false)?;
                        set!(value, if new.is_empty() { b"A1" } else { &new[..] });
                    }
                }
                (b"selection" | b"pane", false) => {
                    let mut values: Vec<(usize, &[u8], Vec<u8>)> = Vec::new();
                    for key in [&b"activeCell"[..], b"sqref", b"topLeftCell"] {
                        if let Some(value) = attribute(tag.attributes, key) {
                            let mut new = self.list(value, true)?;
                            if new.is_empty() {
                                new = b"A1".to_vec();
                            }
                            // The first cell below rows that stay in view is
                            // below them.
                            let held = attribute(tag.attributes, b"ySplit")
                                .filter(|_| {
                                    key == b"topLeftCell"
                                        && attribute(tag.attributes, b"state")
                                            .is_some_and(|state| state.starts_with(b"frozen"))
                                })
                                .and_then(|rows| {
                                    std::str::from_utf8(rows).ok()?.parse::<usize>().ok()
                                });
                            if let (Some(held), Some(cell)) = (held, end(&new, 0, new.len()))
                                && let Some((row, _, place)) = cell.row
                                && row <= held
                                && held < ROWS
                            {
                                new = replaced(&new, &[(place.0, place.1, digits(held + 1))]);
                            }
                            values.push((offset(part, value)?, value, new));
                        }
                    }
                    values.sort_by_key(|(from, _, _)| *from);
                    for (_, value, new) in &values {
                        set!(value, new);
                    }
                }
                (
                    b"mergeCells" | b"hyperlinks" | b"dataValidations" | b"ignoredErrors"
                    | b"protectedRanges",
                    false,
                ) if !tag.empty => {
                    out.extend_from_slice(&part[done..tag.from]);
                    let from = out.len();
                    out.extend_from_slice(&part[tag.from..tag.to]);
                    done = tag.to;
                    holder = Some(Holder {
                        from,
                        to: out.len(),
                        kept: 0,
                        dropped: 0,
                    });
                }
                (
                    b"mergeCells" | b"hyperlinks" | b"dataValidations" | b"ignoredErrors"
                    | b"protectedRanges",
                    true,
                ) => {
                    let Some(held) = holder.take() else {
                        continue;
                    };
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.from;
                    if held.dropped == 0 {
                        continue;
                    }
                    if held.kept == 0 {
                        out.truncate(held.from);
                        done = tag.to;
                        continue;
                    }
                    // The number of children the element says it has.
                    let open = out[held.from..held.to].to_vec();
                    let count = next_tag(&open, 0)
                        .and_then(|tag| attribute(tag.attributes, b"count"))
                        .map(|value| offset(&open, value).map(|from| (from, value.len())))
                        .transpose()?;
                    if let Some((from, length)) = count {
                        out.splice(
                            held.from + from..held.from + from + length,
                            digits(held.kept),
                        );
                    }
                }
                (
                    b"mergeCell"
                    | b"dataValidation"
                    | b"ignoredError"
                    | b"protectedRange"
                    | b"conditionalFormatting"
                    | b"autoFilter",
                    false,
                ) => {
                    let key: &[u8] = match tag.name {
                        b"mergeCell" | b"autoFilter" => b"ref",
                        _ => b"sqref",
                    };
                    let Some(value) = attribute(tag.attributes, key) else {
                        continue;
                    };
                    if matches!(tag.name, b"dataValidation" | b"conditionalFormatting") {
                        lift = self.lift(value);
                    }
                    self.joined = matches!(
                        tag.name,
                        b"dataValidation" | b"conditionalFormatting" | b"autoFilter"
                    );
                    let new = self.list(value, false);
                    self.joined = false;
                    let new = new?;
                    // Cells shown as one that are one cell now are no longer merged.
                    let one = tag.name == b"mergeCell"
                        && new
                            .iter()
                            .position(|&b| b == b':')
                            .is_none_or(|colon| new[..colon] == new[colon + 1..]);
                    if new.is_empty() || one {
                        leave_out!();
                        if let Some(held) = holder.as_mut() {
                            held.dropped += 1;
                        }
                    } else {
                        set!(value, &new);
                        if let Some(held) = holder.as_mut() {
                            held.kept += 1;
                        }
                    }
                }
                // The order the rows were last put in: of rows that have
                // other numbers now.
                (b"sortState", false) => leave_out!(),
                (b"rowBreaks", false) => return Err(refused("page breaks between rows")),
                (b"tableParts", false) => return Err(refused("a table")),
                (b"drawing", false) if !self.drawing => {
                    return Err(refused("a chart or a picture"));
                }
                (b"legacyDrawing", false) => return Err(refused("comments on cells")),
                (b"oleObjects" | b"controls", false) => {
                    return Err(refused("an object of another program"));
                }
                (_, false)
                    if attribute(tag.attributes, b"ref").is_some()
                        || attribute(tag.attributes, b"sqref").is_some() =>
                {
                    return Err(refused(&format!(
                        "ranges of a kind that is not rewritten ({})",
                        String::from_utf8_lossy(tag.name)
                    )));
                }
                _ => {}
            }
        }
        out.extend_from_slice(&part[done..]);
        Ok(if emptied { pruned(&out) } else { out })
    }

    /// Whether a formula of another sheet names cells of the target.
    fn touches(&mut self, formula: &[u8]) -> Result<bool, Error> {
        let (broken, first) = (self.broken, self.first_broken.clone());
        let (_, touched) = self.formula(formula, false, &String::new)?;
        self.broken = broken;
        self.first_broken = first;
        Ok(touched)
    }

    /// The part of a chart, `name`, with the cells it shows as they are
    /// afterwards; `None` if it stays as it is. The values the chart kept
    /// of cells that are others now are left out: the spreadsheet program
    /// reads them from the cells.
    pub fn chart(&mut self, part: &[u8], name: &str) -> Result<Option<Vec<u8>>, Error> {
        let mut out = Vec::new();
        let (mut done, mut at) = (0, 0);
        let here = || format!("the chart {name}");
        while let Some(tag) = next_tag(part, at) {
            at = tag.to;
            if tag.closing || tag.empty || !matches!(tag.name, b"f" | b"sqref") {
                continue;
            }
            let Some((raw, close)) = content(part, &tag) else {
                return Err(Error::new(format!(
                    "{} names cells in a way that is not rewritten; nothing was written",
                    here()
                )));
            };
            let mut formula = Vec::new();
            unescape(raw, &mut formula);
            let (Some(new), _) = self.formula(&formula, false, &here)? else {
                continue;
            };
            out.extend_from_slice(&part[done..tag.to]);
            in_text(&new, &mut out);
            done = close;
            // The values kept beside the formula.
            let Some(end) = next_tag(part, close) else {
                continue;
            };
            let cache = next_tag(part, end.to).filter(|next| {
                !next.closing
                    && matches!(next.name, b"numCache" | b"strCache" | b"multiLvlStrCache")
            });
            if let Some(cache) = cache {
                out.extend_from_slice(&part[done..cache.from]);
                done = cache.to;
                at = cache.to;
                if !cache.empty {
                    loop {
                        let Some(next) = next_tag(part, at) else {
                            return Err(Error::new(format!("{} is cut off", here())));
                        };
                        at = next.to;
                        done = next.to;
                        if next.closing && next.name == cache.name {
                            break;
                        }
                    }
                }
            }
        }
        if done == 0 {
            return Ok(None);
        }
        out.extend_from_slice(&part[done..]);
        Ok(Some(out))
    }

    /// The drawing of the target, the part that places charts and pictures
    /// on the sheet, with each at the cells it was at: what lies below new
    /// rows moves down with them, what reaches over them grows, and
    /// likewise for rows taken out. What lay only on rows that went keeps
    /// its height.
    pub fn anchors(&self, part: &[u8]) -> Result<Vec<u8>, Error> {
        // Rows are counted from 0 here.
        let moved = |row: usize| match self.change {
            Change::Delete { at, count } if row + 1 >= at && row + 1 < at + count => at - 1,
            _ => self.change.row(row + 1).map_or(ROWS - 1, |new| new - 1),
        };
        let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
        // The anchor: whether it moves and whether it keeps its size; its
        // corners (the row, where it stands); the corner that is read.
        let mut anchor: Option<(bool, bool)> = None;
        let mut corners: [Option<(usize, usize, usize)>; 2] = [None, None];
        let mut corner = None;
        let mut at = 0;
        while let Some(tag) = next_tag(part, at) {
            at = tag.to;
            match (tag.name, tag.closing) {
                (b"twoCellAnchor", false) => {
                    let edit = attribute(tag.attributes, b"editAs").unwrap_or(b"twoCell");
                    anchor = Some((edit != b"absolute", edit == b"oneCell"));
                    corners = [None, None];
                }
                (b"oneCellAnchor", false) => {
                    anchor = Some((true, true));
                    corners = [None, None];
                }
                (b"twoCellAnchor" | b"oneCellAnchor", true) => {
                    let (Some((true, keeps)), Some((from, a, b))) = (anchor.take(), corners[0])
                    else {
                        continue;
                    };
                    let new_from = moved(from);
                    if new_from != from {
                        edits.push((a, b, digits(new_from)));
                    }
                    if let Some((to, a, b)) = corners[1] {
                        let mut new_to = moved(to);
                        if keeps || (new_to <= new_from && to > from) {
                            new_to = (new_from + to.saturating_sub(from)).min(ROWS - 1);
                        }
                        if new_to != to {
                            edits.push((a, b, digits(new_to)));
                        }
                    }
                }
                (b"from", false) if anchor.is_some() => corner = Some(0),
                (b"to", false) if anchor.is_some() => corner = Some(1),
                (b"from" | b"to", true) => corner = None,
                (b"row", false) => {
                    if let (Some(which), Some((raw, close))) = (corner, content(part, &tag)) {
                        let row = std::str::from_utf8(raw)
                            .ok()
                            .and_then(|text| text.trim().parse::<usize>().ok())
                            .filter(|&row| row < ROWS)
                            .ok_or_else(|| {
                                Error::new(
                                    "the drawing of the sheet has a place that is no row; nothing was written",
                                )
                            })?;
                        corners[which] = Some((row, tag.to, close));
                    }
                }
                // A shape that shows the text of a cell.
                (_, false)
                    if attribute(tag.attributes, b"textlink").is_some_and(|l| !l.is_empty()) =>
                {
                    return Err(Error::new(
                        "the sheet has a shape that shows the text of a cell, which is not rewritten; nothing was written",
                    ));
                }
                _ => {}
            }
        }
        Ok(replaced(part, &edits))
    }

    /// The workbook's part with its named ranges as they are afterwards. A
    /// name a spreadsheet program made for itself (the range of a filter,
    /// the area to print) goes if all its rows went.
    pub fn names(&mut self, part: &[u8]) -> Result<Vec<u8>, Error> {
        let mut out = Vec::with_capacity(part.len() + 64);
        let (mut done, mut at) = (0, 0);
        // Where the list of names begins in `out`, and how many it keeps.
        let mut list: Option<(usize, usize)> = None;
        while let Some(tag) = next_tag(part, at) {
            at = tag.to;
            match (tag.name, tag.closing) {
                (b"definedNames", false) if !tag.empty => {
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.from;
                    list = Some((out.len(), 0));
                }
                (b"definedNames", true) => {
                    if let Some((from, 0)) = list.take() {
                        out.extend_from_slice(&part[done..tag.from]);
                        out.truncate(from);
                        done = tag.to;
                    }
                }
                (b"definedName", false) => {
                    let Some((raw, close)) = content(part, &tag) else {
                        if let Some((_, kept)) = list.as_mut() {
                            *kept += 1;
                        }
                        continue;
                    };
                    let mut formula = Vec::new();
                    unescape(raw, &mut formula);
                    let name = attribute(tag.attributes, b"name").unwrap_or_default();
                    let shown = String::from_utf8_lossy(name).into_owned();
                    let here = || format!("the name {shown}");
                    let (broken, first) = (self.broken, self.first_broken.clone());
                    let (new, _) = self.formula(&formula, false, &here)?;
                    if self.broken > broken && name.starts_with(b"_xlnm.") {
                        (self.broken, self.first_broken) = (broken, first);
                        out.extend_from_slice(&part[done..tag.from]);
                        done = next_tag(part, close).map_or(close, |tag| tag.to);
                        at = done;
                        continue;
                    }
                    if let Some((_, kept)) = list.as_mut() {
                        *kept += 1;
                    }
                    if let Some(new) = new {
                        out.extend_from_slice(&part[done..tag.to]);
                        in_text(&new, &mut out);
                        done = close;
                    }
                }
                _ => {}
            }
        }
        out.extend_from_slice(&part[done..]);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shifted(change: Change, formula: &str, own: bool) -> String {
        let sheets = [
            "Data".to_string(),
            "Other Sheet".to_string(),
            "Last".to_string(),
        ];
        let mut shift = Shift::new(change, "Data", &sheets);
        let (new, _) = shift
            .formula(formula.as_bytes(), own, &String::new)
            .expect("formula");
        String::from_utf8(new.unwrap_or_else(|| formula.as_bytes().to_vec())).expect("text")
    }

    #[test]
    fn references_move_grow_and_shrink_as_in_excel() {
        let insert = Change::Insert { at: 5, count: 2 };
        for (formula, wanted) in [
            ("A4+A5+$B$6", "A4+A7+$B$8"),
            ("SUM(A1:A4)", "SUM(A1:A4)"),
            ("SUM(A1:A5)", "SUM(A1:A7)"),
            ("SUM(A5:B9)", "SUM(A7:B11)"),
            (
                "SUM(A:A)+SUM(3:4)+SUM($5:$5)",
                "SUM(A:A)+SUM(3:4)+SUM($7:$7)",
            ),
            ("LOG10(A10)&\"A10\"&A10", "LOG10(A12)&\"A10\"&A12"),
            (
                "Other!A10+'Other Sheet'!A10+[1]Data!A10",
                "Other!A10+'Other Sheet'!A10+[1]Data!A10",
            ),
            ("Data!A10+'data'!$A$10:B11", "Data!A12+'data'!$A$12:B13"),
            ("IF(A10>1E5,TRUE,A1048576)", "IF(A12>1E5,TRUE,#REF!)"),
            (
                "SUM(A1:A1048576)+Table1[[#This Row],[A10]]",
                "SUM(A1:A1048576)+Table1[[#This Row],[A10]]",
            ),
            ("A9:A6", "A11:A8"),
            ("SUM(A1 : A5)+SUM(A5 :\nB9)", "SUM(A1 : A7)+SUM(A7 :\nB11)"),
            ("SUM(A5:A6 B5:B9)+A5 A6", "SUM(A7:A8 B7:B11)+A7 A8"),
            (
                "tax_10+A10.5+_xlfn.XLOOKUP(A10,B10:B20,C10:C20)",
                "tax_10+A10.5+_xlfn.XLOOKUP(A12,B12:B22,C12:C22)",
            ),
        ] {
            assert_eq!(shifted(insert, formula, true), wanted, "{formula}");
        }
        let delete = Change::Delete { at: 5, count: 2 };
        for (formula, wanted) in [
            ("A4+A7+$B$8", "A4+A5+$B$6"),
            ("A5+A6*2", "#REF!+#REF!*2"),
            ("SUM(A1:A5)", "SUM(A1:A4)"),
            ("SUM(A6:A9)", "SUM(A5:A7)"),
            ("SUM(A5:A6)+SUM(A1:A9)", "SUM(#REF!)+SUM(A1:A7)"),
            ("SUM(5:6)+SUM(4:5)", "SUM(#REF!)+SUM(4:4)"),
            ("SUM(A1 : A5)+SUM(A5 : A6)", "SUM(A1 : A4)+SUM(#REF!)"),
        ] {
            assert_eq!(shifted(delete, formula, true), wanted, "{formula}");
        }
        // From another sheet only what names the sheet.
        assert_eq!(
            shifted(delete, "A7+Data!A7+Data!A5", false),
            "A7+Data!A5+Data!#REF!"
        );
        let sheets = ["Data".to_string(), "Last".to_string()];
        let mut shift = Shift::new(insert, "Data", &sheets);
        assert!(
            shift
                .formula(b"SUM(Data:Last!A9)", false, &String::new)
                .is_err()
        );
        assert!(
            shift
                .formula(b"SUM(Last:Last!A9)", false, &String::new)
                .is_ok()
        );
    }

    #[test]
    fn a_shared_formula_is_that_of_each_cell() {
        assert_eq!(
            translated(b"A1+$B$1+C$1+$D1+SUM(E:E)+Data!A1", 2, 1).expect("formula"),
            b"B3+$B$1+D$1+$D3+SUM(F:F)+Data!B3"
        );
        assert!(translated(b"A1", -1, 0).is_err());
    }
    #[test]
    fn extensions_are_read_on_other_sheets_and_refused_with_ranges_unknown() {
        let sheets = ["Data".to_string(), "Other".to_string()];
        let insert = Change::Insert { at: 5, count: 2 };
        let other = br#"<worksheet><sheetData><row r="10"><c r="A10"><v>1</v></c></row></sheetData><extLst><ext><x14:conditionalFormattings><x14:conditionalFormatting><x14:cfRule type="expression"><xm:f>Data!$A$10&gt;A10</xm:f></x14:cfRule><xm:sqref>A10:A12</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst></worksheet>"#;
        let mut shift = Shift::new(insert, "Data", &sheets);
        let new = shift.sheet(other, "Other", false).expect("sheet");
        let new = String::from_utf8(new).expect("text");
        assert!(
            new.contains("<xm:f>Data!$A$12&gt;A10</xm:f>") && new.contains("<xm:sqref>A10:A12<"),
            "{new}"
        );
        // On the sheet itself, an element of an extension with a range of
        // its own is not known.
        let own = br#"<worksheet><sheetData/><extLst><ext><x:thing ref="A10"/></ext></extLst></worksheet>"#;
        let mut shift = Shift::new(insert, "Data", &sheets);
        let refused = shift.sheet(own, "Data", true).expect_err("refused");
        assert!(refused.message().contains("x:thing") || refused.message().contains("thing"));
        let plain = br#"<worksheet><sheetData/><extLst><ext><x:thing uri="A10"/></ext></extLst></worksheet>"#;
        assert_eq!(shift.sheet(plain, "Data", true).expect("sheet"), plain);
    }
}
