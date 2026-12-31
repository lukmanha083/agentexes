//! The paragraphs of a part of a Word document, as the raw XML has them,
//! and changing their text in place: what `docxfill` and `docxedit` share.
//!
//! Word often stores a word in several pieces, because a part of it was
//! typed later, checked for spelling or formatted. The pieces of a
//! paragraph are therefore read as one text, and a change to that text is
//! carried back to the pieces it touches; everything between the pieces
//! (formatting, bookmarks, fields) stays as it is.

use crate::Error;
use crate::xml::{children_at, element_at, next_tag};

/// A piece of text of a paragraph: where its content is in the part, and
/// where the tag before it is, so that the tag can be changed.
pub struct Piece {
    /// The opening tag (`<w:t>`): from, to.
    pub tag: (usize, usize),
    /// Where the content begins.
    pub from: usize,
    /// Where the content ends.
    pub to: usize,
    /// The run it is in, among those of its paragraph.
    pub run: Option<usize>,
}

/// A run of a paragraph (`<w:r>`): text of one formatting.
pub struct Run {
    /// Where its opening tag begins.
    pub from: usize,
    /// Where its opening tag ends.
    pub open_to: usize,
    /// Where its closing tag ends; 0 if the part ends before.
    pub to: usize,
    /// Whether it is in a tracked change.
    pub revised: bool,
}

/// A paragraph of a part.
#[derive(Default)]
pub struct Paragraph {
    /// Where its opening tag begins.
    pub from: usize,
    /// Where its opening tag ends.
    pub open_to: usize,
    /// Where its closing tag ends.
    pub to: usize,
    /// Its texts, in order; not those of a text box inside it.
    pub pieces: Vec<Piece>,
    /// Its runs, in order.
    pub runs: Vec<Run>,
    /// The table cell it is in, as a number that cells of the part share
    /// with no other cell.
    pub cell: Option<usize>,
    /// Whether it carries the end of a section, and so must stay.
    pub section: bool,
}

impl Paragraph {
    /// Whether it is written without content (`<w:p/>`): nothing can be put
    /// into it where it stands.
    pub fn bare(&self) -> bool {
        self.to == self.open_to
    }
}

/// A change to a part: from, to, and what is there afterwards.
pub type Edit = (usize, usize, Vec<u8>);

/// The paragraphs of `part` in the order they begin, and for every table
/// cell how many paragraphs it has.
pub fn paragraphs(part: &[u8]) -> (Vec<Paragraph>, Vec<usize>) {
    let mut all: Vec<Paragraph> = Vec::new();
    let mut cells: Vec<usize> = Vec::new();
    // The paragraphs and cells that are open: more than one of each when a
    // paragraph holds a text box, or a cell a table.
    let mut open: Vec<usize> = Vec::new();
    let mut open_cells: Vec<usize> = Vec::new();
    let mut text: Option<(usize, usize)> = None;
    // The runs that are open, each as its paragraph and its place there,
    // and how many tracked changes are.
    let mut open_runs: Vec<(usize, usize)> = Vec::new();
    let mut revised = 0usize;
    let mut at = 0;
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        match (tag.name, tag.closing, tag.empty) {
            (b"p", false, empty) => {
                let cell = open_cells.last().copied().filter(|_| open.is_empty());
                if let Some(cell) = cell {
                    cells[cell] += 1;
                }
                if !empty {
                    open.push(all.len());
                }
                all.push(Paragraph {
                    from: tag.from,
                    open_to: tag.to,
                    to: if empty { tag.to } else { 0 },
                    cell,
                    ..Paragraph::default()
                });
            }
            (b"p", true, _) => {
                if let Some(index) = open.pop() {
                    all[index].to = tag.to;
                }
            }
            (b"tc", false, false) if open.is_empty() => {
                open_cells.push(cells.len());
                cells.push(0);
            }
            (b"tc", true, _) if open.is_empty() => {
                open_cells.pop();
            }
            (b"sectPr", false, _) => {
                if let Some(&index) = open.last() {
                    all[index].section = true;
                }
            }
            (b"r", false, false)
                if part[tag.from..].starts_with(b"<w:r>")
                    || part[tag.from..].starts_with(b"<w:r ") =>
            {
                if let Some(&index) = open.last() {
                    open_runs.push((index, all[index].runs.len()));
                    all[index].runs.push(Run {
                        from: tag.from,
                        open_to: tag.to,
                        to: 0,
                        revised: revised > 0,
                    });
                }
            }
            (b"r", true, _) if &part[tag.from..tag.to] == b"</w:r>" => {
                if let Some((index, run)) = open_runs.pop() {
                    all[index].runs[run].to = tag.to;
                }
            }
            (b"ins" | b"del" | b"moveFrom" | b"moveTo", false, false) => revised += 1,
            (b"ins" | b"del" | b"moveFrom" | b"moveTo", true, _) => {
                revised = revised.saturating_sub(1);
            }
            (b"t", false, false) => text = Some((tag.from, tag.to)),
            (b"t", true, _) => {
                if let (Some(tag_at), Some(&index)) = (text.take(), open.last()) {
                    let run = open_runs
                        .last()
                        .filter(|(paragraph, _)| *paragraph == index)
                        .map(|&(_, run)| run);
                    all[index].pieces.push(Piece {
                        tag: tag_at,
                        from: tag_at.1,
                        to: tag.from,
                        run,
                    });
                }
            }
            _ => {}
        }
    }
    // A part cut off in a paragraph: what was not closed is no paragraph.
    all.retain(|p| p.to > p.from);
    (all, cells)
}

/// The texts of `pieces` as one, as they are in the part (with `&amp;` for
/// `&`), and for each piece where it begins in that text.
pub fn joined(part: &[u8], pieces: &[Piece]) -> (Vec<u8>, Vec<usize>) {
    let mut text = Vec::new();
    let mut starts = Vec::with_capacity(pieces.len());
    for piece in pieces {
        starts.push(text.len());
        text.extend_from_slice(&part[piece.from..piece.to]);
    }
    (text, starts)
}

/// `value` as the content of a text element named `tag` (`w:t`): escaped,
/// and with a line break element for every line break.
pub fn written(value: &str, tag: &[u8], out: &mut Vec<u8>) {
    let prefix = tag
        .iter()
        .rposition(|&b| b == b':')
        .map_or(&b""[..], |at| &tag[..=at]);
    for c in value.chars() {
        match c {
            '&' => out.extend_from_slice(b"&amp;"),
            '<' => out.extend_from_slice(b"&lt;"),
            '>' => out.extend_from_slice(b"&gt;"),
            '\n' if prefix == b"w:" => {
                out.extend_from_slice(b"</w:t><w:br/><w:t xml:space=\"preserve\">");
            }
            '\r' => {}
            // What XML cannot hold.
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' => {}
            c => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
}

/// Replaces stretches of the joined `text` of `pieces`: `found` names them
/// in order, each with what takes its place. The value goes where the
/// stretch begins, with the formatting there; the changes go to `edits`.
pub fn substitute(
    part: &[u8],
    pieces: &[Piece],
    text: &[u8],
    starts: &[usize],
    found: &[(usize, usize, &str)],
    edits: &mut Vec<Edit>,
) {
    // Each piece that is touched is written anew: what of it is in no
    // stretch, and the value where a stretch begins in it.
    for (i, piece) in pieces.iter().enumerate() {
        let (start, end) = (starts[i], starts[i] + piece.to - piece.from);
        // A stretch of no length, as for text put into an empty paragraph,
        // touches the piece it is at the beginning of.
        let touches =
            |f: &&(usize, usize, &str)| (f.0 < end && f.1 > start) || (f.0 == f.1 && f.0 == start);
        if !found.iter().any(|f| touches(&f)) {
            continue;
        }
        let tag = &part[piece.tag.0..piece.tag.1];
        let name_end = tag
            .iter()
            .position(|&b| b <= b' ' || b == b'>')
            .unwrap_or(tag.len());
        let name = &tag[1..name_end];
        let mut content = Vec::new();
        let mut at = start;
        for &(from, to, value) in found.iter().filter(touches) {
            if from > at {
                content.extend_from_slice(&text[at..from]);
            }
            if from >= start {
                written(value, name, &mut content);
            }
            at = at.max(to.min(end));
        }
        content.extend_from_slice(&text[at.max(start)..end]);
        // Spaces at the ends of a text count only if the tag says so.
        let mut whole = Vec::with_capacity(tag.len() + content.len() + 24);
        if tag.windows(9).any(|w| w == b"xml:space") {
            whole.extend_from_slice(tag);
        } else {
            whole.extend_from_slice(&tag[..tag.len() - 1]);
            whole.extend_from_slice(b" xml:space=\"preserve\">");
        }
        whole.extend_from_slice(&content);
        edits.push((piece.tag.0, piece.to, whole));
    }
}

/// `part` with `edits` made. Of two changes to the same place the one that
/// begins first counts, and one inside another is left out.
pub fn apply(part: &[u8], mut edits: Vec<Edit>) -> Vec<u8> {
    // What is put in at a place comes before what replaces from there on.
    edits.sort_by_key(|e| (e.0, e.1 != e.0, std::cmp::Reverse(e.1)));
    let mut out = Vec::with_capacity(part.len() + 1024);
    let mut at = 0;
    for (from, to, content) in edits {
        if from < at {
            continue;
        }
        out.extend_from_slice(&part[at..from]);
        out.extend_from_slice(&content);
        at = to;
    }
    out.extend_from_slice(&part[at..]);
    out
}

/// Whether the member `name` is a part with text of a document.
pub fn has_text(name: &[u8]) -> bool {
    let name = String::from_utf8_lossy(name);
    let Some(file) = name.strip_prefix("word/").filter(|f| !f.contains('/')) else {
        return false;
    };
    file.ends_with(".xml")
        && ["document", "header", "footer", "footnotes", "endnotes"]
            .iter()
            .any(|part| file.starts_with(part))
}

/// What is done with a stretch of the text of a paragraph.
#[derive(Clone, Copy)]
pub enum Act<'a> {
    /// Another text takes its place.
    Replace(&'a str),
    /// It gets a property of type, given as its element (`<w:b/>`).
    Format(&'a str),
    /// The comment with this number is on it.
    Comment(u32),
}

/// Who makes tracked changes, and their numbers.
pub struct Tracker {
    /// The author, as Word shows it.
    pub author: String,
    /// The day and time, as `2026-12-17T00:00:00Z`.
    pub date: String,
    /// The last number given to a change or a comment.
    pub next: u32,
}

impl Tracker {
    /// The attributes of a change, with a number no other has.
    pub fn attributes(&mut self) -> String {
        self.next += 1;
        let mut author = Vec::new();
        written(&self.author.replace('"', "'"), b"", &mut author);
        format!(
            " w:id=\"{}\" w:author=\"{}\" w:date=\"{}\"",
            self.next,
            String::from_utf8_lossy(&author),
            self.date
        )
    }

    /// The mark `name` (`ins`, `del`) for properties.
    pub fn mark(&mut self, name: &str) -> String {
        format!("<w:{name}{}/>", self.attributes())
    }
}

/// The properties of the paragraph (`<w:pPr>`), if it has some: from, to.
pub fn properties(part: &[u8], paragraph: &Paragraph) -> Option<(usize, usize)> {
    let tag = next_tag(part, paragraph.open_to).filter(|_| !paragraph.bare())?;
    let between = &part[paragraph.open_to..tag.from];
    if !between.iter().all(u8::is_ascii_whitespace) || tag.name != b"pPr" || tag.closing {
        return None;
    }
    let found = element_at(part, tag.from)?;
    Some((found.open.0, found.close.1))
}

/// The properties of a paragraph with `mark` for its end; `properties` is
/// what it has.
pub fn with_mark(properties: Option<&[u8]>, mark: &str) -> Vec<u8> {
    let whole = || format!("<w:rPr>{mark}</w:rPr>").into_bytes();
    let Some((had, found)) = properties.and_then(|p| Some((p, element_at(p, 0)?))) else {
        return [b"<w:pPr>".to_vec(), whole(), b"</w:pPr>".to_vec()].concat();
    };
    if found.close.0 == found.close.1 {
        return [b"<w:pPr>".to_vec(), whole(), b"</w:pPr>".to_vec()].concat();
    }
    let all = children_at(had, 0);
    let (at, to, text) = match all.iter().find(|(name, _)| *name == b"rPr") {
        Some(&(_, (from, to))) => match next_tag(had, from) {
            Some(tag) if tag.empty => (from, to, whole()),
            Some(tag) => (tag.to, tag.to, mark.as_bytes().to_vec()),
            None => (from, from, Vec::new()),
        },
        None => {
            // Before what must be last.
            let at = all
                .iter()
                .find(|(name, _)| *name == b"sectPr" || *name == b"pPrChange")
                .map_or(found.close.0, |&(_, (from, _))| from);
            (at, at, whole())
        }
    };
    [&had[..at], &text, &had[to..]].concat()
}

/// The properties of a paragraph with the style whose id is `id`.
pub fn with_style(properties: Option<&[u8]>, id: &str) -> Vec<u8> {
    let style = format!("<w:pStyle w:val=\"{id}\"/>").into_bytes();
    let Some((had, found)) = properties.and_then(|p| Some((p, element_at(p, 0)?))) else {
        return [b"<w:pPr>".to_vec(), style, b"</w:pPr>".to_vec()].concat();
    };
    if found.close.0 == found.close.1 {
        return [b"<w:pPr>".to_vec(), style, b"</w:pPr>".to_vec()].concat();
    }
    let all = children_at(had, 0);
    let (from, to) = all
        .iter()
        .find(|(name, _)| *name == b"pStyle")
        .map_or((found.open.1, found.open.1), |&(_, place)| place);
    [&had[..from], &style, &had[to..]].concat()
}

/// Whether `xml` holds a paragraph, as a text box in a run does.
fn holds_paragraph(xml: &[u8]) -> bool {
    let mut at = 0;
    while let Some(tag) = next_tag(xml, at) {
        if tag.name == b"p" && !tag.closing {
            return true;
        }
        at = tag.to;
    }
    false
}

/// The properties of a run (`<w:rPr>…</w:rPr>`), or nothing.
fn run_properties<'a>(part: &'a [u8], run: &Run) -> &'a [u8] {
    children_at(part, run.from)
        .into_iter()
        .find(|(name, _)| *name == b"rPr")
        .map_or(&b""[..], |(_, (from, to))| &part[from..to])
}

/// Properties of a run with one more, which replaces one of its name.
fn with_property(properties: &[u8], property: &str) -> Vec<u8> {
    let name = next_tag(property.as_bytes(), 0).map_or(&b""[..], |t| t.name);
    let mut out = b"<w:rPr>".to_vec();
    let mut put = false;
    for (child, (from, to)) in children_at(properties, 0) {
        // The style of the run stays the first.
        if !put && child != b"rStyle" {
            out.extend_from_slice(property.as_bytes());
            put = true;
        }
        if child != name {
            out.extend_from_slice(&properties[from..to]);
        }
    }
    if !put {
        out.extend_from_slice(property.as_bytes());
    }
    out.extend_from_slice(b"</w:rPr>");
    out
}

/// Does to stretches of the joined `text` of a paragraph what `found` says,
/// each stretch in order, by writing anew the runs they are in: a text
/// that is replaced or formatted becomes a run of its own. With `track`, a
/// replaced text stays as deleted and the new one is marked as inserted.
pub fn rework(
    part: &[u8],
    paragraph: &Paragraph,
    text: &[u8],
    starts: &[usize],
    found: &[(usize, usize, Act)],
    mut track: Option<&mut Tracker>,
    edits: &mut Vec<Edit>,
) -> Result<(), Error> {
    let pieces = &paragraph.pieces;
    let range = |i: usize| (starts[i], starts[i] + pieces[i].to - pieces[i].from);
    // The first and the last piece of each stretch; one of no length is at
    // the beginning of one piece only.
    let spans: Vec<Option<(usize, usize)>> = found
        .iter()
        .map(|f| {
            let on = |i: &usize| {
                let (start, end) = range(*i);
                (f.0 < end && f.1 > start) || (f.0 == f.1 && f.0 == start)
            };
            let first = (0..pieces.len()).find(on)?;
            let last = if f.0 == f.1 {
                first
            } else {
                (0..pieces.len()).rfind(on)?
            };
            Some((first, last))
        })
        .collect();
    let touched = |i: usize| {
        spans
            .iter()
            .any(|s| s.is_some_and(|(first, last)| first <= i && i <= last))
    };
    let cannot = |why: &str| Error::new(format!("a text cannot be changed here: {why}"));
    let text_run = |content: &[u8], out: &mut Vec<u8>| {
        if !content.is_empty() {
            out.extend_from_slice(b"<w:t xml:space=\"preserve\">");
            out.extend_from_slice(content);
            out.extend_from_slice(b"</w:t>");
        }
    };
    let mut handled = 0;
    for (r, run) in paragraph.runs.iter().enumerate() {
        let mine: Vec<usize> = (0..pieces.len())
            .filter(|&i| pieces[i].run == Some(r))
            .collect();
        if !mine.iter().any(|&i| touched(i)) {
            continue;
        }
        if run.to <= run.from {
            return Err(cannot("the document ends in it"));
        }
        let replaced = mine.iter().any(|&i| {
            found.iter().zip(&spans).any(|(f, span)| {
                matches!(f.2, Act::Replace(_))
                    && span.is_some_and(|(first, last)| first <= i && i <= last)
            })
        });
        if run.revised && track.is_some() && replaced {
            return Err(cannot(
                "it is in a tracked change already; accept or reject that first, or change the text without --track",
            ));
        }
        let open = &part[run.from..run.open_to];
        let own = run_properties(part, run);
        let mut out = Vec::new();
        let mut current: Vec<u8> = Vec::new();
        // What holds paragraphs of its own stays where it is, in a run of
        // its own, so that a change within it is made too: where the new
        // text is cut for it, and where it is in the part.
        let mut kept: Vec<(usize, usize, usize)> = Vec::new();
        let flush = |current: &mut Vec<u8>, out: &mut Vec<u8>| {
            if !current.is_empty() {
                out.extend_from_slice(open);
                out.extend_from_slice(own);
                out.append(current);
                out.extend_from_slice(b"</w:r>");
            }
        };
        for (name, (from, to)) in children_at(part, run.from) {
            if name == b"rPr" {
                continue;
            }
            let piece = mine
                .iter()
                .copied()
                .find(|&i| pieces[i].tag.0 == from && touched(i));
            let Some(i) = piece else {
                if holds_paragraph(&part[from..to]) {
                    flush(&mut current, &mut out);
                    out.extend_from_slice(open);
                    out.extend_from_slice(own);
                    kept.push((out.len(), from, to));
                    out.extend_from_slice(b"</w:r>");
                } else {
                    current.extend_from_slice(&part[from..to]);
                }
                continue;
            };
            handled += 1;
            let (start, end) = range(i);
            let mut at = start;
            for (f, span) in found.iter().zip(&spans) {
                let Some((first, last)) = span.filter(|&(first, last)| first <= i && i <= last)
                else {
                    continue;
                };
                if f.0 > at {
                    text_run(&text[at..f.0], &mut current);
                }
                let old = &text[f.0.clamp(start, end)..f.1.clamp(start, end)];
                match (f.2, track.as_deref_mut()) {
                    (Act::Replace(new), Some(tracker)) => {
                        flush(&mut current, &mut out);
                        if !old.is_empty() {
                            out.extend_from_slice(
                                format!("<w:del{}><w:r>", tracker.attributes()).as_bytes(),
                            );
                            out.extend_from_slice(own);
                            out.extend_from_slice(b"<w:delText xml:space=\"preserve\">");
                            out.extend_from_slice(old);
                            out.extend_from_slice(b"</w:delText></w:r></w:del>");
                        }
                        // The new text follows the last of the old, in the
                        // type of the place where the old began.
                        if i == last && !new.is_empty() {
                            let like = pieces[first]
                                .run
                                .and_then(|r| paragraph.runs.get(r))
                                .map_or(own, |run| run_properties(part, run));
                            out.extend_from_slice(
                                format!("<w:ins{}><w:r>", tracker.attributes()).as_bytes(),
                            );
                            out.extend_from_slice(like);
                            out.extend_from_slice(b"<w:t xml:space=\"preserve\">");
                            written(new, b"w:t", &mut out);
                            out.extend_from_slice(b"</w:t></w:r></w:ins>");
                        }
                    }
                    (Act::Replace(new), None) => {
                        if i == first && !new.is_empty() {
                            current.extend_from_slice(b"<w:t xml:space=\"preserve\">");
                            written(new, b"w:t", &mut current);
                            current.extend_from_slice(b"</w:t>");
                        }
                    }
                    (Act::Comment(id), _) => {
                        flush(&mut current, &mut out);
                        if i == first {
                            out.extend_from_slice(
                                format!("<w:commentRangeStart w:id=\"{id}\"/>").as_bytes(),
                            );
                        }
                        if !old.is_empty() {
                            out.extend_from_slice(open);
                            out.extend_from_slice(own);
                            text_run(old, &mut out);
                            out.extend_from_slice(b"</w:r>");
                        }
                        if i == last {
                            out.extend_from_slice(
                                format!("<w:commentRangeEnd w:id=\"{id}\"/><w:r><w:commentReference w:id=\"{id}\"/></w:r>").as_bytes(),
                            );
                        }
                    }
                    (Act::Format(property), _) => {
                        flush(&mut current, &mut out);
                        if !old.is_empty() {
                            out.extend_from_slice(open);
                            out.extend_from_slice(&with_property(own, property));
                            text_run(old, &mut out);
                            out.extend_from_slice(b"</w:r>");
                        }
                    }
                }
                at = at.max(f.1.min(end));
            }
            text_run(&text[at.max(start)..end], &mut current);
        }
        flush(&mut current, &mut out);
        let (mut at, mut done) = (run.from, 0);
        for (cut, from, to) in kept {
            edits.push((at, from, out[done..cut].to_vec()));
            (at, done) = (to, cut);
        }
        edits.push((at, run.to, out[done..].to_vec()));
    }
    let wanted = (0..pieces.len()).filter(|&i| touched(i)).count();
    if handled != wanted {
        return Err(cannot("it is not in a plain run of the paragraph"));
    }
    Ok(())
}

/// A row of a table.
pub struct Row {
    /// Where its opening tag begins.
    pub from: usize,
    /// Where its closing tag ends; 0 if the part ends before.
    pub to: usize,
    /// Its table, as a number tables of the part share with no other.
    pub table: usize,
    /// Whether a cell of it holds a table.
    pub nested: bool,
}

/// The rows of the tables of `part`, and for every table how many it has.
pub fn rows(part: &[u8]) -> (Vec<Row>, Vec<usize>) {
    let (mut all, mut counts): (Vec<Row>, Vec<usize>) = (Vec::new(), Vec::new());
    let (mut tables, mut open): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    let mut at = 0;
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        match (tag.name, tag.closing, tag.empty) {
            (b"tbl", false, false) => {
                for &row in &open {
                    all[row].nested = true;
                }
                tables.push(counts.len());
                counts.push(0);
            }
            (b"tbl", true, _) => {
                tables.pop();
            }
            (b"tr", false, false) => {
                if let Some(&table) = tables.last() {
                    counts[table] += 1;
                    open.push(all.len());
                    all.push(Row {
                        from: tag.from,
                        to: 0,
                        table,
                        nested: false,
                    });
                }
            }
            (b"tr", true, _) => {
                if let Some(row) = open.pop() {
                    all[row].to = tag.to;
                }
            }
            _ => {}
        }
    }
    (all, counts)
}

/// A row with `mark` (`<w:ins …/>`) among its properties.
pub fn row_with_mark(row: &[u8], mark: &str) -> Vec<u8> {
    let all = children_at(row, 0);
    let whole = format!("<w:trPr>{mark}</w:trPr>").into_bytes();
    let (from, to, text) = match all.iter().find(|(name, _)| *name == b"trPr") {
        Some(&(_, (from, to))) => match element_at(row, from) {
            Some(found) if found.close.0 < found.close.1 => {
                (found.close.0, found.close.0, mark.as_bytes().to_vec())
            }
            _ => (from, to, whole),
        },
        None => {
            let at = all
                .iter()
                .find(|(name, _)| *name == b"tc")
                .map_or(row.len(), |&(_, (from, _))| from);
            (at, at, whole)
        }
    };
    [&row[..from], &text, &row[to..]].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paragraph_without_content_is_one() {
        let part = b"<w:tc><w:p/><w:p w:x=\"1\"/><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:p/>";
        let (all, cells) = paragraphs(part);
        assert_eq!(all.len(), 4);
        assert_eq!(cells, [3]);
        assert!(all[0].bare() && all[1].bare() && !all[2].bare() && all[3].bare());
        assert_eq!(&part[all[1].from..all[1].to], b"<w:p w:x=\"1\"/>");
        assert_eq!((all[0].cell, all[3].cell), (Some(0), None));
        assert!(properties(part, &all[0]).is_none());
    }

    #[test]
    fn properties_may_follow_white_space() {
        let part = b"<w:p>\n  <w:pPr><w:jc w:val=\"left\"/></w:pPr>\n<w:r/></w:p><w:p><w:r/><w:pPr/></w:p>";
        let (all, _) = paragraphs(part);
        let (from, to) = properties(part, &all[0]).expect("properties");
        assert_eq!(&part[from..to], b"<w:pPr><w:jc w:val=\"left\"/></w:pPr>");
        // Not what follows other content.
        assert!(properties(part, &all[1]).is_none());
    }

    #[test]
    fn a_change_in_a_text_box_is_made_with_one_to_the_run_around_it() {
        let part = b"<w:p><w:r><w:rPr><w:i/></w:rPr><w:t>Outer text</w:t><w:drawing><w:txbxContent><w:p><w:r><w:t>inner text</w:t></w:r></w:p></w:txbxContent></w:drawing><w:t> after</w:t></w:r></w:p>";
        let (all, _) = paragraphs(part);
        assert_eq!(all.len(), 2);
        let mut edits = Vec::new();
        let (text, starts) = joined(part, &all[0].pieces);
        assert_eq!(text, b"Outer text after");
        let found = [(0, 5, Act::Format("<w:b/>")), (11, 16, Act::Comment(7))];
        rework(part, &all[0], &text, &starts, &found, None, &mut edits).expect("outer");
        let (text, starts) = joined(part, &all[1].pieces);
        let found = [(0, 5, "INNER")];
        substitute(part, &all[1].pieces, &text, &starts, &found, &mut edits);
        let new = String::from_utf8(apply(part, edits)).expect("text");
        assert_eq!(
            new,
            "<w:p><w:r><w:rPr><w:b/><w:i/></w:rPr><w:t xml:space=\"preserve\">Outer</w:t></w:r>\
             <w:r><w:rPr><w:i/></w:rPr><w:t xml:space=\"preserve\"> text</w:t></w:r>\
             <w:r><w:rPr><w:i/></w:rPr><w:drawing><w:txbxContent><w:p><w:r><w:t xml:space=\"preserve\">INNER text</w:t></w:r></w:p></w:txbxContent></w:drawing></w:r>\
             <w:r><w:rPr><w:i/></w:rPr><w:t xml:space=\"preserve\"> </w:t></w:r>\
             <w:commentRangeStart w:id=\"7\"/><w:r><w:rPr><w:i/></w:rPr><w:t xml:space=\"preserve\">after</w:t></w:r>\
             <w:commentRangeEnd w:id=\"7\"/><w:r><w:commentReference w:id=\"7\"/></w:r></w:p>"
        );
        // A text box alone in its run is written as it was.
        let part = b"<w:p><w:r><w:t>one</w:t></w:r><w:r><w:drawing><w:p><w:r><w:t>two</w:t></w:r></w:p></w:drawing></w:r></w:p>";
        let (all, _) = paragraphs(part);
        let (text, starts) = joined(part, &all[0].pieces);
        let mut edits = Vec::new();
        let found = [(0, 3, Act::Format("<w:b/>"))];
        rework(part, &all[0], &text, &starts, &found, None, &mut edits).expect("outer");
        assert!(apply(part, edits).ends_with(&part[30..]));
    }
}
