//! `xlsx2csv`: prints a sheet of an `.xlsx` file as CSV.
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.15). A spreadsheet is zipped XML, and
//! a library written in Python takes every cell apart in Python, which the
//! sandbox runs at some thousand rows a command; this does the same compiled.
//! It has no dependencies: the archive, the decompression and the XML are
//! read by the code here, as far as spreadsheets need them.
//!
//! ```text
//! xlsx2csv [--rows RANGES] FILE [SHEET]   the sheet as CSV; SHEET is a name or a number from 1
//! xlsx2csv --sheets FILE                  the names of the sheets, one a line
//! ```
//!
//! `--rows 1,100001-200000` prints only those rows of the sheet, by the
//! numbers Excel shows: a sheet too large for one command is read in parts.
//!
//! Text is written as it is, numbers as the file has them, booleans as
//! `TRUE` and `FALSE`, and a number formatted as a date as `2026-12-17`,
//! `2026-12-17 08:30:00` or `08:30:00`. A formula gives the value the
//! spreadsheet program last computed for it. A row the file leaves out is
//! not printed; a cell a row leaves out is an empty field.

use std::io::{BufWriter, Write};
use std::process::ExitCode;

use guest_office::book::{self, Book};
use guest_office::sheet::COLUMNS;
use guest_office::xml::{Handler, attributes, unescape};
use guest_office::{Error, find, finish, scan, zip};

/// The strings cells refer to by number: one buffer, and where each ends.
#[derive(Default)]
struct Strings {
    bytes: Vec<u8>,
    ends: Vec<usize>,
    in_text: bool,
    in_phonetic: bool,
}

impl Strings {
    fn get(&self, index: usize) -> Option<&[u8]> {
        let end = *self.ends.get(index)?;
        let start = index.checked_sub(1).map_or(0, |i| self.ends[i]);
        self.bytes.get(start..end)
    }
}

impl Handler for Strings {
    fn open(&mut self, name: &[u8], _: &[u8]) -> Result<(), Error> {
        match name {
            b"t" => self.in_text = true,
            // How a string is read aloud is not part of it.
            b"rPh" => self.in_phonetic = true,
            _ => {}
        }
        Ok(())
    }
    fn close(&mut self, name: &[u8]) -> Result<(), Error> {
        match name {
            b"t" => self.in_text = false,
            b"rPh" => self.in_phonetic = false,
            b"si" => self.ends.push(self.bytes.len()),
            _ => {}
        }
        Ok(())
    }
    fn text(&mut self, raw: &[u8]) -> Result<(), Error> {
        if self.in_text && !self.in_phonetic {
            unescape(raw, &mut self.bytes);
        }
        Ok(())
    }
}

/// Writes a serial number of a spreadsheet as a date, a time, or both.
fn write_date(serial: f64, from_1904: bool, out: &mut Vec<u8>) -> bool {
    if !(0.0..3_000_000.0).contains(&serial) {
        return false;
    }
    let mut days = serial.floor() as i64;
    let mut seconds = ((serial - serial.floor()) * 86_400.0).round() as i64;
    if seconds >= 86_400 {
        seconds = 0;
        days += 1;
    }
    let has_date = days > 0 || from_1904;
    if has_date && !from_1904 && days == 60 {
        // The day that program counts and the calendar does not have.
        out.extend_from_slice(b"1900-02-29");
    } else if has_date {
        // Days since 1970: the count starts on 1899-12-30, but for the first
        // two months of 1900 one day later, as the program that set the
        // format took 1900 for a leap year.
        let unix = if from_1904 {
            days - 24_107
        } else if days < 60 {
            days - 25_568
        } else {
            days - 25_569
        };
        // From days to a date of the Gregorian calendar (Howard Hinnant's
        // `civil_from_days`).
        let z = unix + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        let _ = write!(out, "{year:04}-{month:02}-{day:02}");
    }
    if seconds > 0 || !has_date {
        if has_date {
            out.push(b' ');
        }
        let _ = write!(
            out,
            "{:02}:{:02}:{:02}",
            seconds / 3_600,
            seconds / 60 % 60,
            seconds % 60
        );
    }
    true
}

/// What a cell holds, by its attribute `t`.
#[derive(Clone, Copy)]
enum Kind {
    /// A number, a date among them; also a cell without a kind.
    Number,
    /// The number of a shared string.
    Shared,
    /// `1` or `0`.
    Boolean,
    /// Text in the cell itself: inline, the result of a formula, an error.
    Text,
}

/// A whole number of digits only, as cells have them for indexes.
fn number(digits: &[u8]) -> Option<usize> {
    if digits.is_empty() || digits.len() > 9 {
        return None;
    }
    digits.iter().try_fold(0usize, |n, &b| {
        b.is_ascii_digit().then(|| n * 10 + usize::from(b - b'0'))
    })
}

/// Turns the XML of a sheet into lines of CSV.
struct Sheet<'a, W: Write> {
    strings: &'a Strings,
    dates: &'a [bool],
    from_1904: bool,
    out: W,
    line: Vec<u8>,
    fields: usize,
    column: usize,
    kind: Kind,
    is_date: bool,
    value: Vec<u8>,
    shown: Vec<u8>,
    in_value: bool,
    in_inline: bool,
    in_phonetic: bool,
    /// The rows to print, each as its first and its last; all if none.
    ranges: &'a [(usize, usize)],
    /// The number of the row that is open, from 1, and whether it is left out.
    row: usize,
    skipped: bool,
}

/// What ends the reading of a sheet after the last row that was asked for.
const DONE: &str = "\0done";

/// The number of the column of a cell reference, from 0: `C7` is 2.
fn column_of(reference: &[u8]) -> Option<usize> {
    let mut n = 0usize;
    for &b in reference.iter().take_while(|b| b.is_ascii_alphabetic()) {
        n = n
            .saturating_mul(26)
            .saturating_add(usize::from(b.to_ascii_uppercase() - b'A') + 1);
    }
    n.checked_sub(1)
}

impl<W: Write> Sheet<'_, W> {
    fn field(&mut self, value: &[u8]) {
        if self.fields > 0 {
            self.line.push(b',');
        }
        self.fields += 1;
        let quote = value
            .iter()
            .any(|b| matches!(b, b',' | b'"' | b'\n' | b'\r'))
            || value.first() == Some(&b' ')
            || value.last() == Some(&b' ');
        if !quote {
            self.line.extend_from_slice(value);
            return;
        }
        self.line.push(b'"');
        for &b in value {
            if b == b'"' {
                self.line.push(b'"');
            }
            self.line.push(b);
        }
        self.line.push(b'"');
    }

    fn cell(&mut self) {
        // The columns the row left out before this one.
        while self.fields < self.column {
            self.field(b"");
        }
        // The buffers are taken and put back, not made anew for each cell.
        let value = std::mem::take(&mut self.value);
        let mut shown = std::mem::take(&mut self.shown);
        shown.clear();
        match self.kind {
            Kind::Shared => {
                let text = number(value.trim_ascii()).and_then(|i| self.strings.get(i));
                self.field(text.unwrap_or_default());
            }
            Kind::Boolean => self.field(if value == b"1" { b"TRUE" } else { b"FALSE" }),
            Kind::Text => {
                unescape(&value, &mut shown);
                self.field(&shown);
            }
            Kind::Number => {
                let serial = (self.is_date && !value.is_empty())
                    .then(|| std::str::from_utf8(&value).ok()?.trim().parse::<f64>().ok())
                    .flatten();
                if serial.is_some_and(|s| write_date(s, self.from_1904, &mut shown)) {
                    self.field(&shown);
                } else if value.contains(&b'&') {
                    shown.clear();
                    unescape(&value, &mut shown);
                    self.field(&shown);
                } else {
                    self.field(&value);
                }
            }
        }
        self.value = value;
        self.shown = shown;
    }
}

impl<W: Write> Handler for Sheet<'_, W> {
    fn open(&mut self, name: &[u8], all: &[u8]) -> Result<(), Error> {
        match name {
            b"row" => {
                self.line.clear();
                self.fields = 0;
                if !self.ranges.is_empty() {
                    let named = attributes(all).find(|(key, _)| *key == b"r");
                    self.row = named
                        .and_then(|(_, value)| number(value))
                        .unwrap_or(self.row + 1);
                    let row = self.row;
                    if self.ranges.iter().all(|&(_, last)| row > last) {
                        return Err(Error::new(DONE));
                    }
                    self.skipped = !self
                        .ranges
                        .iter()
                        .any(|&(first, last)| first <= row && row <= last);
                }
            }
            _ if self.skipped => {}
            b"c" => {
                // One pass over the attributes: this runs for every cell.
                self.column = self.fields;
                self.kind = Kind::Number;
                self.is_date = false;
                for (key, value) in attributes(all) {
                    match key {
                        b"r" => self.column = column_of(value).unwrap_or(self.fields),
                        b"t" => {
                            self.kind = match value {
                                b"s" => Kind::Shared,
                                b"b" => Kind::Boolean,
                                b"inlineStr" | b"str" | b"e" => Kind::Text,
                                _ => Kind::Number,
                            }
                        }
                        b"s" => {
                            self.is_date = number(value)
                                .and_then(|s| self.dates.get(s))
                                .copied()
                                .unwrap_or(false);
                        }
                        _ => {}
                    }
                }
                // A reference past the last column a sheet has would be
                // padded up to with empty fields.
                if self.column >= COLUMNS {
                    return Err(Error::new(
                        "the sheet has a cell beyond the last column, XFD",
                    ));
                }
                self.value.clear();
            }
            b"v" => self.in_value = true,
            b"is" => self.in_inline = true,
            // How a string is read aloud is not part of it.
            b"rPh" => self.in_phonetic = true,
            b"t" if self.in_inline && !self.in_phonetic => self.in_value = true,
            _ => {}
        }
        Ok(())
    }
    fn close(&mut self, name: &[u8]) -> Result<(), Error> {
        match name {
            b"row" if self.skipped => self.skipped = false,
            _ if self.skipped => {}
            b"v" | b"t" => self.in_value = false,
            b"is" => self.in_inline = false,
            b"rPh" => self.in_phonetic = false,
            b"c" => self.cell(),
            b"row" => {
                self.line.push(b'\n');
                self.out.write_all(&self.line)?;
            }
            _ => {}
        }
        Ok(())
    }
    fn text(&mut self, raw: &[u8]) -> Result<(), Error> {
        if self.in_value {
            self.value.extend_from_slice(raw);
        }
        Ok(())
    }
}

const USAGE: &str =
    "usage: xlsx2csv [--rows FIRST-LAST[,FIRST-LAST]...] FILE [SHEET] | xlsx2csv --sheets FILE";

fn run(args: &[String]) -> Result<(), Error> {
    // The rows asked for, taken out of the arguments.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut args = args.to_vec();
    if let Some(at) = args.iter().position(|a| a == "--rows") {
        let given = args.get(at + 1).cloned().ok_or_else(|| Error::new(USAGE))?;
        for range in given.split(',') {
            let (first, last) = range.split_once('-').unwrap_or((range, range));
            let ends = (number(first.as_bytes()), number(last.as_bytes()));
            match ends {
                (Some(first), Some(last)) if 1 <= first && first <= last => {
                    ranges.push((first, last));
                }
                _ => {
                    return Err(Error::new(format!(
                        "\"{range}\" is not a range of rows, as 1 or 100001-200000 is"
                    )));
                }
            }
        }
        args.drain(at..at + 2);
    }
    let (list, file, wanted) = match &args[..] {
        [flag, file] if flag == "--sheets" => (true, file, None),
        [file] if !file.starts_with("--") => (false, file, None),
        [file, sheet] if !file.starts_with("--") => (false, file, Some(sheet.as_str())),
        _ => return Err(Error::new(USAGE)),
    };
    let data = std::fs::read(file).map_err(|e| Error::new(format!("{file}: {e}")))?;
    let members = zip::members(&data)?;
    let not = || Error::new(format!("{file}: not a spreadsheet in the .xlsx format"));

    let workbook = Book::read(&members)?.ok_or_else(not)?;
    let stdout = std::io::stdout();
    let mut out = BufWriter::with_capacity(1 << 16, stdout.lock());
    if list {
        for (name, _) in &workbook.sheets {
            writeln!(out, "{name}")?;
        }
        return Ok(out.flush()?);
    }

    let index = workbook.pick(wanted).ok_or_else(|| {
        Error::new(format!(
            "{file}: there is no sheet \"{}\"; see xlsx2csv --sheets",
            wanted.unwrap_or_default()
        ))
    })?;
    let (_, target) = workbook.sheets.get(index).ok_or_else(not)?;
    let sheet = find(&members, target).ok_or_else(not)?;

    let mut strings = Strings::default();
    if let Some(member) = find(&members, "xl/sharedStrings.xml") {
        scan(member, &mut strings)?;
    }
    let dates = book::date_styles(&members)?;
    let mut handler = Sheet {
        strings: &strings,
        dates: &dates,
        from_1904: workbook.from_1904,
        out: &mut out,
        line: Vec::new(),
        fields: 0,
        column: 0,
        kind: Kind::Number,
        is_date: false,
        value: Vec::new(),
        shown: Vec::new(),
        in_value: false,
        in_inline: false,
        in_phonetic: false,
        ranges: &ranges,
        row: 0,
        skipped: false,
    };
    match scan(sheet, &mut handler) {
        Err(done) if done.message() == DONE => {}
        other => other?,
    }
    Ok(out.flush()?)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("xlsx2csv", USAGE, run(&args))
}
