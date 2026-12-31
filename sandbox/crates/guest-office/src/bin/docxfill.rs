//! `docxfill`: fills the placeholders of a Word template (`.docx`).
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.16).
//!
//! ```text
//! docxfill TEMPLATE OUTPUT [--values FILE] [--rows NAME FILE.csv]...
//!          [--keep-missing] [KEY=VALUE]...
//! docxfill --list TEMPLATE
//! ```
//!
//! A placeholder is `{{key}}` in the text of the template: letters, digits,
//! `_`, `.` and `-`, with or without spaces inside the braces. It is
//! replaced wherever it stands: in the body, tables, headers, footers,
//! footnotes and text boxes. Everything else in the file stays as it is,
//! and the value takes the formatting of the place where the placeholder
//! began. A line break in a value becomes a line break in the document.
//!
//! `--values FILE` reads a line `KEY=VALUE` for each value; `\n` in such a
//! line is a line break and `\\` a backslash. A placeholder without a value
//! is an error, and nothing is written, unless `--keep-missing` says to
//! leave it. `--list` prints the placeholders of a template, one a line.
//!
//! `--rows items lines.csv` gives a list: the first line of the CSV file
//! names its columns, every further line is an item. A row of a table that
//! has `{{items.name}}`, a placeholder of the list's name, a dot and a
//! column, is written once for every item, in the place of the one row. So
//! is what stands between a paragraph that is only `{{#items}}` and one
//! that is only `{{/items}}`: paragraphs, or whole tables; the two
//! paragraphs themselves are taken out. A list without items leaves
//! nothing of the row or the block.
//!
//! Word often stores a placeholder in several pieces, because a part of it
//! was typed later or checked for spelling. The pieces of a paragraph are
//! read as one text here, so such a placeholder is found too.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::process::ExitCode;

use guest_office::docx::{Edit, apply, has_text, joined, paragraphs, rows, substitute};
use guest_office::sheet::Records;
use guest_office::xml::next_tag;
use guest_office::{Error, finish, zip};

/// No part of a document is read beyond this: a part is in memory whole,
/// with what it becomes, and a sandbox has 48 MiB.
const LIMIT: usize = 8 << 20;
/// What a list makes of a part is no larger than this.
const GROWN: usize = 24 << 20;

/// A list of items: the names of its columns, and for each item its values.
struct List {
    columns: Vec<String>,
    items: Vec<Vec<String>>,
}

/// A placeholder: where it is in the joined text of a paragraph.
struct Found {
    from: usize,
    to: usize,
    key: String,
}

fn is_key(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')
}

/// The placeholders in `text`.
fn placeholders(text: &[u8]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].windows(2).position(|w| w == b"{{") {
        let from = at + open;
        let mut i = from + 2;
        while text.get(i) == Some(&b' ') {
            i += 1;
        }
        let key_from = i;
        while text.get(i).copied().is_some_and(is_key) {
            i += 1;
        }
        let key_to = i;
        while text.get(i) == Some(&b' ') {
            i += 1;
        }
        if key_to > key_from && text.get(i..i + 2) == Some(b"}}") {
            found.push(Found {
                from,
                to: i + 2,
                key: String::from_utf8_lossy(&text[key_from..key_to]).into_owned(),
            });
            at = i + 2;
        } else {
            at = from + 1;
        }
    }
    found
}

/// The name in a paragraph that is only `{{#name}}` or `{{/name}}`, with
/// whether it is the second.
fn marker(text: &[u8]) -> Option<(bool, String)> {
    let inner = text.trim_ascii().strip_prefix(b"{{")?.strip_suffix(b"}}")?;
    let inner = inner.trim_ascii();
    let closing = inner.first() == Some(&b'/');
    let name = inner
        .strip_prefix(b"#")
        .or_else(|| inner.strip_prefix(b"/"))?;
    let name = name.trim_ascii();
    (!name.is_empty() && name.iter().all(|&b| is_key(b)))
        .then(|| (closing, String::from_utf8_lossy(name).into_owned()))
}

/// Whether `xml` closes every element it opens, and no other.
fn whole(xml: &[u8]) -> bool {
    let (mut depth, mut at) = (0usize, 0);
    while let Some(tag) = next_tag(xml, at) {
        at = tag.to;
        if tag.closing {
            match depth.checked_sub(1) {
                Some(less) => depth = less,
                None => return false,
            }
        } else if !tag.empty {
            depth += 1;
        }
    }
    depth == 0
}

/// What is done with the placeholders of a part.
struct Fill<'a> {
    values: &'a BTreeMap<String, String>,
    lists: &'a BTreeMap<String, List>,
    /// Every placeholder that was seen.
    seen: BTreeSet<String>,
    /// Those that have a value, with how often they were filled.
    filled: BTreeMap<String, usize>,
    /// How often a row or a block was written for an item.
    repeated: usize,
}

impl Fill<'_> {
    /// `piece`, a row or a block, with the placeholders of the list `name`
    /// filled from `item`, and those of no list from the values: what is
    /// written is not read again, so no text of an item is a placeholder.
    fn item(&mut self, piece: &[u8], name: &str, item: &[String]) -> Result<Vec<u8>, Error> {
        let Some(list) = self.lists.get(name) else {
            return Ok(piece.to_vec());
        };
        let values = self.values;
        let mut edits = Vec::new();
        for paragraph in paragraphs(piece).0 {
            let (text, starts) = joined(piece, &paragraph.pieces);
            if !text.windows(2).any(|w| w == b"{{") {
                continue;
            }
            let mut found: Vec<(usize, usize, &str)> = Vec::new();
            for placeholder in placeholders(&text) {
                let Some(column) = placeholder
                    .key
                    .strip_prefix(name)
                    .and_then(|rest| rest.strip_prefix('.'))
                else {
                    if let Some(value) = values.get(&placeholder.key) {
                        found.push((placeholder.from, placeholder.to, value));
                        *self.filled.entry(placeholder.key.clone()).or_default() += 1;
                    }
                    self.seen.insert(placeholder.key);
                    continue;
                };
                let at = list
                    .columns
                    .iter()
                    .position(|c| c == column)
                    .ok_or_else(|| {
                        Error::new(format!(
                            "the list {name} has no column \"{column}\" for {{{{{}}}}}; it has {}",
                            placeholder.key,
                            list.columns.join(", ")
                        ))
                    })?;
                found.push((
                    placeholder.from,
                    placeholder.to,
                    item.get(at).map_or("", String::as_str),
                ));
                *self.filled.entry(placeholder.key.clone()).or_default() += 1;
                self.seen.insert(placeholder.key);
            }
            substitute(piece, &paragraph.pieces, &text, &starts, &found, &mut edits);
        }
        Ok(apply(piece, edits))
    }

    /// `piece` once for every item of the list `name`.
    fn every(&mut self, piece: &[u8], name: &str) -> Result<Vec<u8>, Error> {
        let Some(list) = self.lists.get(name) else {
            return Ok(piece.to_vec());
        };
        if piece.len().saturating_mul(list.items.len()) > GROWN {
            return Err(Error::new(format!(
                "the list {name} makes more than {} MiB of the document",
                GROWN >> 20
            )));
        }
        let mut out = Vec::with_capacity(piece.len() * list.items.len());
        for item in &list.items {
            out.extend_from_slice(&self.item(piece, name, item)?);
            self.repeated += 1;
        }
        Ok(out)
    }

    /// The rows and blocks of the part that are written for the items of
    /// the lists, each as the change that does it.
    fn expanded(&mut self, part: &[u8]) -> Result<Vec<Edit>, Error> {
        let (all, _) = paragraphs(part);
        let texts: Vec<Vec<u8>> = all.iter().map(|p| joined(part, &p.pieces).0).collect();
        let mut edits: Vec<Edit> = Vec::new();
        // What is between the two paragraphs of a block, and the block.
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < all.len() {
            let opened = marker(&texts[i])
                .filter(|(closing, name)| !closing && self.lists.contains_key(name));
            let Some((_, name)) = opened else {
                i += 1;
                continue;
            };
            let close =
                (i + 1..all.len()).find(|&j| marker(&texts[j]) == Some((true, name.clone())));
            let close = close.filter(|&j| {
                all[j].cell == all[i].cell
                    && all[j].from >= all[i].to
                    && whole(&part[all[i].to..all[j].from])
            });
            let Some(close) = close else {
                return Err(Error::new(format!(
                    "{{{{#{name}}}}} has no {{{{/{name}}}}} after it in the same place: each alone in a paragraph, both in the body or both in one cell of a table"
                )));
            };
            let between = &part[all[i].to..all[close].from];
            edits.push((all[i].from, all[close].to, self.every(between, &name)?));
            blocks.push((all[i].from, all[close].to));
            i = close + 1;
        }
        // The rows of tables with a placeholder of a list.
        let (table_rows, _) = rows(part);
        let mut done: Vec<usize> = Vec::new();
        for (paragraph, text) in all.iter().zip(&texts) {
            if blocks
                .iter()
                .any(|&(from, to)| from <= paragraph.from && paragraph.to <= to)
            {
                continue;
            }
            for placeholder in placeholders(text) {
                let Some((name, _)) = placeholder.key.split_once('.') else {
                    continue;
                };
                if !self.lists.contains_key(name) {
                    continue;
                }
                let row = table_rows
                    .iter()
                    .filter(|r| r.from < paragraph.from && paragraph.to <= r.to)
                    .max_by_key(|r| r.from)
                    .ok_or_else(|| {
                        Error::new(format!(
                            "{{{{{}}}}} is not in a row of a table: put a paragraph {{{{#{name}}}}} before and one {{{{/{name}}}}} after what is to be written for every item",
                            placeholder.key
                        ))
                    })?;
                if !done.contains(&row.from) {
                    done.push(row.from);
                    edits.push((row.from, row.to, self.every(&part[row.from..row.to], name)?));
                }
            }
        }
        Ok(edits)
    }

    /// The part with its placeholders filled; `None` if it has none to fill.
    fn part(&mut self, part: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        let mut edits = if self.lists.is_empty() {
            Vec::new()
        } else {
            self.expanded(part)?
        };
        // The rows and blocks of the lists have their values already.
        let grown: Vec<(usize, usize)> = edits.iter().map(|e| (e.0, e.1)).collect();
        for paragraph in paragraphs(part).0 {
            if grown
                .iter()
                .any(|&(from, to)| from <= paragraph.from && paragraph.to <= to)
            {
                continue;
            }
            let (text, starts) = joined(part, &paragraph.pieces);
            if !text.windows(2).any(|w| w == b"{{") {
                continue;
            }
            let mut found = placeholders(&text);
            for placeholder in &found {
                self.seen.insert(placeholder.key.clone());
            }
            found.retain(|f| self.values.contains_key(&f.key));
            let values: Vec<(usize, usize, &str)> = found
                .iter()
                .map(|f| {
                    (
                        f.from,
                        f.to,
                        self.values.get(&f.key).map_or("", String::as_str),
                    )
                })
                .collect();
            for placeholder in &found {
                *self.filled.entry(placeholder.key.clone()).or_default() += 1;
            }
            substitute(part, &paragraph.pieces, &text, &starts, &values, &mut edits);
        }
        Ok((!edits.is_empty()).then(|| apply(part, edits)))
    }
}

fn unescaped(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            ('\\', Some('n')) => {
                out.push('\n');
                chars.next();
            }
            ('\\', Some('\\')) => {
                out.push('\\');
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// Writes `text` to standard output; an error when nobody reads it.
fn shown(text: &str) -> Result<(), Error> {
    Ok(std::io::stdout().lock().write_all(text.as_bytes())?)
}

const USAGE: &str = "usage: docxfill TEMPLATE OUTPUT [--values FILE] [--rows NAME FILE.csv]... [--keep-missing] [KEY=VALUE]... | docxfill --list TEMPLATE";

fn pair(text: &str) -> Result<(String, &str), Error> {
    match text.split_once('=') {
        Some((key, value)) if !key.is_empty() && key.bytes().all(is_key) => {
            Ok((key.to_string(), value))
        }
        _ => Err(Error::new(format!(
            "\"{}\" is not KEY=VALUE with a key of letters, digits, _ . and -",
            text.chars().take(40).collect::<String>()
        ))),
    }
}

fn run(args: &[String]) -> Result<(), Error> {
    let usage = || Error::new(USAGE);
    let list = args.first().is_some_and(|a| a == "--list");
    let mut values = BTreeMap::new();
    let mut lists: BTreeMap<String, List> = BTreeMap::new();
    let mut keep_missing = false;
    let (template, output) = if list {
        match args {
            [_, template] => (template, None),
            _ => return Err(usage()),
        }
    } else {
        let [template, output, rest @ ..] = args else {
            return Err(usage());
        };
        if template.starts_with("--") || output.starts_with("--") {
            return Err(usage());
        }
        let mut rest = rest.iter();
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--keep-missing" => keep_missing = true,
                "--values" => {
                    let file = rest.next().ok_or_else(usage)?;
                    let text = std::fs::read_to_string(file)
                        .map_err(|e| Error::new(format!("{file}: {e}")))?;
                    for line in text.lines().filter(|l| !l.trim().is_empty()) {
                        let (key, value) = pair(line.trim_end_matches('\r'))?;
                        values.insert(key, unescaped(value));
                    }
                }
                "--rows" => {
                    let name = rest.next().ok_or_else(usage)?;
                    if name.is_empty() || !name.bytes().all(is_key) || name.contains('.') {
                        return Err(Error::new(format!(
                            "\"{name}\" is not the name of a list: letters, digits, _ and -"
                        )));
                    }
                    let file = rest.next().ok_or_else(usage)?;
                    let data =
                        std::fs::read(file).map_err(|e| Error::new(format!("{file}: {e}")))?;
                    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
                    let mut records = Records {
                        data,
                        at: 0,
                        delimiter: b',',
                    };
                    let (mut text, mut fields) = (Vec::new(), Vec::new());
                    let mut all: Vec<Vec<String>> = Vec::new();
                    while records.next(&mut text, &mut fields) {
                        all.push(
                            fields
                                .iter()
                                .map(|&(from, to)| {
                                    String::from_utf8_lossy(&text[from..to]).into_owned()
                                })
                                .collect(),
                        );
                    }
                    if all.is_empty() {
                        return Err(Error::new(format!(
                            "{file}: no first line with the names of the columns"
                        )));
                    }
                    let columns: Vec<String> =
                        all.remove(0).iter().map(|c| c.trim().to_string()).collect();
                    lists.insert(
                        name.clone(),
                        List {
                            columns,
                            items: all,
                        },
                    );
                }
                other if other.starts_with("--") => return Err(usage()),
                other => {
                    let (key, value) = pair(other)?;
                    values.insert(key, value.to_string());
                }
            }
        }
        (template, Some(output))
    };

    let data = std::fs::read(template).map_err(|e| Error::new(format!("{template}: {e}")))?;
    let members = zip::members(&data)?;
    if !members.iter().any(|m| m.name == b"word/document.xml") {
        return Err(Error::new(format!(
            "{template}: not a document in the .docx format"
        )));
    }
    let mut fill = Fill {
        values: &values,
        lists: &lists,
        seen: BTreeSet::new(),
        filled: BTreeMap::new(),
        repeated: 0,
    };
    let mut archive = zip::Writer::default();
    for member in &members {
        let changed = if has_text(member.name) {
            fill.part(&member.bytes(LIMIT)?)?
        } else {
            None
        };
        match changed {
            Some(content) => archive.put(member, &content)?,
            None => archive.copy(member)?,
        }
    }
    let Some(output) = output else {
        let mut out = String::new();
        for key in &fill.seen {
            out.push_str(key);
            out.push('\n');
        }
        return shown(&out);
    };
    let missing: Vec<&str> = fill
        .seen
        .iter()
        .filter(|k| !values.contains_key(*k) && !fill.filled.contains_key(*k))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() && !keep_missing {
        let hint = match missing.iter().find_map(|key| key.split_once('.')) {
            Some((name, _)) => {
                format!("; {name}.… are the columns of a list, given with --rows {name} FILE.csv")
            }
            None => String::new(),
        };
        return Err(Error::new(format!(
            "no value for {}; nothing was written (--keep-missing leaves them in the document){hint}",
            missing.join(", ")
        )));
    }
    let unused: Vec<&str> = values
        .keys()
        .filter(|k| !fill.seen.contains(*k))
        .map(String::as_str)
        .collect();
    if !unused.is_empty() {
        eprintln!("docxfill: not in the template: {}", unused.join(", "));
    }
    std::fs::write(output, archive.finish()?).map_err(|e| Error::new(format!("{output}: {e}")))?;
    let filled: usize = fill.filled.values().sum();
    if lists.is_empty() {
        return shown(&format!("filled {filled} placeholders\n"));
    }
    let items: usize = lists.values().map(|l| l.items.len()).sum();
    shown(&format!(
        "filled {filled} placeholders; wrote rows and blocks {} times for {items} items\n",
        fill.repeated
    ))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("docxfill", USAGE, run(&args))
}
