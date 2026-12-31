//! `docxedit`: changes a Word document (`.docx`) and keeps the rest of it.
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.19).
//!
//! ```text
//! docxedit --list FILE
//! docxedit --styles FILE
//! docxedit IN OUT [--all] [--track] [--author NAME] [--date YYYY-MM-DD]
//!          [--replace OLD NEW]... [--set N TEXT]... [--delete N]...
//!          [--insert-after N TEXT]... [--comment N TEXT]...
//!          [--bold TEXT]... [--italic TEXT]... [--underline TEXT]...
//!          [--highlight TEXT]... [--style N NAME]...
//!          [--add-row N 'CELL|CELL']... [--delete-row N]...
//!          [--comment-on TEXT COMMENT]...
//! docxedit IN OUT --accept-all | --reject-all
//! ```
//!
//! `--list` prints the paragraphs of the body, each with its number and a
//! tab before it. The numbers are those the options take, and they are
//! always those of the document that is read, whatever else the same
//! command changes. `--styles` prints the names of the paragraph styles.
//!
//! `--replace OLD NEW` puts NEW where OLD stands, within a paragraph, in
//! the body, tables, headers, footers and notes. OLD must stand in the
//! document exactly once, so that nothing is changed that was not meant;
//! `--all` allows more. `--bold`, `--italic`, `--underline` and
//! `--highlight` find a text the same way and change its type.
//! `--set N TEXT` gives paragraph N a new text; `--delete N` takes it out;
//! `--insert-after N TEXT` adds a paragraph after it, formatted and
//! numbered like it. `--style N NAME` gives it a style of the document.
//! `--comment N TEXT` puts a comment on it; `--comment-on TEXT COMMENT`
//! puts one on a text of the body, which must stand there exactly once.
//! `--add-row N 'A|B'` adds a row after the row of a table that paragraph N
//! is in, shaped like that row; `--delete-row N` takes that row out.
//!
//! With `--track` the changes of text, paragraphs and rows are tracked
//! changes: the old stays in the file as deleted, the new is marked as
//! inserted, and the reader accepts or rejects each in Word.
//!
//! `--accept-all` makes every tracked change of the document final, and
//! `--reject-all` takes every one back: text that was inserted, deleted or
//! moved, and paragraphs and rows of tables that were added or taken out.
//! A change of formatting is accepted with the rest; rejecting leaves it
//! as a tracked change and says how many there are. Comments stay.
//!
//! The new text takes the formatting of the place where the old began. All
//! else stays: styles, numbering, the other paragraphs, images. A paragraph
//! that is the only one of a table cell, or that ends a section, is emptied
//! and not taken out, because the document needs it.

use std::io::Write;
use std::process::ExitCode;

use guest_office::docx::{
    Act, Edit, Paragraph, Tracker, apply, has_text, joined, paragraphs, properties, rework,
    row_with_mark, rows, substitute, with_mark, with_style, written,
};
use guest_office::revisions::{Resolved, resolve};
use guest_office::xml::{attribute, children_at, next_tag};
use guest_office::{Error, finish, text_of, zip};

const USAGE: &str = "usage: docxedit IN OUT [--all] [--track] [--author NAME] [--date YYYY-MM-DD] [--replace OLD NEW]... [--set N TEXT]... [--delete N]... [--insert-after N TEXT]... [--comment N TEXT]... [--bold TEXT]... [--italic TEXT]... [--underline TEXT]... [--highlight TEXT]... [--style N NAME]... [--add-row N 'CELL|CELL']... [--delete-row N]... [--comment-on TEXT COMMENT]... | docxedit IN OUT --accept-all | --reject-all | docxedit --list FILE | docxedit --styles FILE";

/// No part of a document is read beyond this: it is in memory whole.
const LIMIT: usize = 8 << 20;

/// What is done to a paragraph of the body.
enum Change {
    Set(String),
    Delete,
}

/// The paragraphs that have a number. One written without content
/// (`<w:p/>`) has none, but counts as a paragraph of its cell.
fn with_numbers(part: &[u8]) -> (Vec<Paragraph>, Vec<usize>) {
    let (mut all, cells) = paragraphs(part);
    all.retain(|paragraph| !paragraph.bare());
    (all, cells)
}

/// The first letter of `author`, as the value of an attribute.
fn initials(author: &str) -> String {
    let first: String = author.chars().take(1).filter(|&c| c != '"').collect();
    let mut out = Vec::new();
    written(&first.to_uppercase(), b"", &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// Writes `text` to standard output; an error when nobody reads it.
fn shown(text: &str) -> Result<(), Error> {
    Ok(std::io::stdout().lock().write_all(text.as_bytes())?)
}

/// `text` as it stands in a part: with `&amp;` for `&`.
fn raw(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &b in text.as_bytes() {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            b => out.push(b),
        }
    }
    out
}

/// The places of `old` in `text`, one after the other.
fn places(text: &[u8], old: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + old.len() <= text.len() {
        match text[at..].windows(old.len()).position(|w| w == old) {
            Some(i) => {
                found.push(at + i);
                at += i + old.len();
            }
            None => break,
        }
    }
    found
}

/// A paragraph with the text `text`, formatted like `like`; with `track`,
/// marked as inserted.
fn paragraph_like(
    part: &[u8],
    like: &Paragraph,
    text: &str,
    track: Option<(&mut Tracker, Option<&str>)>,
) -> Vec<u8> {
    let mut out = b"<w:p>".to_vec();
    // The end of a section belongs to the paragraph that has it.
    let had = properties(part, like).map(|(from, to)| {
        let all = &part[from..to];
        let section = children_at(all, 0)
            .into_iter()
            .find(|(name, _)| *name == b"sectPr");
        match section {
            Some((_, (from, to))) => [&all[..from], &all[to..]].concat(),
            None => all.to_vec(),
        }
    });
    // The type of the first text of the paragraph.
    let run = like.runs.first().filter(|run| run.to > run.from);
    let type_of = run
        .and_then(|run| {
            children_at(part, run.from)
                .into_iter()
                .find(|(name, _)| *name == b"rPr")
        })
        .map_or(&b""[..], |(_, (from, to))| &part[from..to]);
    let mut text_run = b"<w:r>".to_vec();
    text_run.extend_from_slice(type_of);
    text_run.extend_from_slice(b"<w:t xml:space=\"preserve\">");
    written(text, b"w:t", &mut text_run);
    text_run.extend_from_slice(b"</w:t></w:r>");
    match track {
        Some((tracker, mark)) => {
            // The end of the paragraph says what the paragraph after it is.
            match mark {
                Some(kind) => {
                    out.extend_from_slice(&with_mark(had.as_deref(), &tracker.mark(kind)));
                }
                None => out.extend_from_slice(&had.unwrap_or_default()),
            }
            out.extend_from_slice(format!("<w:ins{}>", tracker.attributes()).as_bytes());
            out.extend_from_slice(&text_run);
            out.extend_from_slice(b"</w:ins>");
        }
        None => {
            out.extend_from_slice(&had.unwrap_or_default());
            out.extend_from_slice(&text_run);
        }
    }
    out.extend_from_slice(b"</w:p>");
    out
}

/// Where the paragraph's closing tag begins.
fn close_of(part: &[u8], paragraph: &Paragraph) -> usize {
    part[..paragraph.to]
        .iter()
        .rposition(|&b| b == b'<')
        .unwrap_or(paragraph.to)
}

/// Gives the paragraph the text `text`, as a tracked change.
fn set_tracked(
    part: &[u8],
    paragraph: &Paragraph,
    text: &str,
    tracker: &mut Tracker,
    edits: &mut Vec<Edit>,
) -> Result<(), Error> {
    let (joined_text, starts) = joined(part, &paragraph.pieces);
    if joined_text.is_empty() {
        if !text.is_empty() {
            let mut run = format!("<w:ins{}><w:r>", tracker.attributes()).into_bytes();
            run.extend_from_slice(b"<w:t xml:space=\"preserve\">");
            written(text, b"w:t", &mut run);
            run.extend_from_slice(b"</w:t></w:r></w:ins>");
            let close = close_of(part, paragraph);
            edits.push((close, close, run));
        }
        return Ok(());
    }
    let whole = [(0, joined_text.len(), Act::Replace(text))];
    rework(
        part,
        paragraph,
        &joined_text,
        &starts,
        &whole,
        Some(tracker),
        edits,
    )
}

/// Gives the paragraph the text `text`.
fn set(part: &[u8], paragraph: &Paragraph, text: &str, edits: &mut Vec<Edit>) {
    if paragraph.pieces.is_empty() {
        if !text.is_empty() {
            // No text to take the place of: a text of its own, at the end.
            let mut run = b"<w:r><w:t xml:space=\"preserve\">".to_vec();
            written(text, b"w:t", &mut run);
            run.extend_from_slice(b"</w:t></w:r>");
            if paragraph.bare() {
                // `<w:p/>` is opened for it.
                let open = &part[paragraph.from..paragraph.to.saturating_sub(2)];
                // Closed by the name it was opened with, whatever its prefix.
                let name = open[1..]
                    .split(|b| b.is_ascii_whitespace())
                    .next()
                    .unwrap_or(b"w:p");
                let whole = [open, b">", &run, b"</", name, b">"].concat();
                edits.push((paragraph.from, paragraph.to, whole));
                return;
            }
            let close = close_of(part, paragraph);
            edits.push((close, close, run));
        }
        return;
    }
    let (joined_text, starts) = joined(part, &paragraph.pieces);
    let whole = [(0, joined_text.len(), text)];
    substitute(
        part,
        &paragraph.pieces,
        &joined_text,
        &starts,
        &whole,
        edits,
    );
}

fn number(text: &str) -> Result<usize, Error> {
    text.parse::<usize>()
        .ok()
        .filter(|&n| n >= 1)
        .ok_or_else(|| {
            Error::new(format!(
                "\"{text}\" is not the number of a paragraph; see docxedit --list"
            ))
        })
}

/// The paragraph styles of the document: id, name.
fn styles(members: &[zip::Member]) -> Result<Vec<(String, String)>, Error> {
    let Some(member) = members.iter().find(|m| m.name == b"word/styles.xml") else {
        return Ok(Vec::new());
    };
    let part = member.bytes(LIMIT)?;
    let mut all = Vec::new();
    let mut open: Option<String> = None;
    let mut at = 0;
    while let Some(tag) = next_tag(&part, at) {
        at = tag.to;
        match (tag.name, tag.closing) {
            (b"style", false) => {
                let is = attribute(tag.attributes, b"type") == Some(b"paragraph");
                open = attribute(tag.attributes, b"styleId")
                    .filter(|_| is && !tag.empty)
                    .map(text_of);
            }
            (b"style", true) => open = None,
            (b"name", false) => {
                if let (Some(id), Some(name)) = (open.take(), attribute(tag.attributes, b"val")) {
                    all.push((id, text_of(name)));
                }
            }
            _ => {}
        }
    }
    Ok(all)
}

/// A date as tracked changes carry it, from `YYYY-MM-DD` or from the clock.
fn date(given: Option<&str>) -> Result<String, Error> {
    if let Some(given) = given {
        let digits = |range: std::ops::Range<usize>| {
            given
                .get(range)
                .is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit()))
        };
        let dashes =
            given.as_bytes().get(4) == Some(&b'-') && given.as_bytes().get(7) == Some(&b'-');
        if given.len() != 10 || !dashes || !digits(0..4) || !digits(5..7) || !digits(8..10) {
            return Err(Error::new(format!(
                "\"{given}\" is not a date, as 2026-12-17 is"
            )));
        }
        return Ok(format!("{given}T00:00:00Z"));
    }
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // The day of the calendar from the days since 1970, after Hinnant.
    let days = (seconds / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let (rest, of_day) = (seconds % 86_400, seconds % 86_400 / 3600);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{of_day:02}:{:02}:{:02}Z",
        rest % 3600 / 60,
        rest % 60
    ))
}

/// The largest number a change, a comment or a bookmark of `part` has.
fn largest_id(part: &[u8]) -> u32 {
    let mark = b" w:id=\"";
    let mut largest = 0;
    let mut at = 0;
    while let Some(i) = part[at..].windows(mark.len()).position(|w| w == mark) {
        at += i + mark.len();
        let digits = part[at..].iter().take(9).take_while(|b| b.is_ascii_digit());
        let n = digits.fold(0u32, |n, b| n * 10 + u32::from(b - b'0'));
        largest = largest.max(n);
    }
    largest
}

/// `xml` with `added` before its closing tag `close`; an element without
/// content is opened for it.
fn appended(xml: &[u8], close: &str, added: &[u8]) -> Option<Vec<u8>> {
    if let Some(at) = xml
        .windows(close.len())
        .rposition(|w| w == close.as_bytes())
    {
        return Some([&xml[..at], added, &xml[at..]].concat());
    }
    let end = xml.strip_suffix(b"/>").or_else(|| {
        let trimmed = xml.trim_ascii_end();
        trimmed.strip_suffix(b"/>")
    })?;
    Some([end, b">", added, close.as_bytes()].concat())
}

const MAIN: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const COMMENTS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
const COMMENTS_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml";

fn run(args: &[String]) -> Result<(), Error> {
    let usage = || Error::new(USAGE);
    let read = |file: &str| std::fs::read(file).map_err(|e| Error::new(format!("{file}: {e}")));
    let document = |members: &[zip::Member], file: &str| -> Result<Vec<u8>, Error> {
        members
            .iter()
            .find(|m| m.name == b"word/document.xml")
            .ok_or_else(|| Error::new(format!("{file}: not a document in the .docx format")))?
            .bytes(LIMIT)
    };
    if let [flag, file] = args
        && flag == "--list"
    {
        let data = read(file)?;
        let body = document(&zip::members(&data)?, file)?;
        let mut out = String::new();
        for (i, paragraph) in with_numbers(&body).0.iter().enumerate() {
            let (text, _) = joined(&body, &paragraph.pieces);
            out.push_str(&format!(
                "{}\t{}\n",
                i + 1,
                text_of(&text).replace('\n', " ")
            ));
        }
        return shown(&out);
    }
    if let [flag, file] = args
        && flag == "--styles"
    {
        let data = read(file)?;
        let members = zip::members(&data)?;
        document(&members, file)?;
        let mut out = String::new();
        for (_, name) in styles(&members)? {
            out.push_str(&name);
            out.push('\n');
        }
        return shown(&out);
    }
    let [input, output, rest @ ..] = args else {
        return Err(usage());
    };
    if input.starts_with("--") || output.starts_with("--") {
        return Err(usage());
    }
    let (mut all, mut track, mut author, mut day) = (false, false, "Agent", None);
    // Texts to find, each with what is done to it.
    let mut searches: Vec<(Vec<u8>, Act)> = Vec::new();
    let mut changes: Vec<(usize, Change)> = Vec::new();
    let mut insertions: Vec<(usize, &str)> = Vec::new();
    let mut comments: Vec<(usize, &str)> = Vec::new();
    // Comments on texts: the comment of each, in the order they are asked.
    let mut noted: Vec<&str> = Vec::new();
    let (mut accept, mut reject) = (false, false);
    let mut styled: Vec<(usize, &str)> = Vec::new();
    let mut new_rows: Vec<(usize, &str)> = Vec::new();
    let mut old_rows: Vec<usize> = Vec::new();
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        let mut next = || rest.next().map(String::as_str).ok_or_else(usage);
        let mut find = |text: &str, act| {
            if text.is_empty() {
                return Err(Error::new(format!("{arg} needs a text to look for")));
            }
            searches.push((raw(text), act));
            Ok(())
        };
        match arg.as_str() {
            "--all" => all = true,
            "--track" => track = true,
            "--author" => author = next()?,
            "--date" => day = Some(next()?),
            "--replace" => {
                let (old, new) = (next()?, next()?);
                find(old, Act::Replace(new))?;
            }
            "--bold" => find(next()?, Act::Format("<w:b/>"))?,
            "--italic" => find(next()?, Act::Format("<w:i/>"))?,
            "--underline" => find(next()?, Act::Format("<w:u w:val=\"single\"/>"))?,
            "--highlight" => find(next()?, Act::Format("<w:highlight w:val=\"yellow\"/>"))?,
            "--set" => changes.push((number(next()?)?, Change::Set(next()?.to_string()))),
            "--delete" => changes.push((number(next()?)?, Change::Delete)),
            "--insert-after" => insertions.push((number(next()?)?, next()?)),
            "--comment" => comments.push((number(next()?)?, next()?)),
            "--comment-on" => {
                let (text, comment) = (next()?, next()?);
                find(text, Act::Comment(noted.len() as u32))?;
                noted.push(comment);
            }
            "--accept-all" => accept = true,
            "--reject-all" => reject = true,
            "--style" => styled.push((number(next()?)?, next()?)),
            "--add-row" => new_rows.push((number(next()?)?, next()?)),
            "--delete-row" => old_rows.push(number(next()?)?),
            _ => return Err(usage()),
        }
    }
    let nothing = searches.is_empty()
        && changes.is_empty()
        && insertions.is_empty()
        && comments.is_empty()
        && styled.is_empty()
        && new_rows.is_empty()
        && old_rows.is_empty();
    if accept || reject {
        if !nothing || track || (accept && reject) {
            return Err(Error::new(
                "--accept-all or --reject-all goes in a command of its own, one of the two",
            ));
        }
        let data = read(input)?;
        let members = zip::members(&data)?;
        document(&members, input)?;
        let mut archive = zip::Writer::default();
        let mut all = Resolved::default();
        for member in &members {
            if !has_text(member.name) {
                archive.copy(member)?;
                continue;
            }
            let (part, done) = resolve(&member.bytes(LIMIT)?, accept)?;
            all.changes += done.changes;
            all.left += done.left;
            if done.changes == 0 {
                archive.copy(member)?;
            } else {
                archive.put(member, &part)?;
            }
        }
        std::fs::write(output, archive.finish()?)
            .map_err(|e| Error::new(format!("{output}: {e}")))?;
        let mut done = format!(
            "{} {} tracked changes",
            if accept { "accepted" } else { "rejected" },
            all.changes
        );
        if all.left > 0 {
            done.push_str(&format!(
                "; {} changes of formatting are left as tracked changes",
                all.left
            ));
        }
        done.push('\n');
        return shown(&done);
    }
    if nothing {
        return Err(usage());
    }

    let data = read(input)?;
    let members = zip::members(&data)?;
    document(&members, input)?;

    // The styles asked for, by the ids the document has for their names.
    let known = if styled.is_empty() {
        Vec::new()
    } else {
        styles(&members)?
    };
    let plain = |name: &str| name.replace(' ', "").to_lowercase();
    let mut style_ids: Vec<(usize, &str)> = Vec::new();
    for (n, wanted) in &styled {
        let found = known
            .iter()
            .find(|(id, name)| plain(name) == plain(wanted) || plain(id) == plain(wanted));
        let (id, _) = found.ok_or_else(|| {
            Error::new(format!(
                "the document has no paragraph style \"{wanted}\"; see docxedit --styles"
            ))
        })?;
        style_ids.push((*n, id.as_str()));
    }

    // Changes and comments get numbers after the largest the document has.
    let commented = comments.len() + noted.len();
    let numbered = track || commented > 0;
    let mut largest = 0;
    if numbered {
        for member in &members {
            if has_text(member.name) || member.name == b"word/comments.xml" {
                largest = largest.max(largest_id(&member.bytes(LIMIT)?));
            }
        }
    }
    let mut tracker = Tracker {
        author: author.to_string(),
        date: if numbered { date(day)? } else { String::new() },
        next: largest,
    };
    let mut comment_ids = Vec::new();
    let mut comments_xml = Vec::new();
    for text in comments.iter().map(|(_, text)| text).chain(&noted) {
        let attributes = tracker.attributes();
        comment_ids.push(tracker.next);
        comments_xml.extend_from_slice(
            format!(
                "<w:comment{attributes} w:initials=\"{}\"><w:p><w:r><w:t xml:space=\"preserve\">",
                initials(author)
            )
            .as_bytes(),
        );
        written(text, b"w:t", &mut comments_xml);
        comments_xml.extend_from_slice(b"</w:t></w:r></w:p></w:comment>");
    }
    let has = |name: &[u8]| members.iter().any(|m| m.name == name);
    let new_comments = commented > 0 && !has(b"word/comments.xml");
    // A comment on a text is known by its number from here on.
    for (_, act) in &mut searches {
        if let Act::Comment(k) = act {
            *k = comment_ids
                .get(comments.len() + *k as usize)
                .copied()
                .unwrap_or(0);
        }
    }
    let link = format!(
        "<Relationship Id=\"rIdComments{}\" Type=\"{COMMENTS}\" Target=\"comments.xml\"/>",
        tracker.next
    );

    let mut counts = vec![0usize; searches.len()];
    let (mut set_count, mut deleted, mut emptied, mut inserted) = (0, 0, 0, 0);
    let (mut rows_added, mut rows_deleted) = (0, 0);
    let mut archive = zip::Writer::default();
    for member in &members {
        let cannot = |what: &str| Error::new(format!("{input}: {what} cannot take a comment"));
        if commented > 0 && member.name == b"word/comments.xml" {
            let part = appended(&member.bytes(LIMIT)?, "</w:comments>", &comments_xml)
                .ok_or_else(|| cannot("its comments part"))?;
            archive.put(member, &part)?;
            continue;
        }
        if new_comments && member.name == b"[Content_Types].xml" {
            let more = format!(
                "<Override PartName=\"/word/comments.xml\" ContentType=\"{COMMENTS_TYPE}\"/>"
            );
            let part = appended(&member.bytes(LIMIT)?, "</Types>", more.as_bytes())
                .ok_or_else(|| cannot("its list of parts"))?;
            archive.put(member, &part)?;
            continue;
        }
        if new_comments && member.name == b"word/_rels/document.xml.rels" {
            let part = appended(&member.bytes(LIMIT)?, "</Relationships>", link.as_bytes())
                .ok_or_else(|| cannot("its list of relationships"))?;
            archive.put(member, &part)?;
            continue;
        }
        if !has_text(member.name) {
            archive.copy(member)?;
            continue;
        }
        let part = member.bytes(LIMIT)?;
        let is_body = member.name == b"word/document.xml";
        let (all_paragraphs, mut cells) = with_numbers(&part);
        let mut edits: Vec<Edit> = Vec::new();
        // For tracked changes: the paragraph each paragraph follows with
        // nothing between, the one that follows it so, and whether it is
        // taken out. A paragraph is taken out by joining it to the one
        // before, whose properties the two then have in Word: its text is
        // marked as deleted, and so is the end of the paragraph before. One
        // that follows no paragraph is emptied instead.
        let count = all_paragraphs.len();
        let (mut before, mut after) = (vec![None; count], vec![None; count]);
        let mut goes = vec![false; count];
        if track && is_body {
            let mut left = cells.clone();
            for (i, paragraph) in all_paragraphs.iter().enumerate() {
                let previous = (0..i)
                    .rev()
                    .find(|&j| all_paragraphs[j].to <= paragraph.from);
                before[i] = previous.filter(|&j| {
                    all_paragraphs[j].to > all_paragraphs[j].from
                        && part[all_paragraphs[j].to..paragraph.from]
                            .iter()
                            .all(u8::is_ascii_whitespace)
                });
                if let Some(j) = before[i] {
                    after[j] = Some(i);
                }
                let asked = changes
                    .iter()
                    .rev()
                    .find(|(at, _)| *at == i + 1)
                    .is_some_and(|(_, change)| matches!(change, Change::Delete));
                let only = paragraph.cell.is_some_and(|cell| left[cell] <= 1);
                goes[i] = asked
                    && !only
                    && !paragraph.section
                    && before[i].is_some_and(|j| !all_paragraphs[j].section);
                if let (true, Some(cell)) = (goes[i], paragraph.cell) {
                    left[cell] -= 1;
                }
            }
        }
        for (i, paragraph) in all_paragraphs.iter().enumerate() {
            let n = i + 1;
            // What is asked for the paragraph by its number; the last counts.
            let change = changes
                .iter()
                .rev()
                .find(|(at, _)| *at == n)
                .map(|(_, change)| change)
                .filter(|_| is_body);
            // Its properties and where they are, looked for only when needed.
            let own = || {
                let had = properties(&part, paragraph);
                (
                    had.map(|(from, to)| &part[from..to]),
                    had.unwrap_or((paragraph.open_to, paragraph.open_to)),
                )
            };
            let style = style_ids.iter().rev().find(|(at, _)| *at == n && is_body);
            let mut new_properties: Option<Vec<u8>> = None;
            if let (Some((_, id)), false) = (style, matches!(change, Some(Change::Delete))) {
                new_properties = Some(with_style(own().0, id));
            }
            // The end of a paragraph is marked for what follows it: a
            // paragraph that is added, or one that is taken out.
            let added = insertions.iter().filter(|(at, _)| *at == n).count();
            let next_goes = after[i].is_some_and(|j| goes[j]);
            if track && is_body {
                let kind = match (added > 0, next_goes) {
                    (true, _) => Some("ins"),
                    (false, true) => Some("del"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    let had = new_properties.take();
                    let had = had.as_deref().or(own().0);
                    new_properties = Some(with_mark(had, &tracker.mark(kind)));
                }
            }
            if let Some(properties) = new_properties {
                let (_, at_properties) = own();
                edits.push((at_properties.0, at_properties.1, properties));
            }
            match change {
                Some(Change::Set(text)) => {
                    if track {
                        set_tracked(&part, paragraph, text, &mut tracker, &mut edits)?;
                    } else {
                        set(&part, paragraph, text, &mut edits);
                    }
                    set_count += 1;
                }
                Some(Change::Delete) => {
                    let only = paragraph.cell.is_some_and(|cell| cells[cell] <= 1);
                    let stays = only || paragraph.section;
                    let stays = if track { !goes[i] } else { stays };
                    if track {
                        set_tracked(&part, paragraph, "", &mut tracker, &mut edits)?;
                    } else if stays {
                        set(&part, paragraph, "", &mut edits);
                    } else {
                        edits.push((paragraph.from, paragraph.to, Vec::new()));
                    }
                    if stays {
                        emptied += 1;
                    } else {
                        if let Some(cell) = paragraph.cell {
                            cells[cell] -= 1;
                        }
                        deleted += 1;
                    }
                }
                None => {
                    let (text, starts) = joined(&part, &paragraph.pieces);
                    let mut found: Vec<(usize, usize, Act)> = Vec::new();
                    for (r, (old, act)) in searches.iter().enumerate() {
                        // A comment is on the body's text only.
                        if matches!(act, Act::Comment(_)) && !is_body {
                            continue;
                        }
                        for at in places(&text, old) {
                            // Of two texts to find that overlap, the first given counts.
                            if !found.iter().any(|f| f.0 < at + old.len() && f.1 > at) {
                                found.push((at, at + old.len(), *act));
                                counts[r] += 1;
                            }
                        }
                    }
                    found.sort_by_key(|f| f.0);
                    let plain: Option<Vec<(usize, usize, &str)>> = found
                        .iter()
                        .map(|&(from, to, act)| match act {
                            Act::Replace(new) if !track => Some((from, to, new)),
                            _ => None,
                        })
                        .collect();
                    match plain {
                        Some(found) => {
                            substitute(
                                &part,
                                &paragraph.pieces,
                                &text,
                                &starts,
                                &found,
                                &mut edits,
                            );
                        }
                        None => {
                            let tracker = track.then_some(&mut tracker);
                            rework(
                                &part, paragraph, &text, &starts, &found, tracker, &mut edits,
                            )
                            .map_err(|e| Error::new(format!("paragraph {n}: {}", e.message())))?;
                        }
                    }
                }
            }
            if !is_body {
                continue;
            }
            for ((_, _), id) in comments
                .iter()
                .zip(&comment_ids)
                .filter(|((at, _), _)| *at == n)
            {
                let (start, end) = (own().1.1, close_of(&part, paragraph));
                let from = format!("<w:commentRangeStart w:id=\"{id}\"/>");
                let to = format!(
                    "<w:commentRangeEnd w:id=\"{id}\"/><w:r><w:commentReference w:id=\"{id}\"/></w:r>"
                );
                edits.push((start, start, from.into_bytes()));
                edits.push((end, end, to.into_bytes()));
            }
            let new = insertions.iter().filter(|(at, _)| *at == n);
            for (k, (_, text)) in new.enumerate() {
                // The last of them is followed by what followed the paragraph.
                let mark = match (k + 1 < added, next_goes) {
                    (true, _) => Some("ins"),
                    (false, true) => Some("del"),
                    _ => None,
                };
                let tracker = if track {
                    Some((&mut tracker, mark))
                } else {
                    None
                };
                edits.push((
                    paragraph.to,
                    paragraph.to,
                    paragraph_like(&part, paragraph, text, tracker),
                ));
                inserted += 1;
            }
        }
        if is_body {
            let last = all_paragraphs.len();
            let beyond = changes
                .iter()
                .map(|(n, _)| *n)
                .chain(insertions.iter().map(|(n, _)| *n))
                .chain(comments.iter().map(|(n, _)| *n))
                .chain(styled.iter().map(|(n, _)| *n))
                .chain(new_rows.iter().map(|(n, _)| *n))
                .chain(old_rows.iter().copied())
                .find(|&n| n > last);
            if let Some(n) = beyond {
                return Err(Error::new(format!(
                    "there is no paragraph {n}: the document has {last}; see docxedit --list"
                )));
            }
            // The rows of tables, each named by a paragraph in it.
            let (all_rows, mut row_counts) = rows(&part);
            let row_of = |n: usize| {
                let paragraph = &all_paragraphs[n - 1];
                all_rows
                    .iter()
                    .filter(|r| r.from < paragraph.from && paragraph.to <= r.to)
                    .max_by_key(|r| r.from)
                    .ok_or_else(|| Error::new(format!("paragraph {n} is not in a table")))
            };
            let mut rows_gone: Vec<usize> = Vec::new();
            for &n in &old_rows {
                let row = row_of(n)?;
                // Two paragraphs may name one row.
                if rows_gone.contains(&row.from) {
                    continue;
                }
                rows_gone.push(row.from);
                if row_counts[row.table] <= 1 {
                    return Err(Error::new(format!(
                        "paragraph {n} is in the only row of its table, which must stay"
                    )));
                }
                row_counts[row.table] -= 1;
                let mut gone = Vec::new();
                if track {
                    // The row stays, marked as deleted with its text.
                    let old = &part[row.from..row.to];
                    let mut inner: Vec<Edit> = Vec::new();
                    for paragraph in &paragraphs(old).0 {
                        set_tracked(old, paragraph, "", &mut tracker, &mut inner)?;
                    }
                    gone = row_with_mark(&apply(old, inner), &tracker.mark("del"));
                }
                edits.push((row.from, row.to, gone));
                rows_deleted += 1;
            }
            for (n, fields) in &new_rows {
                let row = row_of(*n)?;
                if row.nested {
                    return Err(Error::new(format!(
                        "the row of paragraph {n} holds a table; a row like it cannot be added"
                    )));
                }
                let old = &part[row.from..row.to];
                let (of_row, of_cells) = paragraphs(old);
                let fields: Vec<&str> = fields.split('|').map(str::trim).collect();
                if fields.len() > of_cells.len() {
                    return Err(Error::new(format!(
                        "the row of paragraph {n} has {} cells, and {} were given",
                        of_cells.len(),
                        fields.len()
                    )));
                }
                // Each cell keeps its first paragraph, with the new text.
                let mut inner: Vec<Edit> = Vec::new();
                let mut seen = vec![false; of_cells.len()];
                for paragraph in &of_row {
                    let Some(cell) = paragraph.cell else {
                        continue;
                    };
                    if std::mem::replace(&mut seen[cell], true) {
                        inner.push((paragraph.from, paragraph.to, Vec::new()));
                    } else {
                        let text = fields.get(cell).copied().unwrap_or_default();
                        set(old, paragraph, text, &mut inner);
                    }
                }
                let mut new = apply(old, inner);
                if track {
                    new = row_with_mark(&new, &tracker.mark("ins"));
                }
                edits.push((row.to, row.to, new));
                rows_added += 1;
            }
        }
        if edits.is_empty() {
            archive.copy(member)?;
        } else {
            archive.put(member, &apply(&part, edits))?;
        }
    }
    for ((old, act), &count) in searches.iter().zip(&counts) {
        let shown = text_of(old);
        if count == 0 {
            return Err(Error::new(format!(
                "\"{shown}\" is not in the document; nothing was written (a text is found within one paragraph, as docx2txt prints it without the number before it)"
            )));
        }
        if count > 1 && matches!(act, Act::Comment(_)) {
            return Err(Error::new(format!(
                "\"{shown}\" is in the document {count} times; nothing was written (a comment is on one place: give more of the text)"
            )));
        }
        if count > 1 && !all {
            return Err(Error::new(format!(
                "\"{shown}\" is in the document {count} times; nothing was written (give more of the text, or --all for every place)"
            )));
        }
    }
    if new_comments {
        let mut part = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:comments xmlns:w=\"{MAIN}\">").into_bytes();
        part.extend_from_slice(&comments_xml);
        part.extend_from_slice(b"</w:comments>");
        archive.add("word/comments.xml", &part)?;
        if !has(b"word/_rels/document.xml.rels") {
            let rels = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{link}</Relationships>"
            );
            archive.add("word/_rels/document.xml.rels", rels.as_bytes())?;
        }
    }
    std::fs::write(output, archive.finish()?).map_err(|e| Error::new(format!("{output}: {e}")))?;
    let count_of = |wanted: fn(&Act) -> bool| -> usize {
        searches
            .iter()
            .zip(&counts)
            .filter(|((_, act), _)| wanted(act))
            .map(|(_, count)| *count)
            .sum()
    };
    let replaced = count_of(|act| matches!(act, Act::Replace(_)));
    let formatted = count_of(|act| matches!(act, Act::Format(_)));
    let mut done = format!(
        "replaced {replaced}, set {set_count}, deleted {deleted}, emptied {emptied}, inserted {inserted}"
    );
    if formatted > 0 || !styled.is_empty() {
        done.push_str(&format!(", formatted {formatted}, styled {}", styled.len()));
    }
    if commented > 0 {
        done.push_str(&format!(", commented {commented}"));
    }
    if rows_added + rows_deleted > 0 {
        done.push_str(&format!(
            ", rows added {rows_added}, rows deleted {rows_deleted}"
        ));
    }
    if track {
        done.push_str(", as tracked changes");
    }
    done.push('\n');
    shown(&done)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("docxedit", USAGE, run(&args))
}
