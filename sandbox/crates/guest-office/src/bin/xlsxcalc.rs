//! `xlsxcalc`: computes the formulas of an Excel workbook (`.xlsx`) and
//! writes their results into it.
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.23).
//!
//! ```text
//! xlsxcalc IN OUT [--date YYYY-MM-DD] [--as libreoffice]
//! xlsxcalc --check IN [--date YYYY-MM-DD] [--as libreoffice]
//! ```
//!
//! A workbook holds, beside each formula, the result its last program
//! computed. `xlsxedit` takes those out when it changes a value, and a
//! formula it writes has none: `xlsx2csv` then shows nothing for them.
//! This program computes them, in the order the formulas need, and writes
//! the workbook with the results; everything else in it is as it was.
//!
//! Its rule is no value rather than a wrong one. A formula it is not sure
//! to compute as Excel does (a function it lacks, an array formula, a text
//! Excel may read as a date, a lookup by approximation in a column that is
//! not in order) is left without a result, and so is every formula that
//! uses it; the output names them with the reason. Excel computes those
//! when it opens the file.
//!
//! `--check` writes nothing: it computes, and compares with the results
//! the file holds. `--date` is the day `TODAY()` gives, by default the
//! sandbox's clock.
//!
//! The results are Excel's. `--as libreoffice` computes LibreOffice's,
//! which differ in some sixty kinds of formula (a truth is the number 1,
//! there is no 29 February 1900, every sum of nearly opposite numbers is
//! 0), for a reader who opens the workbook there. A workbook LibreOffice
//! wrote is named as such in the output; the rule stays Excel's.

use std::collections::BTreeMap;
use std::io::Write;
use std::process::ExitCode;

use guest_office::book::Book as Sheets;
use guest_office::calc::{Book, Held, Shown, general};
use guest_office::formula::Fault;
use guest_office::sheet::{column, date, escaped};
use guest_office::sorted::Strings;
use guest_office::xml::{attribute, attributes, next_tag};
use guest_office::{Error, find, finish, text_of, zip};

const USAGE: &str = "usage: xlsxcalc IN OUT [--date YYYY-MM-DD] [--as excel|libreoffice] | xlsxcalc --check IN [--date YYYY-MM-DD] [--as excel|libreoffice]";

/// Said of a workbook LibreOffice wrote, computed by Excel's rules.
const WRITTEN: &str =
    "LibreOffice wrote this workbook; the results are Excel's (--as libreoffice for LibreOffice's)";

/// No sheet is read beyond this: it is in memory whole, and a sandbox has 48 MiB.
const LIMIT: usize = 24 << 20;
/// No workbook with more cells than this: each takes 24 bytes.
const CELLS: usize = 400_000;

/// A formula of a sheet: its cell, where the cell is in the sheet's XML,
/// and the result the file holds.
struct Entry {
    cell: u32,
    offset: u32,
    stored: Option<Held>,
}

/// The row and the column, from 0, that a reference names (`B7`).
fn place(reference: &[u8]) -> Option<(u32, u32)> {
    let letters = reference
        .iter()
        .take_while(|b| b.is_ascii_alphabetic())
        .count();
    if letters == 0 || letters > 3 {
        return None;
    }
    let column = reference[..letters].iter().fold(0u32, |n, b| {
        n * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1
    });
    let digits = &reference[letters..];
    if digits.is_empty() || digits.len() > 7 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let row = digits
        .iter()
        .fold(0u32, |n, d| n * 10 + u32::from(d - b'0'));
    Some((row.checked_sub(1)?, column - 1))
}

/// The cells a range names (`B2:C9`, or `B2`).
fn range(reference: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let mut corners = reference.split(|b| *b == b':');
    let from = place(corners.next()?)?;
    let to = match corners.next() {
        Some(corner) => place(corner)?,
        None => from,
    };
    Some((from.0, from.1, to.0, to.1))
}

fn name_of(row: u32, col: u32) -> String {
    let (letters, length) = column(col as usize);
    format!("{}{}", String::from_utf8_lossy(&letters[..length]), row + 1)
}

/// The text up to the next tag.
fn text_at(part: &[u8], at: usize) -> (usize, usize) {
    let end = part[at..]
        .iter()
        .position(|&b| b == b'<')
        .map_or(part.len(), |i| at + i);
    (at, end)
}

fn damaged(name: &str) -> Error {
    Error::new(format!(
        "the sheet {name} is damaged or not in the order of its rows"
    ))
}

/// Reads the cells of the sheet `part` into `book`, and notes its formulas.
fn load(
    book: &mut Book,
    sheet: u32,
    name: &str,
    part: &[u8],
    check: bool,
    total: &mut usize,
) -> Result<Vec<Entry>, Error> {
    let mut entries = Vec::new();
    book.next_sheet();
    let mut shared: BTreeMap<Vec<u8>, u32> = BTreeMap::new();
    // Ranges that one formula fills: an array formula, a table of data.
    let mut filled: Vec<(u32, u32, u32, u32)> = Vec::new();
    let (mut in_data, mut row, mut next_row, mut next_col) = (false, 0u32, 0u32, 0u32);
    let mut at = 0;
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        match (tag.name, tag.closing) {
            (b"sheetData", closing) => in_data = !closing && !tag.empty,
            (b"row", false) if in_data => {
                row = attribute(tag.attributes, b"r")
                    .and_then(|r| {
                        std::str::from_utf8(r)
                            .ok()?
                            .parse::<u32>()
                            .ok()?
                            .checked_sub(1)
                    })
                    .unwrap_or(next_row);
                next_row = row.saturating_add(1);
                next_col = 0;
            }
            (b"c", false) if in_data => {
                let col = attribute(tag.attributes, b"r")
                    .and_then(place)
                    .map_or(next_col, |(_, col)| col);
                next_col = col.saturating_add(1);
                let kind = attribute(tag.attributes, b"t");
                let offset = tag.from;
                let mut value: Option<(usize, usize)> = None;
                let mut formula: Option<(&[u8], (usize, usize))> = None;
                let mark = book.mark();
                if !tag.empty {
                    loop {
                        let Some(inner) = next_tag(part, at) else {
                            return Err(damaged(name));
                        };
                        at = inner.to;
                        match (inner.name, inner.closing) {
                            (b"c", true) => break,
                            (b"v", false) if !inner.empty => value = Some(text_at(part, at)),
                            (b"f", false) => {
                                let text = if inner.empty {
                                    (at, at)
                                } else {
                                    text_at(part, at)
                                };
                                formula = Some((inner.attributes, text));
                            }
                            (b"t", false) if !inner.empty && kind == Some(b"inlineStr") => {
                                let (from, to) = text_at(part, at);
                                book.more(&part[from..to]);
                            }
                            (b"row" | b"sheetData", _) => return Err(damaged(name)),
                            _ => {}
                        }
                    }
                }
                let raw = value.map_or(&b""[..], |(from, to)| &part[from..to]);
                let read = |book: &mut Book| -> Held {
                    let trimmed = std::str::from_utf8(raw.trim_ascii()).unwrap_or_default();
                    match kind {
                        Some(b"s") => trimmed.parse().map_or(Held::Empty, Held::Shared),
                        Some(b"str") => {
                            let mark = book.mark();
                            book.more(raw);
                            Held::Text(book.read(mark))
                        }
                        Some(b"inlineStr") => Held::Text(book.read(mark)),
                        Some(b"b") => Held::Truth(trimmed == "1"),
                        Some(b"e") => Held::Fault(Fault::read(trimmed).unwrap_or(Fault::Value)),
                        Some(b"d") => match date(trimmed.as_bytes()) {
                            Some((serial, _)) => Held::Number(serial),
                            None => Held::Text(book.keep(trimmed.into())),
                        },
                        _ if value.is_none() => Held::Empty,
                        _ => trimmed
                            .parse::<f64>()
                            .ok()
                            .filter(|n| n.is_finite())
                            .map_or(Held::Empty, Held::Number),
                    }
                };
                let in_filled = !filled.is_empty()
                    && filled
                        .iter()
                        .any(|f| (f.0..=f.2).contains(&row) && (f.1..=f.3).contains(&col));
                let number = match formula {
                    Some((attributes, (from, to))) => {
                        let raw_text = &part[from..to];
                        let text = match std::str::from_utf8(raw_text) {
                            Ok(text) if !raw_text.contains(&b'&') => {
                                std::borrow::Cow::Borrowed(text)
                            }
                            _ => std::borrow::Cow::Owned(text_of(raw_text)),
                        };
                        let kind = attribute(attributes, b"t");
                        let reach = attribute(attributes, b"ref").and_then(range);
                        let several = reach.is_some_and(|r| (r.0, r.1) != (r.2, r.3));
                        Some(match kind {
                            Some(b"array") if several => {
                                filled.extend(reach);
                                book.refused("an array formula that fills several cells")
                            }
                            Some(b"dataTable") => {
                                filled.extend(reach);
                                book.refused("a table of data (What-If Analysis)")
                            }
                            Some(b"shared") => {
                                let key = attribute(attributes, b"si").unwrap_or_default().to_vec();
                                if text.is_empty() {
                                    match shared.get(&key) {
                                        Some(&number) => number,
                                        None => book.refused(
                                            "a formula shared with a cell that is not there",
                                        ),
                                    }
                                } else {
                                    let number = book.formula(&text, row, col);
                                    shared.insert(key, number);
                                    number
                                }
                            }
                            _ if text.is_empty() && in_filled => {
                                book.refused("a cell of an array formula")
                            }
                            _ if text.is_empty() => book.refused("a formula without its text"),
                            _ => book.formula(&text, row, col),
                        })
                    }
                    // A cell an array formula fills holds a result of it.
                    None if in_filled => Some(book.refused("a cell of an array formula")),
                    None => None,
                };
                let held = if number.is_none() || check {
                    read(book)
                } else {
                    Held::Empty
                };
                *total += 1;
                if *total > CELLS {
                    return Err(Error::new(format!(
                        "the workbook has more than {CELLS} cells: a task for a Container"
                    )));
                }
                let stored = held;
                let cell = book.sheets[sheet as usize]
                    .push(
                        row,
                        col,
                        if number.is_some() { Held::Empty } else { held },
                        number,
                    )
                    .ok_or_else(|| damaged(name))?;
                if number.is_some() {
                    entries.push(Entry {
                        cell,
                        offset: offset as u32,
                        stored: (check && value.is_some()).then_some(stored),
                    });
                }
            }
            _ => {}
        }
    }
    Ok(entries)
}

/// A number as a sheet's XML holds it.
fn written(n: f64) -> String {
    if n != 0.0 && !(1e-5..1e16).contains(&n.abs()) {
        format!("{n:e}")
    } else {
        format!("{n}")
    }
}

/// Writes the sheet `part` to the member of `archive` that was begun, with
/// the results of the formulas `entries`.
fn rewrite(
    book: &Book,
    sheet: u32,
    name: &str,
    part: &[u8],
    entries: &[Entry],
    archive: &mut zip::Writer,
) -> Result<(), Error> {
    let mut out: Vec<u8> = Vec::with_capacity(1 << 17);
    let mut done = 0;
    for entry in entries {
        let Some(open) = next_tag(part, entry.offset as usize) else {
            return Err(damaged(name));
        };
        out.extend_from_slice(&part[done..open.from]);
        // The formula of the cell, and where the cell ends.
        let mut formula: Option<(usize, usize)> = None;
        let mut at = open.to;
        if !open.empty {
            let mut begun = None;
            loop {
                let Some(inner) = next_tag(part, at) else {
                    return Err(damaged(name));
                };
                at = inner.to;
                match (inner.name, inner.closing) {
                    (b"c", true) => break,
                    (b"f", false) if inner.empty => formula = Some((inner.from, inner.to)),
                    (b"f", false) => begun = Some(inner.from),
                    (b"f", true) => formula = begun.map(|from| (from, inner.to)),
                    _ => {}
                }
            }
        }
        done = at;
        // What stands before the names of this sheet's elements (`x:`).
        let prefix = {
            let name = &part[open.from + 1..open.to];
            let end = name
                .iter()
                .position(|b| *b <= b' ' || *b == b'>' || *b == b'/');
            let name = &name[..end.unwrap_or(name.len())];
            name.iter()
                .position(|b| *b == b':')
                .map_or(&b""[..], |colon| &name[..=colon])
        };
        out.push(b'<');
        out.extend_from_slice(prefix);
        out.push(b'c');
        for (key, value) in attributes(open.attributes) {
            if key != b"t" && !value.contains(&b'"') {
                out.push(b' ');
                out.extend_from_slice(key);
                out.extend_from_slice(b"=\"");
                out.extend_from_slice(value);
                out.push(b'"');
            }
        }
        let (kind, value): (&str, Option<String>) = match book.shown(sheet, entry.cell) {
            Shown::Number(n) => ("", Some(written(n))),
            Shown::Text(text) => {
                let mut escaped_text = Vec::new();
                escaped(text.as_bytes(), &mut escaped_text);
                (
                    " t=\"str\"",
                    Some(String::from_utf8_lossy(&escaped_text).into_owned()),
                )
            }
            Shown::Truth(truth) => (" t=\"b\"", Some(u8::from(truth).to_string())),
            Shown::Fault(fault) => (" t=\"e\"", Some(fault.text().to_string())),
            Shown::Nothing(_) => ("", None),
        };
        out.extend_from_slice(kind.as_bytes());
        out.push(b'>');
        if let Some((from, to)) = formula {
            out.extend_from_slice(&part[from..to]);
        }
        if let Some(value) = value {
            for piece in [
                &b"<"[..],
                prefix,
                b"v>",
                value.as_bytes(),
                b"</",
                prefix,
                b"v>",
            ] {
                out.extend_from_slice(piece);
            }
        }
        for piece in [&b"</"[..], prefix, b"c>"] {
            out.extend_from_slice(piece);
        }
        if out.len() >= 1 << 16 {
            if let Some(buffer) = archive.buffer() {
                buffer.append(&mut out);
            }
            archive.flush();
        }
    }
    out.extend_from_slice(&part[done..]);
    if let Some(buffer) = archive.buffer() {
        buffer.append(&mut out);
    }
    archive.flush();
    Ok(())
}

/// The workbook's part with the order to compute every formula when the
/// file is opened.
fn computed_on_load(mut part: Vec<u8>) -> Vec<u8> {
    let (mut at, mut depth) = (0, 0usize);
    while let Some(tag) = next_tag(&part, at) {
        at = tag.to;
        if matches!(tag.name.first(), Some(b'?' | b'!')) {
            continue;
        }
        if tag.closing {
            depth = depth.saturating_sub(1);
            continue;
        }
        let of_workbook = depth == 1;
        depth += usize::from(!tag.empty);
        if !of_workbook {
            continue;
        }
        // The workbook's own, which stands before its extensions: one of
        // an extension is another program's. The list of a view's
        // extensions is not the workbook's.
        if tag.name == b"extLst" {
            break;
        }
        if tag.name != b"calcPr" {
            continue;
        }
        let said = attributes(tag.attributes).find(|(key, _)| *key == b"fullCalcOnLoad");
        // Where the order goes, and what it takes the place of.
        let (from, to, order) = match said {
            Some((_, b"1" | b"true")) => return part,
            // The value stands where it is in the part: said otherwise, it is replaced.
            Some((_, value)) => {
                let from = value.as_ptr() as usize - part.as_ptr() as usize;
                (from, from + value.len(), &b"1"[..])
            }
            None => {
                let name = tag.to - tag.attributes.len() - 1 - usize::from(tag.empty);
                (name, name, &b" fullCalcOnLoad=\"1\""[..])
            }
        };
        part.splice(from..to, order.iter().copied());
        return part;
    }
    let after: [&[u8]; 10] = [
        b"<oleSize",
        b"<customWorkbookViews",
        b"<pivotCaches",
        b"<smartTagPr",
        b"<smartTagTypes",
        b"<webPublishing",
        b"<fileRecoveryPr",
        b"<webPublishObjects",
        b"<extLst",
        b"</workbook>",
    ];
    let place = after
        .iter()
        .find_map(|mark| part.windows(mark.len()).position(|w| w == *mark));
    if let Some(at) = place {
        part.splice(at..at, b"<calcPr fullCalcOnLoad=\"1\"/>".iter().copied());
    }
    part
}

/// The names the workbook defines: the name, the sheet it is for, and what
/// it stands for.
fn names(workbook: &[u8]) -> Vec<(String, Option<u32>, String)> {
    let mut all = Vec::new();
    let mut at = 0;
    while let Some(tag) = next_tag(workbook, at) {
        at = tag.to;
        if tag.name == b"definedName" && !tag.closing && !tag.empty {
            let (from, to) = text_at(workbook, at);
            let name = attribute(tag.attributes, b"name")
                .map(text_of)
                .unwrap_or_default();
            let sheet = attribute(tag.attributes, b"localSheetId")
                .and_then(|id| std::str::from_utf8(id).ok()?.parse().ok());
            if !name.starts_with("_xlnm.") {
                all.push((name, sheet, text_of(&workbook[from..to])));
            }
        }
    }
    all
}

fn show(shown: &Shown) -> String {
    match shown {
        Shown::Number(n) => general(*n),
        Shown::Text(text) => format!("\"{text}\""),
        Shown::Truth(true) => "TRUE".to_string(),
        Shown::Truth(false) => "FALSE".to_string(),
        Shown::Fault(fault) => fault.text().to_string(),
        Shown::Nothing(_) => "nothing".to_string(),
    }
}

fn run(args: &[String]) -> Result<(), Error> {
    let usage = || Error::new(USAGE);
    let mut files: Vec<&str> = Vec::new();
    let (mut check, mut now, mut libre) = (false, None, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--date" => {
                let day = rest.next().ok_or_else(usage)?;
                let (serial, _) = date(day.replace('T', " ").as_bytes())
                    .ok_or_else(|| Error::new(format!("--date {day}: not a day as 2026-03-01")))?;
                now = Some(serial);
            }
            "--as" => {
                libre = match rest.next().ok_or_else(usage)?.as_str() {
                    "excel" => false,
                    "libreoffice" => true,
                    other => {
                        return Err(Error::new(format!("--as {other}: excel or libreoffice")));
                    }
                }
            }
            other if other.starts_with("--") => return Err(usage()),
            other => files.push(other),
        }
    }
    if files.len() != if check { 1 } else { 2 } {
        return Err(usage());
    }
    let now = now.unwrap_or_else(|| {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        seconds as f64 / 86_400.0 + 25_569.0
    });
    let data = std::fs::read(files[0]).map_err(|e| Error::new(format!("{}: {e}", files[0])))?;
    let members = zip::members(&data)?;
    guest_office::calc::as_libreoffice(libre);
    // Who wrote the workbook, for a word in the output.
    let by_libreoffice = !libre
        && match find(&members, "docProps/app.xml") {
            Some(member) => {
                let app = member.bytes(1 << 20).unwrap_or_default();
                app.windows(24).any(|w| w == b"<Application>LibreOffice")
            }
            None => false,
        };
    let rules = if libre {
        " by the rules of LibreOffice"
    } else {
        ""
    };
    let sheets = Sheets::read(&members)?
        .ok_or_else(|| Error::new(format!("{}: not an Excel workbook (.xlsx)", files[0])))?;
    let shared = match find(&members, "xl/sharedStrings.xml") {
        Some(member) => Some(member.bytes(LIMIT)?),
        None => None,
    };
    let workbook = match find(&members, "xl/workbook.xml") {
        Some(member) => member.bytes(LIMIT)?,
        None => Vec::new(),
    };
    let mut book = Book::new(
        sheets.sheets.iter().map(|(name, _)| name.clone()).collect(),
        shared.as_deref().map(Strings::read),
        now,
        sheets.from_1904,
    );
    for (name, sheet, text) in names(&workbook) {
        book.name(&name, sheet, &text);
    }
    let mut entries: Vec<Vec<Entry>> = Vec::new();
    let mut total = 0;
    for (number, (name, path)) in sheets.sheets.iter().enumerate() {
        let member = find(&members, path)
            .ok_or_else(|| Error::new(format!("the sheet {name} is not in the file")))?;
        // A sheet of charts has no cells.
        let part = member.bytes(LIMIT)?;
        entries.push(load(
            &mut book,
            number as u32,
            name,
            &part,
            check,
            &mut total,
        )?);
    }
    book.compute()?;

    // What was computed, and what was not, with the reasons.
    let (mut computed, mut depending) = (0usize, 0usize);
    let mut failed: Vec<String> = Vec::new();
    let mut differing: Vec<String> = Vec::new();
    let (mut compared, mut without) = (0usize, 0usize);
    for (number, list) in entries.iter().enumerate() {
        let sheet_name = &sheets.sheets[number].0;
        for entry in list {
            let shown = book.shown(number as u32, entry.cell);
            let named = || {
                let (row, col) = book.place(number as u32, entry.cell);
                format!("{sheet_name}!{}", name_of(row, col))
            };
            match &shown {
                Shown::Nothing(None) => depending += 1,
                Shown::Nothing(Some(why)) => {
                    if failed.len() < 12 {
                        failed.push(format!("{}: {why}", named()));
                    } else {
                        failed.push(String::new());
                    }
                }
                _ => {
                    computed += 1;
                    let Some(stored) = entry.stored else {
                        without += usize::from(check);
                        continue;
                    };
                    compared += 1;
                    let (same, had) = match (&shown, stored) {
                        (Shown::Number(n), Held::Number(m)) => (
                            (n - m).abs() <= 1e-9 * n.abs().max(m.abs()).max(1e-3),
                            general(m),
                        ),
                        (Shown::Truth(a), Held::Truth(b)) => {
                            (*a == b, if b { "TRUE" } else { "FALSE" }.to_string())
                        }
                        (Shown::Fault(a), Held::Fault(b)) => (*a == b, b.text().to_string()),
                        (Shown::Text(a), held @ (Held::Text(_) | Held::Shared(_))) => {
                            let b = book.text_of(held);
                            (**a == *b, format!("\"{b}\""))
                        }
                        (Shown::Text(a), Held::Empty) => (a.is_empty(), "nothing".to_string()),
                        (_, Held::Number(m)) => (false, general(m)),
                        (_, Held::Truth(b)) => {
                            (false, if b { "TRUE" } else { "FALSE" }.to_string())
                        }
                        (_, Held::Fault(b)) => (false, b.text().to_string()),
                        (_, held @ (Held::Text(_) | Held::Shared(_))) => {
                            (false, format!("\"{}\"", book.text_of(held)))
                        }
                        _ => (false, "nothing".to_string()),
                    };
                    if !same {
                        if differing.len() < 20 {
                            differing.push(format!(
                                "{}: computed {}, the file has {had}",
                                named(),
                                show(&shown)
                            ));
                        } else {
                            differing.push(String::new());
                        }
                    }
                }
            }
        }
    }
    let with_formulas = entries.iter().filter(|list| !list.is_empty()).count();
    let mut report = String::new();
    let lines = |report: &mut String, all: &[String]| {
        let shown = all.iter().filter(|line| !line.is_empty()).count();
        for line in all.iter().filter(|line| !line.is_empty()) {
            report.push_str(&format!("  {line}\n"));
        }
        if all.len() > shown {
            report.push_str(&format!("  and {} more\n", all.len() - shown));
        }
    };
    if !failed.is_empty() {
        report.push_str(&format!(
            "not computed: {} formulas, and {depending} that use them; they have no value in the result\n",
            failed.len()
        ));
        lines(&mut report, &failed);
    }
    // A reader of the output that went away is an error of its own, which
    // `finish` knows.
    let mut out = std::io::stdout().lock();
    if check {
        if by_libreoffice {
            writeln!(out, "{WRITTEN}")?;
        }
        if differing.is_empty() {
            writeln!(
                out,
                "checked {compared} formulas in {with_formulas} sheets{rules}: all as the file has them{}",
                if without > 0 {
                    format!("; {without} have no result in the file")
                } else {
                    String::new()
                }
            )?;
        } else {
            writeln!(
                out,
                "checked {compared} formulas in {with_formulas} sheets{rules}: {} differ from the file",
                differing.len()
            )?;
            let mut differences = String::new();
            lines(&mut differences, &differing);
            out.write_all(differences.as_bytes())?;
        }
        out.write_all(report.as_bytes())?;
        return if differing.is_empty() {
            Ok(())
        } else {
            Err(Error::new("results differ from those in the file"))
        };
    }

    let mut archive = zip::Writer::default();
    for member in &members {
        let name = String::from_utf8_lossy(member.name).into_owned();
        let sheet = sheets.sheets.iter().position(|(_, path)| *path == name);
        match sheet {
            Some(number) if !entries[number].is_empty() => {
                let part = member.bytes(LIMIT)?;
                archive.begin(&name)?;
                rewrite(
                    &book,
                    number as u32,
                    &sheets.sheets[number].0,
                    &part,
                    &entries[number],
                    &mut archive,
                )?;
                archive.end()?;
            }
            _ if name == "xl/workbook.xml" && !failed.is_empty() => {
                archive.put(member, &computed_on_load(member.bytes(LIMIT)?))?;
            }
            _ => archive.copy(member)?,
        }
    }
    let written = archive.finish()?;
    std::fs::write(files[1], written).map_err(|e| Error::new(format!("{}: {e}", files[1])))?;
    writeln!(
        out,
        "computed {computed} formulas in {with_formulas} sheets{rules}"
    )?;
    out.write_all(report.as_bytes())?;
    if by_libreoffice {
        writeln!(out, "{WRITTEN}")?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("xlsxcalc", USAGE, run(&args))
}
