//! Sorting the rows of a sheet by the values of columns.

use std::cmp::Ordering;

use crate::Error;
use crate::xml::{attribute, attributes, next_tag, unescape};

/// A column to sort by.
#[derive(Clone, Copy)]
pub struct By {
    /// The column, from 0.
    pub column: usize,
    /// Whether the largest value comes first.
    pub descending: bool,
}

/// The texts cells name by number (`xl/sharedStrings.xml`): where each is.
pub struct Strings<'a> {
    xml: &'a [u8],
    items: Vec<(usize, usize)>,
}

impl<'a> Strings<'a> {
    /// Reads where the texts of `xml` are.
    pub fn read(xml: &'a [u8]) -> Self {
        let mut items = Vec::new();
        let (mut at, mut from) = (0, 0);
        while let Some(tag) = next_tag(xml, at) {
            at = tag.to;
            if tag.name == b"si" {
                if tag.empty {
                    items.push((tag.to, tag.to));
                } else if tag.closing {
                    items.push((from, tag.from));
                } else {
                    from = tag.to;
                }
            }
        }
        Strings { xml, items }
    }

    /// The text with the number `index`.
    pub fn text(&self, index: usize) -> Option<String> {
        let &(from, to) = self.items.get(index)?;
        Some(text_in(&self.xml[from..to]))
    }
}

/// The text of the elements `t` in `xml`, without how it is read aloud.
fn text_in(xml: &[u8]) -> String {
    let mut out = Vec::new();
    let (mut at, mut phonetic) = (0, false);
    while let Some(tag) = next_tag(xml, at) {
        at = tag.to;
        if tag.name == b"rPh" {
            phonetic = !tag.closing && !tag.empty;
        } else if tag.name == b"t" && !tag.closing && !tag.empty && !phonetic {
            let end = xml[at..]
                .iter()
                .position(|&b| b == b'<')
                .map_or(xml.len(), |i| at + i);
            unescape(&xml[at..end], &mut out);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a cell holds, as a sort sees it. Numbers come before texts, texts
/// before TRUE and FALSE, and a cell without a value is last in either
/// direction, as a spreadsheet program has it.
#[derive(Clone, PartialEq, Debug)]
enum Key {
    Number(f64),
    Text(String),
    Truth(bool),
    Empty,
}

fn compare(a: &Key, b: &Key, descending: bool) -> Ordering {
    let rank = |key: &Key| match key {
        Key::Number(_) => 0,
        Key::Text(_) => 1,
        Key::Truth(_) => 2,
        Key::Empty => 3,
    };
    let order = match (a, b) {
        (Key::Empty, Key::Empty) => return Ordering::Equal,
        (Key::Empty, _) => return Ordering::Greater,
        (_, Key::Empty) => return Ordering::Less,
        (Key::Number(a), Key::Number(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
        (Key::Text(a), Key::Text(b)) => a.cmp(b),
        (Key::Truth(a), Key::Truth(b)) => a.cmp(b),
        _ => rank(a).cmp(&rank(b)),
    };
    if descending { order.reverse() } else { order }
}

/// A row of the sheet: its tags, its number from 1, and what it has in the
/// columns to sort by.
struct Row {
    from: usize,
    open_to: usize,
    inner_to: usize,
    to: usize,
    number: usize,
    keys: Vec<Key>,
}

/// A cell that is open: its place among the columns to sort by, its type,
/// and where its content begins.
type Open<'a> = (Option<usize>, Option<&'a [u8]>, usize);

/// The column a reference names (`AB7`), from 0.
fn column_of(reference: &[u8]) -> Option<usize> {
    let letters = reference
        .iter()
        .take_while(|b| b.is_ascii_alphabetic())
        .count();
    (1..=3).contains(&letters).then(|| {
        reference[..letters].iter().fold(0usize, |n, b| {
            n * 26 + usize::from(b.to_ascii_uppercase() - b'A') + 1
        }) - 1
    })
}

/// What the cell with the content `inner` and the type `kind` holds.
fn key(inner: &[u8], kind: Option<&[u8]>, strings: Option<&Strings>) -> Key {
    let mut value = Vec::new();
    let mut at = 0;
    while let Some(tag) = next_tag(inner, at) {
        at = tag.to;
        if tag.name == b"v" && !tag.closing && !tag.empty {
            let end = inner[at..]
                .iter()
                .position(|&b| b == b'<')
                .map_or(inner.len(), |i| at + i);
            unescape(&inner[at..end], &mut value);
            break;
        }
    }
    let value = String::from_utf8_lossy(&value).into_owned();
    let text = |text: String| {
        if text.is_empty() {
            Key::Empty
        } else {
            Key::Text(text.to_lowercase())
        }
    };
    match kind {
        Some(b"s") => text(
            value
                .trim()
                .parse()
                .ok()
                .and_then(|index: usize| strings?.text(index))
                .unwrap_or_default(),
        ),
        Some(b"inlineStr") => text(text_in(inner)),
        Some(b"b") => Key::Truth(value.trim() == "1"),
        Some(b"str" | b"e") => text(value),
        _ => match value.trim().parse::<f64>() {
            Ok(number) if number.is_finite() => Key::Number(number),
            _ => text(value),
        },
    }
}

/// The sheet `part` with its rows in the order of the columns `by`, the
/// first of them first; with `header`, the first row stays where it is.
/// Also how many rows were put in order. The cells move with what they
/// hold and how they look; the heights of rows stay with their places.
///
/// A sheet is refused if moving its cells would make it wrong: one with a
/// formula, merged cells, links or comments on cells.
pub fn sorted(
    part: &[u8],
    strings: Option<&Strings>,
    by: &[By],
    header: bool,
) -> Result<(Vec<u8>, usize), Error> {
    let mut rows: Vec<Row> = Vec::new();
    let mut at = 0;
    let mut next_col = 0;
    // The cell that is open, if it is in a column to sort by.
    let mut cell: Option<Open> = None;
    let stays = |what: &str| {
        Error::new(format!(
            "the sheet has {what}, which sorting its rows would make wrong; nothing was written"
        ))
    };
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        match tag.name {
            b"row" if !tag.closing => {
                let number = attribute(tag.attributes, b"r")
                    .and_then(|r| std::str::from_utf8(r).ok()?.parse().ok())
                    .unwrap_or_else(|| rows.last().map_or(1, |row| row.number + 1));
                rows.push(Row {
                    from: tag.from,
                    open_to: tag.to,
                    inner_to: tag.to,
                    to: tag.to,
                    number,
                    keys: vec![Key::Empty; by.len()],
                });
                next_col = 0;
            }
            b"row" => {
                if let Some(row) = rows.last_mut() {
                    row.inner_to = tag.from;
                    row.to = tag.to;
                }
            }
            b"c" if !tag.closing => {
                let col = attribute(tag.attributes, b"r")
                    .and_then(column_of)
                    .unwrap_or(next_col);
                next_col = col + 1;
                if !tag.empty {
                    let place = by.iter().position(|by| by.column == col);
                    cell = Some((place, attribute(tag.attributes, b"t"), tag.to));
                }
            }
            b"c" => {
                if let (Some((Some(place), kind, from)), Some(row)) = (cell.take(), rows.last_mut())
                {
                    row.keys[place] = key(&part[from..tag.from], kind, strings);
                }
            }
            b"f" if cell.is_some() => return Err(stays("formulas")),
            b"mergeCell" => return Err(stays("merged cells")),
            b"hyperlink" => return Err(stays("links on cells")),
            b"legacyDrawing" => return Err(stays("comments on cells")),
            _ => {}
        }
    }
    let skip = usize::from(header).min(rows.len());
    let mut order: Vec<usize> = (skip..rows.len()).collect();
    order.sort_by(|&a, &b| {
        by.iter()
            .enumerate()
            .map(|(i, by)| compare(&rows[a].keys[i], &rows[b].keys[i], by.descending))
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    });

    let mut out = Vec::with_capacity(part.len() + part.len() / 16);
    let mut done = 0;
    for (slot, &source) in rows[skip..].iter().zip(&order) {
        out.extend_from_slice(&part[done..slot.from]);
        done = slot.to;
        let source = &rows[source];
        if source.from == slot.from {
            out.extend_from_slice(&part[slot.from..slot.to]);
            continue;
        }
        // The row of this place, with the cells of the other.
        let open = &part[slot.from..slot.open_to];
        let open = open
            .strip_suffix(b"/>")
            .or_else(|| open.strip_suffix(b">"))
            .unwrap_or(open);
        match open.windows(8).position(|w| w == b" spans=\"") {
            // The columns the row had cells in: those of the other row now.
            Some(spans) => {
                let end = open[spans + 8..]
                    .iter()
                    .position(|&b| b == b'"')
                    .map_or(open.len(), |i| spans + 9 + i);
                out.extend_from_slice(&open[..spans]);
                out.extend_from_slice(&open[end..]);
            }
            None => out.extend_from_slice(open),
        }
        let inner = &part[source.open_to..source.inner_to];
        if inner.is_empty() {
            out.extend_from_slice(b"/>");
            continue;
        }
        out.push(b'>');
        let (mut at, mut copied) = (0, 0);
        while let Some(tag) = next_tag(inner, at) {
            at = tag.to;
            if tag.name != b"c" || tag.closing {
                continue;
            }
            let Some((_, r)) = attributes(tag.attributes).find(|(key, _)| *key == b"r") else {
                continue;
            };
            // The value stands in `inner`, whatever quotes it.
            let from = r.as_ptr() as usize - inner.as_ptr() as usize;
            let letters = r.iter().take_while(|b| b.is_ascii_alphabetic()).count();
            let digits = r[letters..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            out.extend_from_slice(&inner[copied..from + letters]);
            out.extend_from_slice(slot.number.to_string().as_bytes());
            copied = from + letters + digits;
        }
        out.extend_from_slice(&inner[copied..]);
        // The tag that closes a row, as this sheet writes it.
        if source.to > source.inner_to {
            out.extend_from_slice(&part[source.inner_to..source.to]);
        } else {
            out.extend_from_slice(b"</row>");
        }
    }
    out.extend_from_slice(&part[done..]);
    Ok((out, order.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_in_single_quotes_gets_the_row_of_its_place() {
        let part = br#"<worksheet><sheetData><row r='1'><c r = 'A1'><v>2</v></c><c t="n" r='B1'><v>7</v></c></row><row r="2"><c r="A2"><v>1</v></c></row></sheetData></worksheet>"#;
        let by = [By {
            column: 0,
            descending: false,
        }];
        let (out, rows) = sorted(part, None, &by, false).expect("sorted");
        assert_eq!(rows, 2);
        assert_eq!(
            String::from_utf8(out).expect("text"),
            r#"<worksheet><sheetData><row r='1'><c r="A1"><v>1</v></c></row><row r="2"><c r = 'A2'><v>2</v></c><c t="n" r='B2'><v>7</v></c></row></sheetData></worksheet>"#
        );
    }
}
