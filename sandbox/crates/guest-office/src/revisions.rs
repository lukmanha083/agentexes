//! Accepting or rejecting the tracked changes of a part of a Word document.

use crate::Error;
use crate::docx::{Edit, Paragraph, apply, paragraphs, properties};
use crate::xml::next_tag;

/// What was done to the tracked changes of a part.
#[derive(Default, Clone, Copy)]
pub struct Resolved {
    /// Changes of text, paragraphs and rows that were accepted or rejected.
    pub changes: usize,
    /// Changes of formatting that were left as they are.
    pub left: usize,
}

/// The elements that hold what properties were before a change.
const FORMER: [&[u8]; 9] = [
    b"rPrChange",
    b"pPrChange",
    b"sectPrChange",
    b"tblPrChange",
    b"tblPrExChange",
    b"tcPrChange",
    b"trPrChange",
    b"tblGridChange",
    b"numberingChange",
];

/// The marks of where a moved text or a change around other elements
/// begins and ends.
fn is_range_mark(name: &[u8]) -> bool {
    let rest = name
        .strip_suffix(b"RangeStart")
        .or_else(|| name.strip_suffix(b"RangeEnd"));
    matches!(
        rest,
        Some(
            b"moveFrom"
                | b"moveTo"
                | b"customXmlIns"
                | b"customXmlDel"
                | b"customXmlMoveFrom"
                | b"customXmlMoveTo"
        )
    )
}

/// The text within paragraphs: what was inserted is unwrapped or taken
/// out, what was deleted is taken out or made text again. The marks on
/// the ends of paragraphs and on rows that mean "take this out" are left
/// for `merged`.
fn inline(part: &[u8], accept: bool, done_to: &mut Resolved) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(part.len());
    // The elements that are open, each with whether its tags were left out.
    let mut open: Vec<(&[u8], bool)> = Vec::new();
    // The depth at which an element began that is left out whole.
    let mut skip: Option<usize> = None;
    let (mut at, mut done) = (0, 0);
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        if tag.closing {
            let unwrapped = open.pop().is_some_and(|(_, unwrapped)| unwrapped);
            if skip.is_some_and(|depth| open.len() == depth) {
                skip = None;
                done = tag.to;
            } else if skip.is_none() {
                if unwrapped {
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.to;
                } else if !accept && matches!(tag.name, b"delText" | b"delInstrText") {
                    out.extend_from_slice(&part[done..tag.from]);
                    out.extend_from_slice(if tag.name == b"delText" {
                        b"</w:t>"
                    } else {
                        b"</w:instrText>"
                    });
                    done = tag.to;
                }
            }
            continue;
        }
        if skip.is_some() {
            if !tag.empty {
                open.push((tag.name, false));
            }
            continue;
        }
        let mut unwrapped = false;
        // Leaves the tag out; an element with content, with all of it.
        let mut leave_out = |out: &mut Vec<u8>, done: &mut usize, whole: bool| {
            out.extend_from_slice(&part[*done..tag.from]);
            *done = tag.to;
            if whole && !tag.empty {
                skip = Some(open.len());
            }
        };
        match tag.name {
            b"ins" | b"del" | b"moveFrom" | b"moveTo" if !tag.empty => {
                done_to.changes += 1;
                let stays = matches!(tag.name, b"ins" | b"moveTo") == accept;
                leave_out(&mut out, &mut done, !stays);
                unwrapped = stays;
            }
            b"ins" | b"del" => {
                let parent = open.last().map(|(name, _)| *name);
                let above = open.len().checked_sub(2).map(|i| open[i].0);
                let of_end = parent == Some(b"rPr") && above == Some(b"pPr");
                let of_row = parent == Some(b"trPr");
                if of_end || of_row {
                    done_to.changes += 1;
                }
                // "This end of a paragraph, or this row, was inserted", accepted,
                // is a mark less; rejected, it is for `merged` to take out.
                let stays = (tag.name == b"ins") == accept;
                if stays || !(of_end || of_row) {
                    leave_out(&mut out, &mut done, false);
                }
            }
            b"cellIns" | b"cellDel" | b"cellMerge" => {
                return Err(Error::new(
                    "the document has cells of a table inserted, deleted or merged as tracked changes, which this program cannot resolve; nothing was written",
                ));
            }
            name if is_range_mark(name) => leave_out(&mut out, &mut done, true),
            name if FORMER.contains(&name) => {
                if accept {
                    done_to.changes += 1;
                    leave_out(&mut out, &mut done, true);
                } else {
                    done_to.left += 1;
                }
            }
            b"delText" | b"delInstrText" if !accept => {
                let text = &part[tag.from..tag.to];
                let name = if tag.name == b"delText" {
                    &b"delText"[..]
                } else {
                    b"delInstrText"
                };
                let new = if tag.name == b"delText" {
                    &b"t"[..]
                } else {
                    b"instrText"
                };
                if let Some(i) = text.windows(name.len()).position(|w| w == name) {
                    out.extend_from_slice(&part[done..tag.from + i]);
                    out.extend_from_slice(new);
                    done = tag.from + i + name.len();
                }
            }
            _ => {}
        }
        if !tag.empty {
            open.push((tag.name, unwrapped));
        }
    }
    out.extend_from_slice(&part[done..]);
    Ok(out)
}

/// Where a mark of a change (`<w:ins …/>`, `<w:del …/>`) is in `part`
/// between `from` and `to`.
fn mark_in(part: &[u8], from: usize, to: usize) -> Option<(usize, usize)> {
    let mut at = from;
    while let Some(tag) = next_tag(part, at).filter(|tag| tag.to <= to) {
        at = tag.to;
        if tag.empty && matches!(tag.name, b"ins" | b"del") {
            return Some((tag.from, tag.to));
        }
    }
    None
}

/// Takes out what the marks `inline` left say to take out: a row, and the
/// end of a paragraph, which joins the paragraph to the next.
fn merged(part: &[u8]) -> Vec<u8> {
    // Rows, and tables all of whose rows go.
    struct Table {
        from: usize,
        rows: usize,
        gone: Vec<(usize, usize)>,
    }
    let mut removed: Vec<(usize, usize)> = Vec::new();
    let mut tables: Vec<Table> = Vec::new();
    let mut rows: Vec<(usize, bool)> = Vec::new();
    let (mut at, mut in_properties) = (0, false);
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        match (tag.name, tag.closing, tag.empty) {
            (b"tbl", false, false) => tables.push(Table {
                from: tag.from,
                rows: 0,
                gone: Vec::new(),
            }),
            (b"tbl", true, _) => {
                if let Some(mut table) = tables.pop() {
                    if table.rows > 0 && table.gone.len() == table.rows {
                        removed.push((table.from, tag.to));
                    } else {
                        removed.append(&mut table.gone);
                    }
                }
            }
            (b"tr", false, false) => {
                if let Some(table) = tables.last_mut() {
                    table.rows += 1;
                }
                rows.push((tag.from, false));
            }
            (b"tr", true, _) => {
                if let (Some((from, true)), Some(table)) = (rows.pop(), tables.last_mut()) {
                    table.gone.push((from, tag.to));
                }
            }
            (b"trPr", closing, false) => in_properties = !closing,
            (b"ins" | b"del", false, true) if in_properties => {
                if let Some(row) = rows.last_mut() {
                    row.1 = true;
                }
            }
            _ => {}
        }
    }
    let within = |from: usize, to: usize, all: &[(usize, usize)]| {
        all.iter()
            .any(|&(a, b)| a <= from && to <= b && (a, b) != (from, to))
    };
    let all = removed.clone();
    removed.retain(|&(from, to)| !within(from, to, &all));
    let mut edits: Vec<Edit> = removed
        .iter()
        .map(|&(from, to)| (from, to, Vec::new()))
        .collect();

    let (all, _) = paragraphs(part);
    let kept: Vec<&Paragraph> = all
        .iter()
        .filter(|p| p.to > p.from && !removed.iter().any(|&(a, b)| a <= p.from && p.to <= b))
        .collect();
    let mark = |p: &Paragraph| properties(part, p).and_then(|(from, to)| mark_in(part, from, to));
    let content_from = |p: &Paragraph| properties(part, p).map_or(p.open_to, |(_, to)| to);
    let content_to = |p: &Paragraph| {
        part[..p.to]
            .iter()
            .rposition(|&b| b == b'<')
            .unwrap_or(p.to)
            .max(content_from(p))
    };
    // The paragraph that follows with nothing between.
    let next = |i: usize| {
        let after = kept[i].to;
        let j = (i + 1..kept.len()).find(|&j| kept[j].from >= after)?;
        part[after..kept[j].from]
            .iter()
            .all(u8::is_ascii_whitespace)
            .then_some(j)
    };
    let mut i = 0;
    while i < kept.len() {
        let Some(marked) = mark(kept[i]) else {
            i += 1;
            continue;
        };
        // The end of a section stays where it is.
        let joins = |i: usize| next(i).filter(|&j| !kept[i].section && !kept[j].section);
        let Some(mut target) = joins(i) else {
            // No paragraph to join: the mark alone goes.
            edits.push((marked.0, marked.1, Vec::new()));
            i += 1;
            continue;
        };
        // The paragraphs become one, which is what the first was: Word
        // keeps the properties of the paragraph whose end went.
        edits.push((marked.0, marked.1, Vec::new()));
        let mut from = i;
        loop {
            let open = &part[kept[target].from..kept[target].open_to];
            if open.ends_with(b"/>") {
                // A paragraph without content: it goes whole.
                edits.push((kept[from].to, kept[target].to, Vec::new()));
                from = target;
                break;
            }
            edits.push((
                content_to(kept[from]),
                content_from(kept[target]),
                Vec::new(),
            ));
            from = target;
            match (mark(kept[from]), joins(from)) {
                (Some(_), Some(further)) => target = further,
                _ => break,
            }
        }
        i = from + 1;
    }
    if edits.is_empty() {
        return part.to_vec();
    }
    apply(part, edits)
}

/// The part with its tracked changes accepted, or rejected: text that was
/// inserted, deleted or moved, paragraphs and rows of tables that were
/// added or taken out. A change of formatting is accepted with the rest;
/// rejecting leaves it as it is, and counts it.
pub fn resolve(part: &[u8], accept: bool) -> Result<(Vec<u8>, Resolved), Error> {
    let mut done = Resolved::default();
    let first = inline(part, accept, &mut done)?;
    if done.changes == 0 {
        return Ok((first, done));
    }
    Ok((merged(&first), done))
}
