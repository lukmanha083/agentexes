//! `docx2txt`: prints the text of a Word document (`.docx`).
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.16). The usual library for Word
//! files in Python needs a compiled part that a sandbox cannot install.
//!
//! ```text
//! docx2txt [--changes] [--comments] FILE
//! ```
//!
//! One paragraph is one line, so that `grep`, `diff` and `awk` work by
//! paragraph. A heading begins with `#`, once for each level. A paragraph
//! that Word numbers gets the number Word shows (`7.2`, `(a)`, `iv.`), a
//! bulleted one `-`. A row of a table is `| cell | cell |`. A footnote is
//! `[^1]` in the text and a line `[^1]: …` at the end.
//!
//! Tracked changes are read as accepted: what was inserted is there, what
//! was deleted is not. With `--changes` both are shown, as `{+inserted+}`
//! and `[-deleted-]`. With `--comments` a comment is `[c1]` where it is
//! attached and a line `[c1] Author: …` at the end.

use std::collections::BTreeMap;
use std::io::Write;
use std::process::ExitCode;

use guest_office::xml::{Handler, attribute, unescape};
use guest_office::{Error, find, finish, scan, text_of, zip};

/// No part of a document is read beyond this.
const LIMIT: usize = 64 << 20;

/// A level of a list, as `numbering.xml` defines it.
#[derive(Clone, Default)]
struct Level {
    start: u32,
    format: String,
    /// The label, with `%1` for the number of the first level.
    text: String,
    /// The paragraph style that puts a paragraph on this level.
    style: String,
    /// Numbers of the levels above are shown as 1, 2, 3 whatever their format.
    legal: bool,
}

/// The lists of the document.
#[derive(Default)]
struct Numbering {
    /// Definitions by their number.
    lists: BTreeMap<String, Vec<Level>>,
    /// The lists paragraphs name: their definition, and levels that begin
    /// with another number than the definition's.
    uses: BTreeMap<String, (String, Vec<(usize, u32)>)>,
    list: String,
    used: String,
    level: Option<usize>,
    overridden: Option<usize>,
}

fn value(attributes: &[u8]) -> String {
    attribute(attributes, b"val")
        .map(text_of)
        .unwrap_or_default()
}

fn index(attributes: &[u8], name: &[u8]) -> Option<usize> {
    std::str::from_utf8(attribute(attributes, name)?)
        .ok()?
        .parse()
        .ok()
        .filter(|&i| i < 9)
}

impl Handler for Numbering {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        match name {
            b"abstractNum" => {
                self.list = attribute(attributes, b"abstractNumId")
                    .map(text_of)
                    .unwrap_or_default();
                self.lists
                    .insert(self.list.clone(), vec![Level::default(); 9]);
            }
            b"num" => {
                self.used = attribute(attributes, b"numId")
                    .map(text_of)
                    .unwrap_or_default();
                self.uses.insert(self.used.clone(), Default::default());
            }
            b"abstractNumId" => {
                if let Some(used) = self.uses.get_mut(&self.used) {
                    used.0 = value(attributes);
                }
            }
            b"lvlOverride" => self.overridden = index(attributes, b"ilvl"),
            b"startOverride" => {
                let start = value(attributes).parse().unwrap_or(1);
                if let (Some(level), Some(used)) = (self.overridden, self.uses.get_mut(&self.used))
                {
                    used.1.push((level, start));
                }
            }
            b"lvl" if self.overridden.is_none() => {
                self.level = index(attributes, b"ilvl");
                if let Some(level) = self.current() {
                    level.start = 1;
                }
            }
            b"start" | b"numFmt" | b"lvlText" | b"pStyle" | b"isLgl" => {
                let text = value(attributes);
                if let Some(level) = self.current() {
                    match name {
                        b"start" => level.start = text.parse().unwrap_or(1),
                        b"numFmt" => level.format = text,
                        b"lvlText" => level.text = text,
                        b"pStyle" => level.style = text,
                        _ => level.legal = true,
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn close(&mut self, name: &[u8]) -> Result<(), Error> {
        match name {
            b"lvl" => self.level = None,
            b"lvlOverride" => self.overridden = None,
            b"abstractNum" => self.list.clear(),
            b"num" => self.used.clear(),
            _ => {}
        }
        Ok(())
    }

    fn text(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }
}

impl Numbering {
    fn current(&mut self) -> Option<&mut Level> {
        let level = self.level?;
        self.lists.get_mut(&self.list)?.get_mut(level)
    }
}

/// A paragraph style, as far as the text needs it.
#[derive(Clone, Default)]
struct Style {
    based_on: String,
    /// 1 for the highest heading; 0 for no heading.
    heading: usize,
    list: String,
    level: Option<usize>,
}

/// The paragraph styles of the document, by their id.
#[derive(Default)]
struct Styles {
    styles: BTreeMap<String, Style>,
    id: String,
}

impl Handler for Styles {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        if name == b"style" {
            self.id = attribute(attributes, b"styleId")
                .map(text_of)
                .unwrap_or_default();
            self.styles.insert(self.id.clone(), Style::default());
            return Ok(());
        }
        let Some(style) = self.styles.get_mut(&self.id) else {
            return Ok(());
        };
        match name {
            b"basedOn" => style.based_on = value(attributes),
            // The name is the same in every language; the id is not.
            b"name" => {
                let name = value(attributes).to_ascii_lowercase();
                if let Some(level) = name.strip_prefix("heading ") {
                    style.heading = level.parse().ok().filter(|&l| l <= 9).unwrap_or(0);
                } else if name == "title" {
                    style.heading = 1;
                }
            }
            b"outlineLvl" if style.heading == 0 => {
                style.heading = value(attributes)
                    .parse::<usize>()
                    .ok()
                    .filter(|&l| l < 9)
                    .map_or(0, |l| l + 1);
            }
            b"numId" => style.list = value(attributes),
            b"ilvl" => style.level = value(attributes).parse().ok().filter(|&l| l < 9),
            _ => {}
        }
        Ok(())
    }

    fn close(&mut self, name: &[u8]) -> Result<(), Error> {
        if name == b"style" {
            self.id.clear();
        }
        Ok(())
    }

    fn text(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }
}

impl Styles {
    /// The style `id` with what it takes from the styles it is based on.
    fn resolved(&self, id: &str) -> Style {
        let mut found = Style::default();
        let mut id = id;
        for _ in 0..16 {
            let Some(style) = self.styles.get(id) else {
                break;
            };
            if found.heading == 0 {
                found.heading = style.heading;
            }
            if found.list.is_empty() {
                found.list.clone_from(&style.list);
            }
            if found.level.is_none() {
                found.level = style.level;
            }
            id = &style.based_on;
        }
        found
    }
}

fn roman(mut n: u32) -> String {
    let mut out = String::new();
    for (value, digits) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= value && out.len() < 64 {
            out.push_str(digits);
            n -= value;
        }
    }
    out
}

fn letters(n: u32) -> String {
    // a to z, then aa, bb, cc, as Word does.
    match n.checked_sub(1) {
        Some(n) => {
            let letter = char::from(b'a' + (n % 26) as u8);
            std::iter::repeat_n(letter, (n / 26 + 1).min(32) as usize).collect()
        }
        None => String::new(),
    }
}

fn shown(n: u32, format: &str) -> String {
    match format {
        "lowerLetter" => letters(n),
        "upperLetter" => letters(n).to_ascii_uppercase(),
        "lowerRoman" => roman(n),
        "upperRoman" => roman(n).to_ascii_uppercase(),
        "decimalZero" => format!("{n:02}"),
        "none" => String::new(),
        _ => n.to_string(),
    }
}

/// What a paragraph is, from its properties.
#[derive(Default)]
struct Paragraph {
    text: Vec<u8>,
    style: String,
    list: Option<String>,
    level: Option<usize>,
    /// Where the marks of changes began whose end is still to come.
    marks: Vec<usize>,
    /// Whether its end is a tracked deletion.
    gone: bool,
}

/// A table being read: the cells of its row, each one line.
#[derive(Default)]
struct Table {
    cells: Vec<Vec<u8>>,
    in_cell: bool,
    /// Whether the row that is open is a tracked deletion.
    row_gone: bool,
}

/// Reads a part of the document (the body, the footnotes, the comments)
/// into lines.
struct Part<'a> {
    styles: &'a Styles,
    numbering: &'a Numbering,
    changes: bool,
    comments: bool,
    lines: Vec<Vec<u8>>,
    /// Paragraphs that are open: more than one in a text box.
    open: Vec<Paragraph>,
    /// Lines of text boxes, which follow the paragraph they are in.
    held: Vec<Vec<u8>>,
    /// A paragraph whose end is a tracked deletion: it goes on in the next.
    joining: Option<Paragraph>,
    tables: Vec<Table>,
    /// The numbers of every list's levels, by definition.
    counters: BTreeMap<String, [Option<u32>; 9]>,
    begun: Vec<String>,
    /// Footnotes and endnotes in the order the text names them.
    notes: Vec<(bool, String)>,
    /// In a footnotes or comments part: the lines of each, by id, with the author.
    items: BTreeMap<String, (String, Vec<u8>)>,
    item: Option<(String, String, usize)>,
    in_text: bool,
    in_deleted_text: bool,
    properties: usize,
    old_properties: usize,
    skipped: usize,
    moved_away: usize,
    /// Whether the part is a Word document at all.
    is_document: bool,
}

impl<'a> Part<'a> {
    fn new(styles: &'a Styles, numbering: &'a Numbering, changes: bool, comments: bool) -> Self {
        Part {
            styles,
            numbering,
            changes,
            comments,
            lines: Vec::new(),
            open: Vec::new(),
            held: Vec::new(),
            joining: None,
            tables: Vec::new(),
            counters: BTreeMap::new(),
            begun: Vec::new(),
            notes: Vec::new(),
            items: BTreeMap::new(),
            item: None,
            in_text: false,
            in_deleted_text: false,
            properties: 0,
            old_properties: 0,
            skipped: 0,
            moved_away: 0,
            is_document: false,
        }
    }

    fn push(&mut self, text: &[u8]) {
        if let Some(paragraph) = self.open.last_mut() {
            paragraph.text.extend_from_slice(text);
        }
    }

    fn line(&mut self, line: Vec<u8>) {
        match self.tables.last_mut() {
            Some(table) if table.in_cell => {
                if let Some(cell) = table.cells.last_mut() {
                    if !cell.is_empty() {
                        cell.extend_from_slice(b" / ");
                    }
                    cell.extend(line.iter().map(|&b| if b == b'\n' { b' ' } else { b }));
                }
            }
            _ => self.lines.push(line),
        }
    }

    /// The label Word shows before a paragraph of the list `used` on `level`.
    fn label(&mut self, used: &str, level: usize) -> String {
        let Some((list, overrides)) = self.numbering.uses.get(used) else {
            return String::new();
        };
        let Some(levels) = self.numbering.lists.get(list) else {
            return String::new();
        };
        // A level begins with the number its use says, or its definition's.
        let start = |level: usize| {
            let said = overrides.iter().rev().find(|o| o.0 == level);
            said.map_or(levels[level].start, |o| o.1)
        };
        let counters = self.counters.entry(list.clone()).or_default();
        if !self.begun.iter().any(|b| b == used) {
            self.begun.push(used.to_string());
            for &(level, _) in overrides {
                counters[level..].fill(None);
            }
        }
        counters[level] = Some(counters[level].map_or(start(level), |n| n.saturating_add(1)));
        counters[level + 1..].fill(None);
        if levels[level].format == "bullet" {
            return "-".to_string();
        }
        let mut label = String::new();
        let mut text = levels[level].text.chars().peekable();
        while let Some(c) = text.next() {
            let digit = text.peek().and_then(|d| d.to_digit(10)).filter(|&d| d >= 1);
            match (c, digit) {
                ('%', Some(digit)) => {
                    text.next();
                    let of = digit as usize - 1;
                    let n = counters[of].unwrap_or(start(of));
                    let format = if levels[level].legal && of < level {
                        "decimal"
                    } else {
                        levels[of].format.as_str()
                    };
                    label.push_str(&shown(n, format));
                }
                _ => label.push(c),
            }
        }
        label
    }

    /// A paragraph whose end was deleted and that no paragraph follows.
    fn end_joining(&mut self) {
        if let Some(paragraph) = self.joining.take() {
            // One that was deleted whole is not there, and not counted.
            if !paragraph.text.trim_ascii().is_empty() {
                self.write_paragraph(paragraph);
            }
        }
    }

    fn end_paragraph(&mut self) {
        let Some(mut paragraph) = self.open.pop() else {
            return;
        };
        // A paragraph whose end is a tracked deletion is one with the next,
        // which is what it is: a heading, an item of its list. So Word has it.
        if !self.changes && self.open.is_empty() {
            if let Some(first) = self.joining.take() {
                let mut text = first.text;
                text.extend_from_slice(&paragraph.text);
                paragraph = Paragraph {
                    text,
                    gone: paragraph.gone,
                    marks: paragraph.marks,
                    ..first
                };
            }
            if paragraph.gone {
                self.joining = Some(paragraph);
                return;
            }
        }
        self.write_paragraph(paragraph);
    }

    fn write_paragraph(&mut self, paragraph: Paragraph) {
        let style = self.styles.resolved(&paragraph.style);
        // A list named by the paragraph itself comes before its style's;
        // the list 0 says that the paragraph has none.
        let list = paragraph.list.unwrap_or(style.list);
        let mut level = paragraph.level.or(style.level);
        if level.is_none() && !paragraph.style.is_empty() {
            // The list may say which of its levels the style is.
            level = self
                .numbering
                .uses
                .get(&list)
                .and_then(|(of, _)| self.numbering.lists.get(of))
                .and_then(|levels| levels.iter().position(|l| l.style == paragraph.style));
        }
        let mut line = Vec::with_capacity(paragraph.text.len() + 16);
        if style.heading > 0 {
            line.extend(std::iter::repeat_n(b'#', style.heading));
            line.push(b' ');
        }
        if !list.is_empty() && list != "0" {
            let label = self.label(&list, level.unwrap_or(0));
            if !label.is_empty() {
                line.extend_from_slice(label.as_bytes());
                line.push(b' ');
            }
        }
        line.extend_from_slice(&paragraph.text);
        if self.open.is_empty() {
            self.line(line);
            for held in std::mem::take(&mut self.held) {
                self.line(held);
            }
        } else {
            self.held.push(line);
        }
    }

    fn mark(&mut self, opening: &[u8]) {
        if let Some(paragraph) = self.open.last_mut() {
            paragraph.marks.push(paragraph.text.len());
            paragraph.text.extend_from_slice(opening);
        }
    }

    fn end_mark(&mut self, closing: &[u8]) {
        if let Some(paragraph) = self.open.last_mut()
            && let Some(at) = paragraph.marks.pop()
        {
            // A change of nothing that is shown: no mark.
            if paragraph.text.len() == at + 2 {
                paragraph.text.truncate(at);
            } else {
                paragraph.text.extend_from_slice(closing);
            }
        }
    }
}

impl Handler for Part<'_> {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        // What a reader without text boxes is given in their place: the
        // same text a second time.
        if name == b"Fallback" || self.skipped > 0 {
            self.skipped += 1;
            return Ok(());
        }
        if name.ends_with(b"Change") {
            self.old_properties += 1;
        } else if name.ends_with(b"Pr") {
            self.properties += 1;
        }
        if self.old_properties > 0 {
            return Ok(());
        }
        if self.properties > 0 {
            // The properties of the paragraph, not those of a run or a table.
            if let Some(paragraph) = self.open.last_mut() {
                match name {
                    b"pStyle" => paragraph.style = value(attributes),
                    b"numId" => paragraph.list = Some(value(attributes)),
                    b"ilvl" => paragraph.level = value(attributes).parse().ok().filter(|&l| l < 9),
                    b"del" => paragraph.gone = true,
                    _ => {}
                }
            } else if let (b"del", Some(table)) = (name, self.tables.last_mut()) {
                table.row_gone = true;
            }
            return Ok(());
        }
        match name {
            b"document" => self.is_document = true,
            b"p" => self.open.push(Paragraph::default()),
            b"t" => self.in_text = true,
            b"delText" => self.in_deleted_text = true,
            b"tab" | b"ptab" => self.push(b"\t"),
            b"br" | b"cr" => self.push(b"\n"),
            b"noBreakHyphen" => self.push(b"-"),
            b"tbl" => {
                self.end_joining();
                self.tables.push(Table::default());
            }
            b"tr" => {
                if let Some(table) = self.tables.last_mut() {
                    table.cells.clear();
                    table.row_gone = false;
                }
            }
            b"tc" => {
                if let Some(table) = self.tables.last_mut() {
                    table.cells.push(Vec::new());
                    table.in_cell = true;
                }
            }
            b"ins" | b"moveTo" if self.changes => self.mark(b"{+"),
            b"del" | b"moveFrom" if self.changes => self.mark(b"[-"),
            b"moveFrom" => self.moved_away += 1,
            b"footnoteReference" | b"endnoteReference" => {
                let note = (
                    name == b"endnoteReference",
                    attribute(attributes, b"id")
                        .map(text_of)
                        .unwrap_or_default(),
                );
                let n = match self.notes.iter().position(|seen| *seen == note) {
                    Some(at) => at + 1,
                    None => {
                        self.notes.push(note);
                        self.notes.len()
                    }
                };
                self.push(format!("[^{n}]").as_bytes());
            }
            b"commentReference" if self.comments => {
                let id = attribute(attributes, b"id")
                    .map(text_of)
                    .unwrap_or_default();
                self.push(format!("[c{id}]").as_bytes());
            }
            b"footnote" | b"endnote" | b"comment" => {
                // The lines that part pages and notes are no notes.
                let kind = attribute(attributes, b"type").unwrap_or_default();
                if kind.is_empty() || kind == b"normal" {
                    let id = attribute(attributes, b"id")
                        .map(text_of)
                        .unwrap_or_default();
                    let author = attribute(attributes, b"author")
                        .map(text_of)
                        .unwrap_or_default();
                    self.item = Some((id, author, self.lines.len()));
                } else {
                    self.skipped += 1;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn close(&mut self, name: &[u8]) -> Result<(), Error> {
        if self.skipped > 0 {
            self.skipped -= 1;
            return Ok(());
        }
        if name.ends_with(b"Change") {
            self.old_properties = self.old_properties.saturating_sub(1);
            return Ok(());
        }
        if name.ends_with(b"Pr") {
            self.properties = self.properties.saturating_sub(1);
            return Ok(());
        }
        if self.old_properties > 0 || self.properties > 0 {
            return Ok(());
        }
        match name {
            b"p" => self.end_paragraph(),
            b"t" => self.in_text = false,
            b"delText" => self.in_deleted_text = false,
            b"tc" => {
                self.end_joining();
                if let Some(table) = self.tables.last_mut() {
                    table.in_cell = false;
                }
            }
            b"tr" => {
                let changes = self.changes;
                if let Some(table) = self.tables.last_mut().filter(|t| changes || !t.row_gone) {
                    let mut row = b"|".to_vec();
                    for cell in table.cells.drain(..) {
                        row.push(b' ');
                        row.extend_from_slice(&cell);
                        row.extend_from_slice(b" |");
                    }
                    // A table in a cell is lines of that cell.
                    let outer = self.tables.len().checked_sub(2);
                    match outer
                        .and_then(|i| self.tables.get_mut(i))
                        .and_then(|t| t.cells.last_mut())
                    {
                        Some(cell) => {
                            if !cell.is_empty() {
                                cell.extend_from_slice(b" / ");
                            }
                            cell.extend_from_slice(&row);
                        }
                        None => self.lines.push(row),
                    }
                }
            }
            b"tbl" => {
                self.tables.pop();
            }
            b"ins" | b"moveTo" if self.changes => self.end_mark(b"+}"),
            b"del" | b"moveFrom" if self.changes => self.end_mark(b"-]"),
            b"moveFrom" => self.moved_away = self.moved_away.saturating_sub(1),
            b"footnote" | b"endnote" | b"comment" => {
                self.end_joining();
                if let Some((id, author, from)) = self.item.take() {
                    let lines = self.lines.split_off(from.min(self.lines.len()));
                    self.items.insert(id, (author, lines.join(&b"\n"[..])));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn text(&mut self, raw: &[u8]) -> Result<(), Error> {
        if self.skipped > 0 || self.properties > 0 || self.old_properties > 0 {
            return Ok(());
        }
        let wanted =
            (self.in_text && self.moved_away == 0) || (self.in_deleted_text && self.changes);
        if wanted && let Some(paragraph) = self.open.last_mut() {
            unescape(raw, &mut paragraph.text);
        }
        Ok(())
    }
}

/// The relationships of the package: (type, target).
#[derive(Default)]
struct Relationships(Vec<(String, String)>);

impl Handler for Relationships {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        if name == b"Relationship" {
            self.0.push((
                attribute(attributes, b"Type")
                    .map(text_of)
                    .unwrap_or_default(),
                attribute(attributes, b"Target")
                    .map(text_of)
                    .unwrap_or_default(),
            ));
        }
        Ok(())
    }

    fn close(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }

    fn text(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }
}

const USAGE: &str = "usage: docx2txt [--changes] [--comments] FILE";

fn run(args: &[String]) -> Result<(), Error> {
    let (mut changes, mut comments, mut file) = (false, false, None);
    for arg in args {
        match arg.as_str() {
            "--changes" => changes = true,
            "--comments" => comments = true,
            other if !other.starts_with("--") && file.is_none() => file = Some(other),
            _ => return Err(Error::new(USAGE)),
        }
    }
    let file = file.ok_or_else(|| Error::new(USAGE))?;
    let data = std::fs::read(file).map_err(|e| Error::new(format!("{file}: {e}")))?;
    let members = zip::members(&data)?;
    let not = || Error::new(format!("{file}: not a document in the .docx format"));

    // The package says where the document is; beside it are its other parts.
    let mut package = Relationships::default();
    if let Some(member) = find(&members, "_rels/.rels") {
        scan(member, &mut package)?;
    }
    let main = package
        .0
        .iter()
        .find(|(kind, _)| kind.ends_with("/officeDocument"))
        .map_or("word/document.xml", |(_, target)| {
            target.trim_start_matches('/')
        });
    let folder = main.rfind('/').map_or("", |at| &main[..=at]);
    let part = |name: &str| find(&members, &format!("{folder}{name}"));
    let document = find(&members, main).ok_or_else(not)?;
    if document.size() > LIMIT {
        return Err(Error::new(format!(
            "{file}: more than {} MiB of text",
            LIMIT >> 20
        )));
    }

    let mut styles = Styles::default();
    if let Some(member) = part("styles.xml") {
        scan(member, &mut styles)?;
    }
    let mut numbering = Numbering::default();
    if let Some(member) = part("numbering.xml") {
        scan(member, &mut numbering)?;
    }
    let mut body = Part::new(&styles, &numbering, changes, comments);
    scan(document, &mut body)?;
    // A document cut off in a paragraph still gives what was read.
    while !body.open.is_empty() {
        body.end_paragraph();
    }
    body.end_joining();
    if !body.is_document {
        return Err(not());
    }

    let items = |name: &str| -> Result<BTreeMap<String, (String, Vec<u8>)>, Error> {
        let mut read = Part::new(&styles, &numbering, changes, false);
        if let Some(member) = part(name) {
            scan(member, &mut read)?;
        }
        Ok(read.items)
    };
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::with_capacity(1 << 16, stdout.lock());
    for line in &body.lines {
        out.write_all(line)?;
        out.write_all(b"\n")?;
    }
    if !body.notes.is_empty() {
        let (footnotes, endnotes) = (items("footnotes.xml")?, items("endnotes.xml")?);
        out.write_all(b"\n")?;
        for (n, (is_endnote, id)) in body.notes.iter().enumerate() {
            let from = if *is_endnote { &endnotes } else { &footnotes };
            let text = from
                .get(id)
                .map(|(_, text)| text.as_slice())
                .unwrap_or_default();
            write!(out, "[^{}]: ", n + 1)?;
            out.write_all(text)?;
            out.write_all(b"\n")?;
        }
    }
    if comments {
        let all = items("comments.xml")?;
        let mut ordered: Vec<_> = all.iter().collect();
        ordered.sort_by_key(|(id, _)| id.parse::<u64>().unwrap_or(u64::MAX));
        if !ordered.is_empty() {
            out.write_all(b"\n")?;
        }
        for (id, (author, text)) in ordered {
            write!(out, "[c{id}] {author}: ")?;
            out.write_all(text)?;
            out.write_all(b"\n")?;
        }
    }
    Ok(out.flush()?)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("docx2txt", USAGE, run(&args))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list of two levels, `%1.` and `%1.%2`, used as "1" with `overrides`.
    fn numbering(overrides: &[(usize, u32)]) -> Numbering {
        let mut all = Numbering::default();
        let mut levels = vec![Level::default(); 9];
        for (level, text) in [(0, "%1."), (1, "%1.%2")] {
            levels[level] = Level {
                start: 1,
                format: "decimal".to_string(),
                text: text.to_string(),
                ..Level::default()
            };
        }
        all.lists.insert("0".to_string(), levels);
        all.uses
            .insert("1".to_string(), ("0".to_string(), overrides.to_vec()));
        all
    }

    fn labels(overrides: &[(usize, u32)], levels: &[usize]) -> Vec<String> {
        let (styles, numbering) = (Styles::default(), numbering(overrides));
        let mut part = Part::new(&styles, &numbering, false, false);
        levels.iter().map(|&level| part.label("1", level)).collect()
    }

    #[test]
    fn a_level_begins_with_the_number_its_use_says() {
        // The level above was not counted yet: it shows its first number.
        assert_eq!(labels(&[(0, 1), (1, 1)], &[1]), ["1.1"]);
        // The start holds again after a paragraph of the level above.
        assert_eq!(
            labels(&[(1, 5)], &[1, 1, 0, 1, 0, 1]),
            ["1.5", "1.6", "1.", "1.5", "2.", "2.5"]
        );
        // A list may begin with 0.
        assert_eq!(labels(&[(0, 0)], &[0, 0]), ["0.", "1."]);
        assert_eq!(labels(&[], &[0, 1, 1, 0]), ["1.", "1.1", "1.2", "2."]);
    }
}
