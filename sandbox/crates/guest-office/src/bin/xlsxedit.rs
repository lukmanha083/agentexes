//! `xlsxedit`: changes cells of an Excel workbook (`.xlsx`) and keeps the
//! rest of it.
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.18).
//!
//! ```text
//! xlsxedit IN OUT [--sheet NAME] [--formulas] [--keep-results] [--header]
//!          [CELL=VALUE]... [--values FILE] [--column LETTER FILE]
//!          [--rows FILE.csv [--extend]] [--style RANGE=PROPERTIES]...
//!          [--merge RANGE]...
//!          [--add-sheet NAME FILE.csv]... [--rename-sheet OLD NEW]...
//!          [--delete-sheet NAME]... [--sort COLUMN[:desc]]...
//!          [--insert-rows FIRST[:LAST]] [--delete-rows FIRST[:LAST]]
//!          [--when RANGE CONDITION LOOK]... [--chart SPEC]...
//! ```
//!
//! `B7=12.5` sets a cell of the sheet `--sheet` names (a name or a number
//! from 1; the first sheet without it); `B7=` empties it. `--values FILE`
//! reads such a line for each cell. `--column D FILE` writes the lines of
//! FILE into column D from row 1 down: a new column, or one written over.
//! `--rows FILE.csv` adds the rows of a CSV file below the last row.
//! With `--extend`, what ended at the last row the sheet had takes the new
//! rows in: the ranges of formulas on every sheet (`SUM(B2:B9)`), of
//! charts, of named ranges, of rules for a look or for what a cell may
//! hold, and of the filter. Excel does not do that for rows typed below a
//! range; it is for a sheet whose last row is data, not a total.
//! `--add-sheet NAME FILE.csv` adds a sheet, as `csv2xlsx` would write it.
//!
//! A value is a number, a date, `TRUE` or `FALSE`, or text, as `csv2xlsx`
//! reads a field; with `--formulas`, a value that begins with `=` is a
//! formula. A cell that is written over keeps its format.
//!
//! `--style RANGE=PROPERTIES` gives cells of the sheet a look, with the
//! ranges and properties of `csv2xlsx`: `A1:E1=bold,fill=DDEBF7`,
//! `C=format=#,##0.00`. A cell keeps of its own look what the properties
//! do not say: a bold cell that gets a fill is bold with a fill. A range of
//! cells (`A1:E9`) is given the look whole, also where the sheet has no
//! cell; of a whole column or row (`C`, `2:3`) the cells the sheet has, and
//! those this command writes. `--merge A1:D1` shows cells as one; a range
//! that shares a cell with a merged one of the sheet is refused.
//!
//! `--rename-sheet OLD NEW` gives a sheet another name, if no formula,
//! chart or named range of the workbook names it; otherwise it is refused,
//! because those would then point at a sheet that is not there.
//!
//! `--delete-sheet NAME` takes a sheet out, under the same condition, and
//! if the sheet has no chart, picture, table or comments of its own.
//!
//! `--sort C` puts the rows of the sheet in the order of column C, the
//! smallest first, `--sort C:desc` the largest first; a second `--sort`
//! decides between rows the first leaves equal. With `--header` the first
//! row stays. Numbers come before texts, texts are compared without regard
//! to capitals, and rows with nothing in the column come last. A sheet with
//! formulas, merged cells, links or comments, or one that a formula, a
//! named range or a table of the workbook names, is refused: its cells
//! would no longer be where the formula expects them. A chart shows the
//! cells of its range in their new order. `--sort` goes in a command of its own,
//! because every cell has another place afterwards.
//!
//! `--insert-rows 5:7` puts three empty rows where the rows 5 to 7 are,
//! which go down with all below them; `--delete-rows 5:7` takes those rows
//! out, and the rows below come up. Every reference to a cell that has
//! another row afterwards is written anew, as Excel does it: in the
//! formulas of all sheets, in named ranges, merged cells, rules for a look
//! or for what a cell may hold, links and the range of a filter. A range
//! that rows are put into grows (`SUM(B2:B9)` is `SUM(B2:B12)`), one that
//! loses rows shrinks, and a reference to nothing but deleted rows is
//! `#REF!`, which the output counts. New rows have the look of the row
//! above them. The charts of the workbook show the ranges as they are
//! afterwards, and charts and pictures on the sheet move with its rows. A
//! sheet with a table, comments, page breaks or an array formula across
//! the place, or one a table or a pivot table names, is refused. In a
//! command of its own, one a command.
//!
//! `--when RANGE CONDITION LOOK` and `--chart SPEC` add conditional
//! formats and charts to the sheet, as `csv2xlsx` writes them into a new
//! workbook, after those the sheet has; with `--header` the first row
//! names the series of a chart. In a command of their own.
//!
//! Everything else of the workbook is as it was: the other cells and
//! sheets, formats, widths, charts, images. One thing is taken out when a
//! value changes: the results the file kept of its formulas, on every
//! sheet, because they were computed from the cells as they were. The spreadsheet program computes
//! them when it opens the file; until then a formula has no value, also for
//! `xlsx2csv`. `--keep-results` leaves the old results in.
//!
//! Two things are refused, and nothing is written then: a value for a cell
//! that an array formula over several cells fills, which belongs to that
//! formula; and a change to a sheet whose elements are written with a
//! prefix (`<x:c>`), or a `--style` for a workbook whose styles are.

use std::io::Write;
use std::process::ExitCode;

use guest_office::adorn::{adorn, packaged};
use guest_office::book::{self, Book};
use guest_office::chart::Chart;
use guest_office::look::{Look, Range};
use guest_office::restyle::{Restyle, StyleSheet};
use guest_office::rows::{Change, Shift};
use guest_office::sheet::{
    COLUMNS, Extras, Kind, Options, ROWS, Records, Styles, cell, column, escaped, push_number,
    sheet, sheet_name,
};
use guest_office::sorted::{By, Strings, sorted};
use guest_office::when::When;
use guest_office::xml::{attribute, attributes, next_tag};
use guest_office::{Error, find, finish, resolved, zip};

const USAGE: &str = "usage: xlsxedit IN OUT [--sheet NAME] [--formulas] [--keep-results] [--header] [CELL=VALUE]... [--values FILE] [--column LETTER FILE] [--rows FILE.csv [--extend]] [--style RANGE=PROPERTIES]... [--merge RANGE]... [--add-sheet NAME FILE.csv]... [--rename-sheet OLD NEW]... [--delete-sheet NAME]... [--sort COLUMN[:desc]]... [--insert-rows FIRST[:LAST]] [--delete-rows FIRST[:LAST]] [--when RANGE CONDITION LOOK]... [--chart SPEC]...";

/// No sheet is read beyond this: it is in memory whole, and a sandbox has 48 MiB.
const LIMIT: usize = 24 << 20;
/// A style for a range of cells makes at most so many cells the sheet did not have.
const MADE: usize = 50_000;
/// The rows one command puts into a sheet at most.
const NEW_ROWS: usize = 10_000;
/// What follows the merged ranges in a sheet, if it is there.
const AFTER_MERGES: [&[u8]; 22] = [
    b"phoneticPr",
    b"conditionalFormatting",
    b"dataValidations",
    b"hyperlinks",
    b"printOptions",
    b"pageMargins",
    b"pageSetup",
    b"headerFooter",
    b"rowBreaks",
    b"colBreaks",
    b"customProperties",
    b"cellWatches",
    b"ignoredErrors",
    b"smartTags",
    b"drawing",
    b"legacyDrawing",
    b"legacyDrawingHF",
    b"picture",
    b"oleObjects",
    b"controls",
    b"webPublishItems",
    b"tableParts",
];
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// The row and the column, from 0, that a reference names (`B7`).
fn place(reference: &[u8]) -> Option<(usize, usize)> {
    let letters = reference
        .iter()
        .take_while(|b| b.is_ascii_alphabetic())
        .count();
    if letters == 0 || letters > 3 || letters == reference.len() {
        return None;
    }
    let column = reference[..letters].iter().fold(0usize, |n, b| {
        n * 26 + usize::from(b.to_ascii_uppercase() - b'A') + 1
    });
    let digits = &reference[letters..];
    if digits.len() > 7 || digits[0] == b'0' || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let row = digits
        .iter()
        .fold(0usize, |n, b| n * 10 + usize::from(b - b'0'));
    (row <= ROWS && column <= COLUMNS).then(|| (row - 1, column - 1))
}

fn reference(row: usize, col: usize, out: &mut Vec<u8>) {
    let (letters, count) = column(col);
    out.clear();
    out.extend_from_slice(&letters[..count]);
    push_number(row + 1, out);
}

/// What is to be done to one sheet.
struct Edits<'a> {
    /// The cells to set, in the order of the sheet: row, column, value. One
    /// without a value is only to be there, for its look.
    cells: Vec<(usize, usize, Option<Vec<u8>>)>,
    next: usize,
    /// Rows of CSV to add below the last row.
    rows: Option<&'a [u8]>,
    options: Options,
    /// The looks asked for, and the styles of the workbook.
    looks: Restyle,
    /// Ranges to show as one cell, and whether the sheet has them yet.
    merges: Vec<(Range, String)>,
    merged: bool,
    changed: usize,
    appended: usize,
    /// The row, from 1, of the first row that was added below the sheet.
    first_appended: usize,
    formula: bool,
}

impl Edits<'_> {
    /// Writes a cell the sheet did not have.
    fn fresh(&mut self, row: usize, col: usize, value: &[u8], name: &[u8], out: &mut Vec<u8>) {
        let (styles, looks) = (self.options.styles, &mut self.looks);
        // The style for what the value is, with the look asked for its place.
        let mut pick = |kind: Kind| match styles.pick(kind) {
            Some(base) => Some(looks.of(base, row, col).unwrap_or(base)),
            None if kind == Kind::Plain => looks.of(0, row, col),
            None => None,
        };
        let formula = cell(value, name, false, None, self.options, &mut pick, out);
        self.formula |= formula;
    }

    /// Writes the cell for `value`; `kept` is the style of the cell it replaces.
    fn write(
        &mut self,
        row: usize,
        col: usize,
        value: Option<&[u8]>,
        kept: Option<&[u8]>,
        out: &mut Vec<u8>,
    ) {
        let mut name = Vec::with_capacity(10);
        reference(row, col, &mut name);
        self.changed += usize::from(value.is_some());
        let value = value.unwrap_or_default();
        let kept = kept.and_then(|s| std::str::from_utf8(s).ok()?.parse::<u32>().ok());
        if kept.is_none() && !value.is_empty() {
            return self.fresh(row, col, value, &name, out);
        }
        let style = self.looks.of(kept.unwrap_or(0), row, col).or(kept);
        let Some(style) = style else {
            return;
        };
        let text = style.to_string();
        if value.is_empty() {
            // An emptied cell keeps its format.
            out.extend_from_slice(b"<c r=\"");
            out.extend_from_slice(&name);
            out.extend_from_slice(b"\" s=\"");
            out.extend_from_slice(text.as_bytes());
            out.extend_from_slice(b"\"/>");
            return;
        }
        let kept = Some((text.as_bytes(), self.looks.is_date(style)));
        let formula = cell(value, &name, false, kept, self.options, &mut |_| None, out);
        self.formula |= formula;
    }

    /// Writes the merged ranges that are asked for.
    fn merge(&mut self, out: &mut Vec<u8>) {
        for (_, range) in &self.merges {
            out.extend_from_slice(b"<mergeCell ref=\"");
            out.extend_from_slice(range.as_bytes());
            out.extend_from_slice(b"\"/>");
        }
        self.merged = true;
    }

    /// Writes the cells that are to be set in `row` before `col`.
    fn before(&mut self, row: usize, col: usize, out: &mut Vec<u8>) {
        while let Some((r, c, _)) = self.cells.get(self.next) {
            if (*r, *c) >= (row, col) {
                break;
            }
            let (r, c, value) = std::mem::take(&mut self.cells[self.next]);
            self.next += 1;
            self.write(r, c, value.as_deref(), None, out);
        }
    }

    /// Writes the rows that are to be set before `row`, which the sheet does not have.
    fn rows_before(&mut self, row: usize, out: &mut Vec<u8>) {
        while let Some(&(r, _, _)) = self.cells.get(self.next).filter(|(r, _, _)| *r < row) {
            out.extend_from_slice(b"<row r=\"");
            push_number(r + 1, out);
            out.extend_from_slice(b"\">");
            self.before(r, usize::MAX, out);
            out.extend_from_slice(b"</row>");
        }
    }

    /// The value to set at this place, if there is one.
    fn at(&mut self, row: usize, col: usize) -> Option<Vec<u8>> {
        let (r, c, _) = self.cells.get(self.next)?;
        if (*r, *c) != (row, col) {
            return None;
        }
        self.next += 1;
        std::mem::take(&mut self.cells[self.next - 1].2)
    }

    /// What follows the last row of the sheet, whose number from 0 is
    /// below `after`: the rows still to set, and the rows of CSV.
    fn end(
        &mut self,
        mut after: usize,
        archive: &mut zip::Writer,
        out: &mut Vec<u8>,
    ) -> Result<(), Error> {
        if let Some(&(last, _, _)) = self.cells.last() {
            after = after.max(last + 1);
        }
        self.rows_before(usize::MAX, out);
        let Some(data) = self.rows else {
            return Ok(());
        };
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
        let mut records = Records {
            data,
            at: 0,
            delimiter: self.options.delimiter,
        };
        let (mut text, mut fields, mut name) = (Vec::new(), Vec::new(), Vec::new());
        while records.next(&mut text, &mut fields) {
            if after >= ROWS || fields.len() > COLUMNS {
                return Err(Error::new(format!(
                    "a sheet has at most {ROWS} rows and {COLUMNS} columns"
                )));
            }
            out.extend_from_slice(b"<row r=\"");
            push_number(after + 1, out);
            out.extend_from_slice(b"\">");
            for (i, &(from, to)) in fields.iter().enumerate() {
                reference(after, i, &mut name);
                self.fresh(after, i, &text[from..to], &name, out);
            }
            out.extend_from_slice(b"</row>");
            after += 1;
            if self.appended == 0 {
                // `after` is already past the row that was written.
                self.first_appended = after;
            }
            self.appended += 1;
            hand_on(archive, out);
        }
        Ok(())
    }
}

/// Hands what `out` holds to the member of `archive` that is being written.
fn hand_on(archive: &mut zip::Writer, out: &mut Vec<u8>) {
    if out.len() >= 1 << 16 {
        if let Some(buffer) = archive.buffer() {
            buffer.append(out);
        }
        archive.flush();
    }
}

/// Writes the sheet `part` to the member of `archive` that was begun, with
/// the changes of `edits`, and without the results of formulas if
/// `drop_results`.
fn rewrite(
    part: &[u8],
    mut edits: Option<&mut Edits>,
    drop_results: bool,
    archive: &mut zip::Writer,
) -> Result<(), Error> {
    let mut out: Vec<u8> = Vec::with_capacity(1 << 17);
    // Up to here `part` was written or left out.
    let mut done = 0;
    let (mut row, mut next_row, mut col, mut next_col) = (0usize, 0usize, 0usize, 0usize);
    let (mut in_data, mut seen_data) = (false, false);
    // The cell that is open: the value that replaces it and its style,
    // whether it holds a formula, and where its result is.
    let mut replacing: Option<(Vec<u8>, Option<&[u8]>)> = None;
    let (mut formula, mut origin, mut result): (bool, bool, Option<(usize, usize)>) =
        (false, false, None);
    let mut result_from = 0;
    // The ranges that array formulas and tables of data fill.
    let mut filled: Vec<Range> = Vec::new();
    let mut at = 0;
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        // What is written here has no prefix: beside `<x:v>` and before
        // `</x:row>` it would not be XML. Only the sheet's own elements are
        // asked: the place of a control, after the cells, has an `xdr:row`.
        if edits.is_some()
            && (if in_data {
                matches!(tag.name, b"row" | b"c")
            } else {
                !seen_data && matches!(tag.name, b"worksheet" | b"sheetData")
            })
            && tag.to - tag.from
                != tag.name.len() + tag.attributes.len() + 2 + usize::from(tag.closing || tag.empty)
        {
            return Err(Error::new(
                "the sheet's elements are written with a prefix (as <x:c>), which xlsxedit does not write; nothing was written",
            ));
        }
        match (tag.name, tag.closing) {
            (b"sheetData", false) => {
                in_data = true;
                seen_data = true;
                if tag.empty
                    && let Some(edits) = edits.as_deref_mut()
                {
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.to;
                    out.extend_from_slice(b"<sheetData>");
                    edits.end(0, archive, &mut out)?;
                    out.extend_from_slice(b"</sheetData>");
                    in_data = false;
                }
            }
            (b"sheetData", true) => {
                in_data = false;
                if let Some(edits) = edits.as_deref_mut() {
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.from;
                    edits.end(next_row, archive, &mut out)?;
                }
            }
            // The extent of the sheet, which is no longer true and is not needed.
            (b"dimension", false) if edits.is_some() && tag.empty => {
                out.extend_from_slice(&part[done..tag.from]);
                done = tag.to;
            }
            (b"row", false) if in_data => {
                row = attribute(tag.attributes, b"r")
                    .and_then(|r| {
                        std::str::from_utf8(r)
                            .ok()?
                            .parse::<usize>()
                            .ok()?
                            .checked_sub(1)
                    })
                    .unwrap_or(next_row);
                next_row = row + 1;
                // Rows come in their order: a range that ended is asked no more.
                filled.retain(|range| !range.above(row));
                next_col = 0;
                if let Some(edits) = edits.as_deref_mut() {
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.from;
                    edits.rows_before(row, &mut out);
                    if tag.empty
                        && edits
                            .cells
                            .get(edits.next)
                            .is_some_and(|(r, _, _)| *r == row)
                    {
                        // A row without cells gets some.
                        out.extend_from_slice(&part[tag.from..tag.to - 2]);
                        out.push(b'>');
                        edits.before(row, usize::MAX, &mut out);
                        out.extend_from_slice(b"</row>");
                        done = tag.to;
                    }
                }
            }
            (b"row", true) if in_data => {
                if let Some(edits) = edits.as_deref_mut() {
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.from;
                    edits.before(row, usize::MAX, &mut out);
                }
            }
            (b"c", false) if in_data => {
                col = attribute(tag.attributes, b"r")
                    .and_then(place)
                    .map_or(next_col, |(_, c)| c);
                next_col = col + 1;
                (formula, origin, result) = (false, false, None);
                if let Some(edits) = edits.as_deref_mut() {
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.from;
                    edits.before(row, col, &mut out);
                    if let Some(value) = edits.at(row, col) {
                        let style = attribute(tag.attributes, b"s");
                        if tag.empty {
                            edits.write(row, col, Some(&value), style, &mut out);
                            done = tag.to;
                        } else {
                            replacing = Some((value, style));
                        }
                    } else if let Some(style) = edits
                        .looks
                        .covers(row, col)
                        .then(|| number(attribute(tag.attributes, b"s")))
                        .and_then(|base| edits.looks.of(base, row, col))
                    {
                        // The cell as it is, in another style.
                        out.extend_from_slice(b"<c");
                        for (key, value) in attributes(tag.attributes) {
                            if key != b"s" && !value.contains(&b'"') {
                                out.push(b' ');
                                out.extend_from_slice(key);
                                out.extend_from_slice(b"=\"");
                                out.extend_from_slice(value);
                                out.push(b'"');
                            }
                        }
                        out.extend_from_slice(b" s=\"");
                        push_number(style as usize, &mut out);
                        out.push(b'"');
                        out.extend_from_slice(if tag.empty { b"/>" } else { b">" });
                        done = tag.to;
                    }
                }
            }
            (b"c", true) if in_data => {
                if let Some((value, style)) = replacing.take() {
                    if origin {
                        let mut name = Vec::new();
                        reference(row, col, &mut name);
                        return Err(Error::new(format!(
                            "{}: other cells take their formula from this one; it cannot be written over",
                            String::from_utf8_lossy(&name)
                        )));
                    }
                    if let Some(edits) = edits.as_deref_mut() {
                        edits.write(row, col, Some(&value), style, &mut out);
                    }
                    done = tag.to;
                } else if let (true, Some((from, to))) = (drop_results, result)
                    && from >= done
                    && (formula || filled.iter().any(|range| range.has(row, col)))
                {
                    // (A result that comes before what was written already
                    // is of a sheet that is not as a sheet is.)
                    out.extend_from_slice(&part[done..from]);
                    done = to;
                }
            }
            (b"f", false) if in_data => {
                formula = true;
                let reach = attribute(tag.attributes, b"ref");
                let kind = attribute(tag.attributes, b"t");
                origin = kind == Some(b"shared") && reach.is_some();
                // The cells an array formula or a table of data fills hold
                // results of it and nothing of their own.
                let range = reach
                    .filter(|_| matches!(kind, Some(b"array" | b"dataTable")))
                    .and_then(|reach| Range::parse(std::str::from_utf8(reach).ok()?))
                    .filter(|range| {
                        let ((top, bottom), (left, right)) = range.ends();
                        range.is_cells() && (top, left) != (bottom, right)
                    });
                if let Some(range) = range {
                    origin = true;
                    let ((_, last), _) = range.ends();
                    let part_of = edits.as_deref().and_then(|edits| {
                        edits.cells[edits.next..]
                            .iter()
                            .take_while(|(r, _, _)| *r <= last)
                            .find(|(r, c, value)| value.is_some() && range.has(*r, *c))
                    });
                    if let Some(&(r, c, _)) = part_of {
                        let mut name = Vec::new();
                        reference(r, c, &mut name);
                        return Err(Error::new(format!(
                            "{} is a cell of the array formula of {}; it cannot be written over on its own",
                            String::from_utf8_lossy(&name),
                            String::from_utf8_lossy(reach.unwrap_or_default())
                        )));
                    }
                    filled.push(range);
                }
            }
            (b"v", false) if in_data && !tag.empty => result_from = tag.from,
            (b"v", true) if in_data => result = Some((result_from, tag.to)),
            (name, closing) if !in_data => {
                if let Some(edits) = edits.as_deref_mut().filter(|e| !e.merges.is_empty()) {
                    match (name, closing) {
                        (b"mergeCells", false) => {
                            out.extend_from_slice(&part[done..tag.from]);
                            done = tag.to;
                            // Without the number of ranges, which need not be said.
                            out.extend_from_slice(b"<mergeCells>");
                            if tag.empty {
                                edits.merge(&mut out);
                                out.extend_from_slice(b"</mergeCells>");
                            }
                        }
                        (b"mergeCell", false) => {
                            let there = attribute(tag.attributes, b"ref").unwrap_or_default();
                            let there = String::from_utf8_lossy(there).into_owned();
                            let range = Range::parse(&there);
                            if let Some((_, new)) = edits
                                .merges
                                .iter()
                                .find(|(new, _)| range.is_some_and(|r| r.overlaps(new)))
                            {
                                return Err(Error::new(format!(
                                    "{new} cannot be merged: {there} is merged already and shares cells with it"
                                )));
                            }
                        }
                        (b"mergeCells", true) if !edits.merged => {
                            out.extend_from_slice(&part[done..tag.from]);
                            done = tag.from;
                            edits.merge(&mut out);
                        }
                        (name, closing)
                            if seen_data
                                && !edits.merged
                                && (closing && name == b"worksheet"
                                    || !closing && AFTER_MERGES.contains(&name)) =>
                        {
                            out.extend_from_slice(&part[done..tag.from]);
                            done = tag.from;
                            out.extend_from_slice(b"<mergeCells>");
                            edits.merge(&mut out);
                            out.extend_from_slice(b"</mergeCells>");
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        hand_on(archive, &mut out);
    }
    // No tag was found, and yet one begins: a comment or a quoted value
    // without an end, behind which the rest of the sheet was not read.
    if part[at..].contains(&b'<') {
        return Err(Error::new(
            "the XML of the sheet ends inside a tag, a comment or a quoted value; nothing was written",
        ));
    }
    out.extend_from_slice(&part[done..]);
    if let Some(buffer) = archive.buffer() {
        buffer.append(&mut out);
    }
    Ok(())
}

/// `xml` without the elements `<tag …/>` that mention `word`.
fn without(xml: &[u8], element: &[u8], word: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(xml.len());
    let (mut at, mut done) = (0, 0);
    while let Some(tag) = next_tag(xml, at) {
        at = tag.to;
        let text = &xml[tag.from..tag.to];
        if tag.name == element && tag.empty && text.windows(word.len()).any(|w| w == word) {
            out.extend_from_slice(&xml[done..tag.from]);
            done = tag.to;
        }
    }
    out.extend_from_slice(&xml[done..]);
    out
}

/// `xml` with `added` put before the first of `marks` that it has; `None`
/// if it has none of them.
fn inserted(xml: &[u8], marks: &[&str], added: &str) -> Option<Vec<u8>> {
    let at = marks
        .iter()
        .find_map(|mark| xml.windows(mark.len()).position(|w| w == mark.as_bytes()))?;
    let mut out = Vec::with_capacity(xml.len() + added.len());
    out.extend_from_slice(&xml[..at]);
    out.extend_from_slice(added.as_bytes());
    out.extend_from_slice(&xml[at..]);
    Some(out)
}

fn number(value: Option<&[u8]>) -> u32 {
    value
        .and_then(|v| std::str::from_utf8(v).ok()?.parse().ok())
        .unwrap_or(0)
}

/// The ways a formula in a part may write the name of a sheet, which is
/// given as XML holds it: as it is, and with an apostrophe twice, as it
/// stands between apostrophes (`'Bob''s'!A1`).
fn forms(name: &[u8]) -> Vec<Vec<u8>> {
    let plain = String::from_utf8_lossy(name).replace("&apos;", "'");
    let mut all = vec![name.to_vec()];
    if plain.contains('\'') {
        all.push(plain.replace('\'', "''").into_bytes());
        all.push(plain.replace('\'', "&apos;&apos;").into_bytes());
    }
    all
}

/// A byte of a sheet's name that is written without apostrophes.
fn of_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b >= 0x80
}

/// Whether `xml` refers to cells of the sheet at `at` of `sheets`, whose
/// names are given as XML holds them: as `Name!A1` or `'Name'!A1` does, or
/// as an end of a range of sheets (`Name:Last!A1`); with `between` also as
/// a sheet inside such a range.
fn names_sheet(xml: &[u8], sheets: &[Vec<u8>], at: usize, between: bool) -> bool {
    let Some(name) = sheets.get(at).filter(|name| !name.is_empty()) else {
        return false;
    };
    let quote = |text: &[u8]| text.ends_with(b"'") || text.ends_with(b"&apos;");
    for name in forms(name) {
        let mut seek = 0;
        while let Some(i) = xml[seek..]
            .windows(name.len())
            .position(|w| w.eq_ignore_ascii_case(&name))
        {
            let (from, to) = (seek + i, seek + i + name.len());
            let after = &xml[to..];
            // A longer name that ends like this one is another sheet.
            let begins = !from.checked_sub(1).is_some_and(|b| of_name(xml[b]));
            if (after.starts_with(b"!") && begins)
                || (after.starts_with(b"'!") || after.starts_with(b"&apos;!"))
            {
                return true;
            }
            seek = from + 1;
        }
    }
    // Ranges of sheets: what stands before a `!` ends with `First:Last`.
    if !xml.contains(&b':') {
        return false;
    }
    let all: Vec<Vec<Vec<u8>>> = sheets.iter().map(|name| forms(name)).collect();
    let mut from = 0;
    while let Some(i) = xml[from..].iter().position(|&b| b == b'!') {
        let end = from + i;
        from = end + 1;
        // Two names of 31 characters, each at most `&apos;&apos;`.
        let mut before = &xml[end.saturating_sub(800)..end];
        let quoted = quote(before);
        if quoted {
            let closing = if before.ends_with(b"'") { 1 } else { 6 };
            before = &before[..before.len() - closing];
        }
        let Some(colon) = before.iter().rposition(|&b| b == b':') else {
            continue;
        };
        let (first, last) = (&before[..colon], &before[colon + 1..]);
        let same =
            |forms: &[Vec<u8>], text: &[u8]| forms.iter().any(|f| f.eq_ignore_ascii_case(text));
        let Some(last) = all.iter().position(|forms| same(forms, last)) else {
            continue;
        };
        for (i, forms) in all.iter().enumerate() {
            let ends = forms.iter().any(|form| {
                let Some(rest) = first.len().checked_sub(form.len()) else {
                    return false;
                };
                first[rest..].eq_ignore_ascii_case(form)
                    && !form.is_empty()
                    && if quoted {
                        quote(&first[..rest])
                    } else {
                        !rest.checked_sub(1).is_some_and(|b| of_name(first[b]))
                    }
            });
            let (low, high) = (i.min(last), i.max(last));
            if ends && (at == i || at == last || (between && low < at && at < high)) {
                return true;
            }
        }
    }
    false
}

/// Whether the part is a chart: `xl/charts/chart7.xml`.
fn is_chart(part: &str) -> bool {
    part.strip_prefix("xl/charts/chart")
        .and_then(|rest| rest.strip_suffix(".xml"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// What a part leads to inside the file: the part that says so, and for
/// each the kind and the part.
fn leads(members: &[zip::Member], part: &str) -> Result<(String, Vec<(String, String)>), Error> {
    let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
    let own = format!("{folder}/_rels/{file}.rels");
    let mut all = Vec::new();
    if let Some(member) = find(members, &own) {
        let bytes = member.bytes(LIMIT)?;
        let mut at = 0;
        while let Some(tag) = next_tag(&bytes, at) {
            at = tag.to;
            if tag.name != b"Relationship"
                || tag.closing
                || attribute(tag.attributes, b"TargetMode") == Some(b"External")
            {
                continue;
            }
            let text = |name: &[u8]| {
                guest_office::text_of(attribute(tag.attributes, name).unwrap_or_default())
            };
            all.push((text(b"Type"), resolved(part, &text(b"Target"))));
        }
    }
    Ok((own, all))
}

/// The parts that go with the drawing `place` of a sheet that is deleted:
/// itself, its charts and what says how they look, and the pictures no
/// other part shows. `None` if the drawing holds anything else.
fn drawn(members: &[zip::Member], place: &str) -> Result<Option<Vec<String>>, Error> {
    let (own, held) = leads(members, place)?;
    let mut parts = vec![place.to_string()];
    for (kind, to) in held {
        if kind.ends_with("/chart") {
            let (links, looks) = leads(members, &to)?;
            for (kind, look) in looks {
                if !kind.ends_with("/chartStyle") && !kind.ends_with("/chartColorStyle") {
                    return Ok(None);
                }
                parts.push(look);
            }
            if find(members, &links).is_some() {
                parts.push(links);
            }
            parts.push(to);
        } else if kind.ends_with("/image") {
            let word = to.rsplit('/').next().unwrap_or_default().as_bytes();
            let mut shared = word.is_empty();
            for other in members {
                if other.name.ends_with(b".rels") && other.name != own.as_bytes() && !shared {
                    let bytes = other.bytes(LIMIT)?;
                    shared = bytes.windows(word.len()).any(|w| w == word);
                }
            }
            if !shared && !parts.contains(&to) {
                parts.push(to);
            }
        } else {
            return Ok(None);
        }
    }
    if find(members, &own).is_some() {
        parts.push(own);
    }
    Ok(Some(parts))
}

/// The part of the archive that names cells of the sheet at `at` of
/// `sheets` (see [`names_sheet`]), other than `own`, the sheet itself, and
/// those of `skip`.
fn named_in(
    members: &[zip::Member],
    sheets: &[Vec<u8>],
    at: usize,
    between: bool,
    own: &str,
    skip: &[&str],
) -> Result<Option<String>, Error> {
    let shown = sheets.get(at).map_or(&b""[..], Vec::as_slice);
    let source = [b"sheet=\"", shown, b"\""].concat();
    for member in members {
        let part = String::from_utf8_lossy(member.name);
        let read = part.starts_with("xl/")
            && part.ends_with(".xml")
            && part != own
            && !skip.contains(&&*part)
            && !["sharedStrings", "styles", "theme"]
                .iter()
                .any(|kind| part.contains(kind));
        if !read {
            continue;
        }
        let bytes = member.bytes(LIMIT)?;
        // A pivot table names the sheet its data are on by an attribute.
        let pivot = part.contains("pivotCache") && bytes.windows(source.len()).any(|w| w == source);
        if pivot || names_sheet(&bytes, sheets, at, between) {
            return Ok(Some(part.into_owned()));
        }
    }
    Ok(None)
}

/// The tag `text` with the number of its attribute `name` set to `value`.
fn with_number(text: &[u8], name: &str, value: usize) -> Vec<u8> {
    let pattern = format!(" {name}=\"");
    let Some(at) = text
        .windows(pattern.len())
        .position(|w| w == pattern.as_bytes())
    else {
        return text.to_vec();
    };
    let from = at + pattern.len();
    let digits = text[from..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    [
        &text[..from],
        value.to_string().as_bytes(),
        &text[from + digits..],
    ]
    .concat()
}

/// The workbook `part` without the sheets at the places `gone` (from 0, in
/// rising order): they leave its list, the names that belong to one of
/// them go, and what counts sheets counts anew.
fn without_sheets(part: &[u8], gone: &[usize]) -> Result<Vec<u8>, Error> {
    let cannot = || Error::new("the workbook's list of sheets cannot be changed");
    // The place a sheet has afterwards.
    let moved = |place: usize| place - gone.iter().filter(|&&g| g < place).count();
    let mut out = Vec::with_capacity(part.len());
    let (mut at, mut done, mut place, mut shown) = (0, 0, 0usize, 0usize);
    // Up to where a name that goes is left out.
    let mut skipping = false;
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        let number = |name: &[u8]| -> Option<usize> {
            std::str::from_utf8(attribute(tag.attributes, name)?)
                .ok()?
                .parse()
                .ok()
        };
        match tag.name {
            b"sheet" if !tag.closing => {
                if gone.contains(&place) {
                    if !tag.empty {
                        return Err(cannot());
                    }
                    out.extend_from_slice(&part[done..tag.from]);
                    done = tag.to;
                } else if !matches!(
                    attribute(tag.attributes, b"state"),
                    Some(b"hidden" | b"veryHidden")
                ) {
                    shown += 1;
                }
                place += 1;
            }
            b"definedName" if !tag.closing => {
                if let Some(of) = number(b"localSheetId") {
                    out.extend_from_slice(&part[done..tag.from]);
                    if gone.contains(&of) {
                        skipping = !tag.empty;
                    } else {
                        out.extend_from_slice(&with_number(
                            &part[tag.from..tag.to],
                            "localSheetId",
                            moved(of),
                        ));
                    }
                    done = tag.to;
                }
            }
            b"definedName" if skipping => {
                done = tag.to;
                skipping = false;
            }
            b"workbookView" if !tag.closing => {
                let mut text = part[tag.from..tag.to].to_vec();
                for name in ["activeTab", "firstSheet"] {
                    if let Some(of) = number(name.as_bytes()) {
                        text = with_number(&text, name, moved(of));
                    }
                }
                out.extend_from_slice(&part[done..tag.from]);
                out.extend_from_slice(&text);
                done = tag.to;
            }
            _ => {}
        }
    }
    if skipping {
        return Err(cannot());
    }
    out.extend_from_slice(&part[done..]);
    if shown == 0 {
        return Err(Error::new(
            "a workbook needs a sheet that is shown: the last one stays",
        ));
    }
    let left = place - gone.len();
    // A sheet that was the one in front and is gone: the last one is.
    let mut at = 0;
    while let Some(tag) = next_tag(&out, at) {
        at = tag.to;
        if tag.name == b"workbookView" {
            let active = attribute(tag.attributes, b"activeTab")
                .and_then(|v| std::str::from_utf8(v).ok()?.parse::<usize>().ok());
            if active.is_some_and(|a| a >= left) {
                let text = with_number(&out[tag.from..tag.to], "activeTab", left.saturating_sub(1));
                let (from, to) = (tag.from, tag.to);
                out.splice(from..to, text);
            }
            break;
        }
    }
    // A list of names needs a name.
    for empty in [&b"<definedNames></definedNames>"[..], b"<definedNames/>"] {
        if let Some(i) = out.windows(empty.len()).position(|w| w == empty) {
            out.drain(i..i + empty.len());
        }
    }
    Ok(out)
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
    let after = [
        "<oleSize",
        "<customWorkbookViews",
        "<pivotCaches",
        "<smartTagPr",
        "<smartTagTypes",
        "<webPublishing",
        "<fileRecoveryPr",
        "<webPublishObjects",
        "<extLst",
        "</workbook>",
    ];
    inserted(&part, &after, "<calcPr fullCalcOnLoad=\"1\"/>").unwrap_or(part)
}

fn run(args: &[String]) -> Result<(), Error> {
    let usage = || Error::new(USAGE);
    let [input, output, rest @ ..] = args else {
        return Err(usage());
    };
    if input.starts_with("--") || output.starts_with("--") {
        return Err(usage());
    }
    let read = |file: &str| std::fs::read(file).map_err(|e| Error::new(format!("{file}: {e}")));
    let (mut wanted, mut formulas, mut keep_results, mut header) = (None, false, false, false);
    let mut extend = false;
    type Cells = Vec<(usize, usize, Option<Vec<u8>>)>;
    let mut cells: Cells = Vec::new();
    let mut rules: Vec<(Range, Look)> = Vec::new();
    let mut merges: Vec<(Range, String)> = Vec::new();
    let set = |text: &[u8], cells: &mut Cells| -> Result<(), Error> {
        let bad = || {
            Error::new(format!(
                "\"{}\" is not CELL=VALUE, as in B7=12.5",
                String::from_utf8_lossy(&text[..text.len().min(40)])
            ))
        };
        let equals = text.iter().position(|&b| b == b'=').ok_or_else(bad)?;
        let (row, col) = place(&text[..equals]).ok_or_else(bad)?;
        cells.push((row, col, Some(text[equals + 1..].to_vec())));
        Ok(())
    };
    let mut rows: Option<Vec<u8>> = None;
    let mut added: Vec<(&str, Vec<u8>)> = Vec::new();
    let mut renames: Vec<(&str, &str)> = Vec::new();
    let mut deletes: Vec<&str> = Vec::new();
    let mut sorts: Vec<By> = Vec::new();
    let mut shift: Option<Change> = None;
    let mut whens: Vec<When> = Vec::new();
    let mut charts: Vec<Chart> = Vec::new();
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--formulas" => formulas = true,
            "--keep-results" => keep_results = true,
            "--extend" => extend = true,
            "--header" => header = true,
            "--sheet" => wanted = Some(rest.next().ok_or_else(usage)?.as_str()),
            "--values" => {
                let data = read(rest.next().ok_or_else(usage)?)?;
                for line in data.split(|&b| b == b'\n') {
                    let line = line.strip_suffix(b"\r").unwrap_or(line);
                    if !line.is_empty() {
                        set(line, &mut cells)?;
                    }
                }
            }
            "--column" => {
                let letter = rest.next().ok_or_else(usage)?;
                let (_, col) = place(format!("{letter}1").as_bytes())
                    .ok_or_else(|| Error::new(format!("\"{letter}\" is not a column, as D is")))?;
                let data = read(rest.next().ok_or_else(usage)?)?;
                let data = data.strip_suffix(b"\n").unwrap_or(&data);
                for (row, line) in data.split(|&b| b == b'\n').enumerate() {
                    if row >= ROWS {
                        return Err(Error::new(format!("a sheet has at most {ROWS} rows")));
                    }
                    let line = line.strip_suffix(b"\r").unwrap_or(line);
                    cells.push((row, col, Some(line.to_vec())));
                }
            }
            "--rows" => rows = Some(read(rest.next().ok_or_else(usage)?)?),
            "--style" => {
                let rule = rest.next().ok_or_else(usage)?;
                let parsed = rule
                    .split_once('=')
                    .and_then(|(range, look)| Some((Range::parse(range)?, look)));
                let (range, look) = parsed.ok_or_else(|| {
                    Error::new(format!(
                        "\"{rule}\" is not RANGE=PROPERTIES, as A1:E1=bold,fill=FFFF99 or C:D=format=#,##0.00"
                    ))
                })?;
                rules.push((range, Look::parse(look)?));
            }
            "--merge" => {
                let text = rest.next().ok_or_else(usage)?;
                let range = Range::parse(text)
                    .filter(|r| r.is_cells() && text.contains(':'))
                    .ok_or_else(|| {
                        Error::new(format!("\"{text}\" is not a range of cells, as A1:C1 is"))
                    })?;
                if let Some((_, other)) = merges.iter().find(|(other, _)| other.overlaps(&range)) {
                    return Err(Error::new(format!("{text} and {other} share cells")));
                }
                merges.push((range, text.to_ascii_uppercase()));
            }
            "--add-sheet" => {
                let name = rest.next().ok_or_else(usage)?.as_str();
                added.push((name, read(rest.next().ok_or_else(usage)?)?));
            }
            "--rename-sheet" => {
                let old = rest.next().ok_or_else(usage)?.as_str();
                renames.push((old, rest.next().ok_or_else(usage)?.as_str()));
            }
            "--delete-sheet" => deletes.push(rest.next().ok_or_else(usage)?.as_str()),
            "--sort" => {
                let text = rest.next().ok_or_else(usage)?;
                let (letter, descending) = match text.rsplit_once(':') {
                    Some((letter, how)) if how.eq_ignore_ascii_case("desc") => (letter, true),
                    Some((letter, how)) if how.eq_ignore_ascii_case("asc") => (letter, false),
                    Some(_) => ("", false),
                    None => (text.as_str(), false),
                };
                let (_, column) = place(format!("{letter}1").as_bytes()).ok_or_else(|| {
                    Error::new(format!(
                        "\"{text}\" is not a column to sort by, as C or C:desc is"
                    ))
                })?;
                sorts.push(By { column, descending });
            }
            "--insert-rows" | "--delete-rows" => {
                let text = rest.next().ok_or_else(usage)?;
                let (first, last) = text.split_once(':').unwrap_or((text, text));
                let row = |text: &str| {
                    text.parse::<usize>()
                        .ok()
                        .filter(|row| (1..=ROWS).contains(row) && !text.starts_with('0'))
                };
                let (Some(at), Some(last)) = (row(first), row(last)) else {
                    return Err(Error::new(format!(
                        "\"{text}\" is not a row or rows, as 5 or 5:7 is"
                    )));
                };
                if last < at {
                    return Err(Error::new(format!(
                        "\"{text}\": the first row comes after the last"
                    )));
                }
                let count = last - at + 1;
                if shift.is_some() {
                    return Err(Error::new(
                        "one --insert-rows or --delete-rows a command: the rows have other numbers afterwards",
                    ));
                }
                shift = Some(if arg == "--insert-rows" {
                    if count > NEW_ROWS {
                        return Err(Error::new(format!(
                            "more than {NEW_ROWS} new rows in one command"
                        )));
                    }
                    Change::Insert { at, count }
                } else {
                    Change::Delete { at, count }
                });
            }
            "--when" => {
                let range = rest.next().ok_or_else(usage)?;
                let condition = rest.next().ok_or_else(usage)?;
                let last = rest.next().ok_or_else(usage)?;
                whens.push(When::parse(range, condition, last)?);
            }
            "--chart" => charts.push(Chart::parse(rest.next().ok_or_else(usage)?)?),
            other if other.starts_with("--") => return Err(usage()),
            other => set(other.as_bytes(), &mut cells)?,
        }
    }
    if cells.is_empty()
        && rows.is_none()
        && added.is_empty()
        && rules.is_empty()
        && merges.is_empty()
        && renames.is_empty()
        && deletes.is_empty()
        && sorts.is_empty()
        && shift.is_none()
    {
        if whens.is_empty() && charts.is_empty() {
            return Err(usage());
        }
        // Conditional formats and charts are added to the parts as they
        // are: no cell changes, so every result stays.
        let (written, sheet) = adorn(&read(input)?, wanted, header, &whens, &charts)
            .map_err(|e| Error::new(format!("{input}: {}", e.message())))?;
        std::fs::write(output, written).map_err(|e| Error::new(format!("{output}: {e}")))?;
        writeln!(
            std::io::stdout().lock(),
            "added {} conditional formats and {} charts to the sheet \"{sheet}\"",
            whens.len(),
            charts.len()
        )?;
        return Ok(());
    }
    if !whens.is_empty() || !charts.is_empty() {
        return Err(Error::new(
            "--when and --chart go in a command of their own: change the cells first, then add them",
        ));
    }
    let changes = !(cells.is_empty() && rows.is_none() && rules.is_empty() && merges.is_empty());
    // The results of formulas are out of date only if a value changes: not
    // by a look, a name, a sheet less, or rows in another order, which is
    // refused where a formula could see it.
    let keep_results = keep_results
        || !(rows.is_some() || !added.is_empty() || !cells.is_empty() || shift.is_some());
    if shift.is_some()
        && (changes
            || !sorts.is_empty()
            || !added.is_empty()
            || !renames.is_empty()
            || !deletes.is_empty())
    {
        return Err(Error::new(
            "--insert-rows and --delete-rows go in a command of their own: the cells have other places afterwards",
        ));
    }
    if extend && (rows.is_none() || !renames.is_empty() || !deletes.is_empty()) {
        return Err(Error::new(
            "--extend is for --rows: what ended at the last row of the sheet takes the new rows in; not with --rename-sheet or --delete-sheet",
        ));
    }
    if !sorts.is_empty() && changes {
        return Err(Error::new(
            "--sort goes in a command of its own: every cell has another place afterwards",
        ));
    }
    if sorts.len() > 8 {
        return Err(Error::new("more than 8 --sort"));
    }
    if rules.len() > 64 {
        return Err(Error::new("more than 64 --style"));
    }
    // A range of cells gets its look whole: the cells the sheet does not
    // have are made. They come first, so that a value for one counts.
    let mut made: Cells = Vec::new();
    for (range, _) in rules.iter().filter(|(range, _)| range.is_cells()) {
        let ((first, last), (left, right)) = range.ends();
        if (last - first + 1).saturating_mul(right - left + 1) > MADE - made.len() {
            return Err(Error::new(format!(
                "--style for more than {MADE} cells: name whole columns or rows, as C or 2:3, for the cells the sheet has"
            )));
        }
        for row in first..=last {
            made.extend((left..=right).map(|col| (row, col, None)));
        }
    }
    made.append(&mut cells);
    let mut cells = made;
    // In the order of the sheet; of two values for a cell the later one counts.
    cells.reverse();
    cells.sort_by_key(|&(row, col, _)| (row, col));
    cells.dedup_by_key(|&mut (row, col, _)| (row, col));

    let data = read(input)?;
    let members = zip::members(&data)?;
    let not = || Error::new(format!("{input}: not a spreadsheet in the .xlsx format"));
    let workbook = Book::read(&members)?.ok_or_else(not)?;
    let index = workbook.pick(wanted).ok_or_else(|| {
        Error::new(format!(
            "{input}: there is no sheet \"{}\"; see xlsx2csv --sheets",
            wanted.unwrap_or_default()
        ))
    })?;
    let target = workbook.sheets[index].1.as_str();
    find(&members, target).ok_or_else(not)?;
    let dates = book::date_styles(&members)?;
    let mut styles = find(&members, "xl/styles.xml")
        .map(|m| m.bytes(LIMIT))
        .transpose()?
        .and_then(|styles| StyleSheet::read(styles, dates.clone()));
    if styles.is_none() && !rules.is_empty() {
        return Err(Error::new(format!(
            "{input}: the workbook has no styles that --style could add to, or writes them with a prefix (as <x:cellXfs>)"
        )));
    }
    // The formats 14 and 22 are a date and a date with a time, as the
    // reader's country writes them.
    let mut date_style = |format: u32| {
        styles.as_mut()?.add(&format!("<xf numFmtId=\"{format}\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>"), true)
    };
    let options = Options {
        header,
        formulas,
        all_text: false,
        delimiter: b',',
        styles: Styles {
            date: date_style(14),
            date_time: date_style(22),
            bold: None,
        },
    };
    let mut edits = Edits {
        cells,
        next: 0,
        rows: rows.as_deref(),
        options,
        looks: Restyle::new(rules, styles, dates),
        merges,
        merged: false,
        changed: 0,
        appended: 0,
        first_appended: 0,
        formula: false,
    };

    // The sheets to add: a name no sheet has, a member no member has.
    let mut names: Vec<String> = workbook
        .sheets
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    // The names of the sheets as XML holds them, to find them in the parts.
    let shown_names: Vec<Vec<u8>> = workbook
        .sheets
        .iter()
        .map(|(name, _)| {
            let mut shown = Vec::new();
            escaped(name.as_bytes(), &mut shown);
            shown
        })
        .collect();
    // A sheet gets another name only if nothing names it: a formula, a
    // chart or a named range would point at a sheet that is not there.
    let mut renamed: Vec<(String, String)> = Vec::new();
    for (old, new) in &renames {
        let at = workbook.pick(Some(old)).ok_or_else(|| {
            Error::new(format!(
                "{input}: there is no sheet \"{old}\"; see xlsx2csv --sheets"
            ))
        })?;
        let had = names[at].clone();
        let others: Vec<String> = names
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != at)
            .map(|(_, name)| name.clone())
            .collect();
        if sheet_name(new, &others) != **new {
            return Err(Error::new(format!(
                "\"{new}\" cannot be the name of a sheet: at most 31 characters, none of []:*?/\\, and no name another sheet has"
            )));
        }
        if let Some(part) = named_in(&members, &shown_names, at, false, "", &[])? {
            return Err(Error::new(format!(
                "the sheet \"{had}\" is named in {part} (a formula, a chart or a named range); it keeps its name"
            )));
        }
        names[at] = (*new).to_string();
        renamed.push((had, (*new).to_string()));
    }
    // A sheet to sort: nothing else may name its cells.
    if !sorts.is_empty() {
        let name = &workbook.sheets[index].0;
        // A chart shows the cells of a range, in whatever order they are:
        // it is right afterwards, as it is in Excel.
        let charts: Vec<String> = members
            .iter()
            .map(|member| String::from_utf8_lossy(member.name).into_owned())
            .filter(|part| is_chart(part))
            .collect();
        let mut skip = vec!["xl/workbook.xml"];
        skip.extend(charts.iter().map(String::as_str));
        let mut named = named_in(&members, &shown_names, index, true, target, &skip)?;
        // The names a spreadsheet program gives the range of a filter and
        // the area to print are of the sheet's places, not of its cells.
        if let (None, Some(member)) = (&named, find(&members, "xl/workbook.xml")) {
            let part = member.bytes(LIMIT)?;
            let mut own = Vec::with_capacity(part.len());
            let (mut at, mut done, mut skipping) = (0, 0, false);
            while let Some(tag) = next_tag(&part, at) {
                at = tag.to;
                if tag.name != b"definedName" {
                    continue;
                }
                if skipping {
                    done = tag.to;
                    skipping = false;
                } else if attribute(tag.attributes, b"name")
                    .is_some_and(|n| n.starts_with(b"_xlnm."))
                {
                    own.extend_from_slice(&part[done..tag.from]);
                    done = tag.to;
                    skipping = !tag.empty;
                }
            }
            own.extend_from_slice(&part[done..]);
            if names_sheet(&own, &shown_names, index, true) {
                named = Some("xl/workbook.xml".to_string());
            }
        }
        if let Some(part) = named {
            return Err(Error::new(format!(
                "the sheet \"{name}\" is named in {part} (a formula, a table or a named range), which sorting its rows would make wrong; nothing was written"
            )));
        }
    }
    // A sheet that gets or loses rows: what names its cells from outside
    // the sheets and the charts, or lies on it and does not move with its
    // rows, would be wrong afterwards.
    let mut shift_drawing: Option<String> = None;
    if shift.is_some() {
        let (name, path) = &workbook.sheets[index];
        let mut skip: Vec<&str> = workbook.sheets.iter().map(|(_, p)| p.as_str()).collect();
        skip.push("xl/workbook.xml");
        // The charts are rewritten.
        let charts: Vec<String> = members
            .iter()
            .map(|member| String::from_utf8_lossy(member.name).into_owned())
            .filter(|part| is_chart(part))
            .collect();
        skip.extend(charts.iter().map(String::as_str));
        if let Some(part) = named_in(&members, &shown_names, index, false, target, &skip)? {
            return Err(Error::new(format!(
                "the sheet \"{name}\" is named in {part} (a chart, a table or a pivot table), which rows put in or taken out would make wrong; nothing was written"
            )));
        }
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
        if let Some(member) = find(&members, &format!("{folder}/_rels/{file}.rels")) {
            let part = member.bytes(LIMIT)?;
            let mut at = 0;
            while let Some(tag) = next_tag(&part, at) {
                at = tag.to;
                if tag.name != b"Relationship"
                    || tag.closing
                    || attribute(tag.attributes, b"TargetMode") == Some(b"External")
                {
                    continue;
                }
                let kind =
                    guest_office::text_of(attribute(tag.attributes, b"Type").unwrap_or_default());
                // What lies on the sheet, charts and pictures, moves with
                // its rows.
                if kind.ends_with("/relationships/drawing") && shift_drawing.is_none() {
                    let to = guest_office::text_of(
                        attribute(tag.attributes, b"Target").unwrap_or_default(),
                    );
                    shift_drawing = Some(resolved(path, &to));
                } else if !kind.ends_with("/printerSettings") {
                    return Err(Error::new(format!(
                        "the sheet \"{name}\" has a {} of its own (a table or comments), which rows put in or taken out would make wrong; nothing was written",
                        kind.rsplit('/').next().unwrap_or("part")
                    )));
                }
            }
        }
    }
    let sheet_names: Vec<String> = workbook.sheets.iter().map(|(n, _)| n.clone()).collect();
    let mut shifting =
        shift.map(|change| Shift::new(change, &workbook.sheets[index].0, &sheet_names));
    if let Some(shifting) = shifting.as_mut() {
        shifting.drawing = shift_drawing.is_some();
    }
    // The sheets to take out, and the parts that go with them.
    let mut gone: Vec<usize> = Vec::new();
    let mut dropped: Vec<String> = Vec::new();
    for name in &deletes {
        let at = workbook.pick(Some(name)).ok_or_else(|| {
            Error::new(format!(
                "{input}: there is no sheet \"{name}\"; see xlsx2csv --sheets"
            ))
        })?;
        if gone.contains(&at) {
            continue;
        }
        let (had, path) = &workbook.sheets[at];
        if at == index && (changes || !sorts.is_empty()) {
            return Err(Error::new(format!(
                "the sheet \"{had}\" is to be changed and deleted: name the sheet to change with --sheet"
            )));
        }
        // What belongs to the sheet alone goes with it: a printer's
        // settings, and its charts and pictures; a sheet with more stays.
        let first = dropped.len();
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
        let own = format!("{folder}/_rels/{file}.rels");
        if let Some(member) = find(&members, &own) {
            let part = member.bytes(LIMIT)?;
            let mut at = 0;
            while let Some(tag) = next_tag(&part, at) {
                at = tag.to;
                if tag.name != b"Relationship" || tag.closing {
                    continue;
                }
                let kind =
                    guest_office::text_of(attribute(tag.attributes, b"Type").unwrap_or_default());
                let to =
                    guest_office::text_of(attribute(tag.attributes, b"Target").unwrap_or_default());
                if attribute(tag.attributes, b"TargetMode") == Some(b"External") {
                    continue;
                }
                let stays = || {
                    Error::new(format!(
                        "the sheet \"{had}\" has a {} of its own (a table, comments, or a drawing with more than charts and pictures); it stays",
                        kind.rsplit('/').next().unwrap_or("part")
                    ))
                };
                if kind.ends_with("/relationships/drawing") {
                    dropped.extend(drawn(&members, &resolved(path, &to))?.ok_or_else(stays)?);
                    continue;
                }
                if !kind.ends_with("/printerSettings") {
                    return Err(stays());
                }
                // Unless another sheet uses the same.
                let settings = resolved(path, &to);
                let word = settings
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .as_bytes()
                    .to_vec();
                let mut shared = false;
                for other in &members {
                    let name = String::from_utf8_lossy(other.name);
                    if name.ends_with(".rels") && name != own && !word.is_empty() {
                        let bytes = other.bytes(LIMIT)?;
                        shared |= bytes.windows(word.len()).any(|w| w == word);
                    }
                }
                if !shared {
                    dropped.push(settings);
                }
            }
            dropped.push(own);
        }
        // Its own charts name it and go; another part that names it keeps it.
        let mut skip = vec!["xl/workbook.xml"];
        skip.extend(dropped[first..].iter().map(String::as_str));
        if let Some(part) = named_in(&members, &shown_names, at, true, path, &skip)? {
            return Err(Error::new(format!(
                "the sheet \"{had}\" is named in {part} (a formula, a chart or a pivot table); it stays"
            )));
        }
        dropped.push(path.clone());
        gone.push(at);
    }
    gone.sort_unstable();
    for &at in gone.iter().rev() {
        names.remove(at);
    }
    let gone_paths: Vec<&str> = gone
        .iter()
        .map(|&at| workbook.sheets[at].1.as_str())
        .collect();
    let shared_strings = match find(&members, "xl/sharedStrings.xml") {
        Some(member) if !sorts.is_empty() => Some(member.bytes(LIMIT)?),
        _ => None,
    };
    let mut sorted_rows = 0;
    // The ids the workbook's sheets have, and those of what it leads to.
    let (mut sheet_ids, mut relations): (Vec<usize>, Vec<Vec<u8>>) = (Vec::new(), Vec::new());
    if !added.is_empty() {
        for (file, element, id) in [
            ("xl/workbook.xml", &b"sheet"[..], &b"sheetId"[..]),
            ("xl/_rels/workbook.xml.rels", b"Relationship", b"Id"),
        ] {
            let part = find(&members, file)
                .map(|m| m.bytes(LIMIT))
                .transpose()?
                .unwrap_or_default();
            let mut at = 0;
            while let Some(tag) = next_tag(&part, at) {
                at = tag.to;
                let Some(value) = attribute(tag.attributes, id).filter(|_| tag.name == element)
                else {
                    continue;
                };
                if element == b"sheet" {
                    sheet_ids.push(number(Some(value)) as usize);
                } else {
                    relations.push(value.to_vec());
                }
            }
        }
    }
    let mut new_sheets = Vec::new();
    for (wanted, data) in &added {
        let name = sheet_name(wanted, &names);
        names.push(name.clone());
        let mut n = names.len();
        while find(&members, &format!("xl/worksheets/sheet{n}.xml")).is_some()
            || relations.contains(&format!("rIdAdded{n}").into_bytes())
        {
            n += 1000;
        }
        // Above every id there is; a sheet's id is at most 65534.
        let mut id = sheet_ids.iter().max().map_or(1, |most| most + 1);
        if id > 65_534 {
            id = (1..).find(|id| !sheet_ids.contains(id)).unwrap_or(id);
        }
        sheet_ids.push(id);
        new_sheets.push((name, n, data, id));
    }

    let mut archive = zip::Writer::default();
    let mut styles_member = None;
    for member in &members {
        let name = String::from_utf8_lossy(member.name).into_owned();
        let is_sheet = workbook.sheets.iter().any(|(_, path)| *path == name);
        if name == "xl/calcChain.xml" || dropped.contains(&name) {
            // The order in which formulas were computed: it names cells
            // that may no longer hold one. The spreadsheet program makes it
            // anew. And what belongs to a sheet that is taken out.
            continue;
        } else if name == target && !sorts.is_empty() {
            let strings = shared_strings.as_deref().map(Strings::read);
            let (part, rows) = sorted(&member.bytes(LIMIT)?, strings.as_ref(), &sorts, header)?;
            sorted_rows = rows;
            archive.put(member, &part)?;
        } else if let (Some(shifting), true) = (shifting.as_mut(), is_sheet) {
            let shown = workbook
                .sheets
                .iter()
                .find(|(_, path)| *path == name)
                .map_or("", |(shown, _)| shown.as_str());
            let part = shifting.sheet(&member.bytes(LIMIT)?, shown, name == target)?;
            if keep_results {
                archive.put(member, &part)?;
            } else {
                archive.begin(&name)?;
                rewrite(&part, None, true, &mut archive)?;
                archive.end()?;
            }
        } else if let (Some(shifting), true) = (shifting.as_mut(), is_chart(&name)) {
            match shifting.chart(&member.bytes(LIMIT)?, &name)? {
                Some(part) => archive.put(member, &part)?,
                None => archive.copy(member)?,
            }
        } else if let (Some(shifting), true) =
            (shifting.as_ref(), shift_drawing.as_deref() == Some(&*name))
        {
            archive.put(member, &shifting.anchors(&member.bytes(LIMIT)?)?)?;
        } else if is_sheet && ((name == target && changes) || !keep_results) {
            let part = member.bytes(LIMIT)?;
            archive.begin(&name)?;
            // A sheet nothing is written into is not asked how it is written.
            let edits = (name == target && changes).then_some(&mut edits);
            rewrite(&part, edits, !keep_results, &mut archive)?;
            archive.end()?;
        } else if name == "xl/workbook.xml" {
            let mut part = member.bytes(LIMIT)?;
            if let Some(shifting) = shifting.as_mut() {
                part = shifting.names(&part)?;
            }
            for (old, new) in &renamed {
                let mut at = 0;
                let mut place = None;
                while let Some(tag) = next_tag(&part, at) {
                    at = tag.to;
                    let raw = attribute(tag.attributes, b"name").filter(|_| tag.name == b"sheet");
                    if let Some(raw) = raw.filter(|raw| guest_office::text_of(raw) == *old) {
                        let pattern = [b"name=\"", raw, b"\""].concat();
                        place = part[tag.from..tag.to]
                            .windows(pattern.len())
                            .position(|w| w == pattern)
                            .map(|i| (tag.from + i + 6, raw.len()));
                        break;
                    }
                }
                let (from, length) = place.ok_or_else(|| {
                    Error::new(format!(
                        "{input}: the sheet \"{old}\" cannot get another name"
                    ))
                })?;
                let mut shown = Vec::new();
                escaped(new.as_bytes(), &mut shown);
                part.splice(from..from + length, shown);
            }
            if !gone.is_empty() {
                part = without_sheets(&part, &gone)?;
                for &at in &gone {
                    let had = &workbook.sheets[at].0;
                    if names_sheet(&part, &shown_names, at, true) {
                        return Err(Error::new(format!(
                            "the sheet \"{had}\" is named by a named range of the workbook; it stays"
                        )));
                    }
                }
            }
            // The sheets to add, with numbers and ids no sheet has.
            let bound = format!("=\"{RELATIONSHIPS}\"");
            let prefix = part
                .windows(bound.len())
                .position(|w| w == bound.as_bytes())
                .and_then(|end| {
                    let from = part[..end].windows(6).rposition(|w| w == b"xmlns:")? + 6;
                    Some(String::from_utf8_lossy(&part[from..end]).into_owned())
                })
                .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()));
            let mut sheets = String::new();
            for (name, n, _, id) in &new_sheets {
                let prefix = prefix.as_deref().ok_or_else(|| {
                    Error::new(format!("{input}: the workbook cannot take another sheet"))
                })?;
                let mut shown = Vec::new();
                escaped(name.as_bytes(), &mut shown);
                sheets.push_str(&format!(
                    "<sheet name=\"{}\" sheetId=\"{id}\" {prefix}:id=\"rIdAdded{n}\"/>",
                    String::from_utf8_lossy(&shown)
                ));
            }
            if !sheets.is_empty() {
                part = inserted(&part, &["</sheets>"], &sheets).ok_or_else(|| {
                    Error::new(format!("{input}: the workbook cannot take another sheet"))
                })?;
            }
            // Formulas are computed when the file is opened.
            part = computed_on_load(part);
            archive.put(member, &part)?;
        } else if name == "xl/_rels/workbook.xml.rels" {
            let mut part = without(&member.bytes(LIMIT)?, b"Relationship", b"calcChain");
            for path in &gone_paths {
                let word = format!("{}\"", path.strip_prefix("xl/").unwrap_or(path));
                part = without(&part, b"Relationship", word.as_bytes());
            }
            let mut more = String::new();
            for (_, n, _, _) in &new_sheets {
                more.push_str(&format!("<Relationship Id=\"rIdAdded{n}\" Type=\"{RELATIONSHIPS}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"));
            }
            if !more.is_empty() {
                part = packaged(&part, &more, &name)?;
            }
            archive.put(member, &part)?;
        } else if name == "[Content_Types].xml" {
            let mut part = without(&member.bytes(LIMIT)?, b"Override", b"calcChain");
            for path in gone_paths
                .iter()
                .copied()
                .chain(dropped.iter().map(String::as_str))
            {
                part = without(&part, b"Override", format!("/{path}\"").as_bytes());
            }
            let mut more = String::new();
            for (_, n, _, _) in &new_sheets {
                more.push_str(&format!("<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"));
            }
            if !more.is_empty() {
                part = packaged(&part, &more, &name)?;
            }
            archive.put(member, &part)?;
        } else if name == "xl/styles.xml" && edits.looks.sheet.is_some() {
            // After the sheet, which says what styles there are to be.
            styles_member = Some(member);
        } else {
            archive.copy(member)?;
        }
    }
    if let (Some(member), Some(sheet)) = (styles_member, &edits.looks.sheet) {
        match sheet.finish() {
            Some(styles) => archive.put(member, &styles)?,
            None => archive.copy(member)?,
        }
    }
    for (_, n, data, _) in &new_sheets {
        archive.begin(&format!("xl/worksheets/sheet{n}.xml"))?;
        sheet(data, options, &mut archive, Extras::default())?;
        archive.end()?;
    }
    let mut written = archive.finish()?;
    // What ended at the last row the sheet had takes the new rows in: the
    // ranges of formulas on every sheet, of charts, named ranges, rules
    // and the filter.
    if extend && edits.appended > 0 && edits.first_appended > 1 {
        let change = Change::Extend {
            last: edits.first_appended - 1,
            count: edits.appended,
        };
        let name = &workbook.sheets[index].0;
        let mut shifting = Shift::new(change, name, &sheet_names);
        shifting.drawing = true;
        let made = zip::members(&written)?;
        let mut archive = zip::Writer::default();
        for member in &made {
            let part = String::from_utf8_lossy(member.name).into_owned();
            let sheet = workbook.sheets.iter().find(|(_, path)| *path == part);
            if let Some((shown, _)) = sheet {
                let new = shifting.sheet(&member.bytes(LIMIT)?, shown, shown == name)?;
                archive.put(member, &new)?;
            } else if part == "xl/workbook.xml" {
                archive.put(member, &shifting.names(&member.bytes(LIMIT)?)?)?;
            } else if is_chart(&part) {
                match shifting.chart(&member.bytes(LIMIT)?, &part)? {
                    Some(new) => archive.put(member, &new)?,
                    None => archive.copy(member)?,
                }
            } else {
                archive.copy(member)?;
            }
        }
        written = archive.finish()?;
    }
    std::fs::write(output, written).map_err(|e| Error::new(format!("{output}: {e}")))?;
    // A reader of the output that went away is no failure: the file is written.
    let mut out = std::io::stdout().lock();
    write!(
        out,
        "set {} cells, added {} rows and {} sheets",
        edits.changed,
        edits.appended,
        new_sheets.len()
    )?;
    if !renamed.is_empty() {
        write!(out, ", renamed {} sheets", renamed.len())?;
    }
    if !gone.is_empty() {
        write!(out, ", deleted {} sheets", gone.len())?;
    }
    if !sorts.is_empty() {
        write!(out, ", sorted {sorted_rows} rows")?;
    }
    match shift {
        Some(Change::Insert { at, count }) => write!(out, ", put in {count} rows at row {at}")?,
        Some(Change::Delete { at, count }) => write!(out, ", took out {count} rows at row {at}")?,
        Some(Change::Extend { .. }) | None => {}
    }
    if extend && edits.appended > 0 {
        write!(
            out,
            "; what ended at row {} takes the new rows in",
            edits.first_appended.saturating_sub(1)
        )?;
    }
    if let Some(shifting) = shifting.as_ref().filter(|shifting| shifting.broken > 0) {
        write!(
            out,
            "; {} references were to nothing but those rows and are #REF! now, the first in {}",
            shifting.broken,
            shifting.first_broken.as_deref().unwrap_or_default()
        )?;
    }
    if edits.looks.styled > 0 || !edits.merges.is_empty() {
        write!(
            out,
            ", styled {} cells, merged {} ranges",
            edits.looks.styled,
            edits.merges.len()
        )?;
    }
    writeln!(out)?;
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("xlsxedit", USAGE, run(&args))
}
