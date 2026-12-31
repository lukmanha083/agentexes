//! Writing the cells of a sheet from CSV: what `csv2xlsx` and `xlsxedit`
//! share.

use crate::{Error, zip};

/// The namespace of the XML of a spreadsheet.
pub const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// The first line of every part.
pub const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

/// The most rows and columns a sheet of Excel has.
pub const ROWS: usize = 1_048_576;
/// The most columns.
pub const COLUMNS: usize = 16_384;
/// The rows a column's width is taken from.
const MEASURED: usize = 200;

/// The records of a CSV text: fields parted by `delimiter`, a field in
/// double quotes may hold the delimiter, line breaks, and `""` for a quote.
pub struct Records<'a> {
    /// The text.
    pub data: &'a [u8],
    /// Where the next record begins.
    pub at: usize,
    /// What parts the fields.
    pub delimiter: u8,
}

impl Records<'_> {
    /// Reads the next record into `fields` as ranges of `text`, which holds
    /// the fields' content. `false` at the end.
    pub fn next(&mut self, text: &mut Vec<u8>, fields: &mut Vec<(usize, usize)>) -> bool {
        text.clear();
        fields.clear();
        let data = self.data;
        if self.at >= data.len() {
            return false;
        }
        loop {
            let from = text.len();
            if data.get(self.at) == Some(&b'"') {
                self.at += 1;
                loop {
                    let rest = &data[self.at..];
                    let quote = rest.iter().position(|&b| b == b'"').unwrap_or(rest.len());
                    text.extend_from_slice(&rest[..quote]);
                    self.at += quote + 1;
                    if data.get(self.at) == Some(&b'"') {
                        text.push(b'"');
                        self.at += 1;
                    } else {
                        break;
                    }
                }
                self.at = self.at.min(data.len());
            }
            // What follows a closing quote, or a field without quotes.
            let rest = &data[self.at..];
            let end = rest
                .iter()
                .position(|&b| b == self.delimiter || b == b'\n' || b == b'\r')
                .unwrap_or(rest.len());
            text.extend_from_slice(&rest[..end]);
            self.at += end;
            fields.push((from, text.len()));
            match data.get(self.at) {
                Some(&b) if b == self.delimiter => self.at += 1,
                Some(b'\r') => {
                    self.at += 1 + usize::from(data.get(self.at + 1) == Some(&b'\n'));
                    return true;
                }
                Some(_) => {
                    self.at += 1;
                    return true;
                }
                None => return true,
            }
        }
    }
}

/// Whether `field` is a number as a sheet holds it, and a quantity: not
/// `007`, not a number of an account.
pub fn is_number(field: &[u8]) -> bool {
    let digits = field.strip_prefix(b"-").unwrap_or(field);
    let whole = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    if whole == 0 || (whole > 1 && digits[0] == b'0') {
        return false;
    }
    let mut count = whole;
    let mut rest = &digits[whole..];
    if let Some(after) = rest.strip_prefix(b".") {
        let fraction = after.iter().take_while(|b| b.is_ascii_digit()).count();
        if fraction == 0 {
            return false;
        }
        count += fraction;
        rest = &after[fraction..];
    }
    if let [b'e' | b'E', exponent @ ..] = rest {
        let exponent = match exponent {
            [b'+' | b'-', digits @ ..] => digits,
            digits => digits,
        };
        if exponent.is_empty() || exponent.len() > 3 || !exponent.iter().all(u8::is_ascii_digit) {
            return false;
        }
        // Only an exponent of three digits can be more than a sheet holds
        // (`1e309`), or less (`1e-320`).
        if exponent.len() == 3 && !held(field) {
            return false;
        }
        rest = &[];
    }
    rest.is_empty() && count <= 15
}

/// Whether a sheet holds the number `field` is: Excel's largest is
/// 9.99999999999999E+307, and its smallest above 0 is 2.2250738585072E-308.
fn held(field: &[u8]) -> bool {
    let value = std::str::from_utf8(field)
        .ok()
        .and_then(|text| text.parse::<f64>().ok());
    let zero = field
        .iter()
        .take_while(|b| !matches!(b, b'e' | b'E'))
        .all(|b| !matches!(b, b'1'..=b'9'));
    value.is_some_and(|n| {
        n.abs() <= 9.999_999_999_999_99e307 && (n.abs() >= f64::MIN_POSITIVE || zero)
    })
}

fn two(field: &[u8], at: usize) -> Option<u32> {
    match field.get(at..at + 2)? {
        [a, b] if a.is_ascii_digit() && b.is_ascii_digit() => {
            Some(u32::from(a - b'0') * 10 + u32::from(b - b'0'))
        }
        _ => None,
    }
}

/// The number a sheet holds for the date, or the date and time, that
/// `field` is: days since 30 December 1899.
pub fn date(field: &[u8]) -> Option<(f64, bool)> {
    if !matches!(field.len(), 10 | 16 | 19) || field[4] != b'-' || field[7] != b'-' {
        return None;
    }
    let year = two(field, 0)? * 100 + two(field, 2)?;
    let (month, day) = (two(field, 5)?, two(field, 8)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    // Before March 1900 the sheet's count of days is off by one.
    if !(1..=12).contains(&month)
        || day < 1
        || day > days[month as usize - 1]
        || (year, month) < (1900, 3)
    {
        return None;
    }
    // Days from 1 March 0000, by years that begin in March.
    let y = i64::from(year) - i64::from(month <= 2);
    let m = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let from_march = 365 * y + y.div_euclid(4) - y.div_euclid(100)
        + y.div_euclid(400)
        + (153 * m + 2) / 5
        + i64::from(day)
        - 1;
    // 30 December 1899 is day 693,899 of that count.
    let serial = (from_march - 693_899) as f64;
    if field.len() == 10 {
        return Some((serial, false));
    }
    if !matches!(field[10], b' ' | b'T') || field[13] != b':' {
        return None;
    }
    let (hours, minutes) = (two(field, 11)?, two(field, 14)?);
    let seconds = if field.len() == 19 {
        if field[16] != b':' {
            return None;
        }
        two(field, 17)?
    } else {
        0
    };
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    Some((
        serial + f64::from(hours * 3600 + minutes * 60 + seconds) / 86_400.0,
        true,
    ))
}

/// Appends `n` in digits.
pub fn push_number(mut n: usize, out: &mut Vec<u8>) {
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[at..]);
}

/// The letters of the column `index`, from 0: A, B, …, Z, AA.
pub fn column(index: usize) -> ([u8; 3], usize) {
    let mut letters = [0u8; 3];
    let mut n = index + 1;
    let mut at = 3;
    while n > 0 && at > 0 {
        at -= 1;
        letters[at] = b'A' + ((n - 1) % 26) as u8;
        n = (n - 1) / 26;
    }
    letters.copy_within(at.., 0);
    (letters, 3 - at)
}

/// Appends `text` as the content of an XML element or attribute.
pub fn escaped(text: &[u8], out: &mut Vec<u8>) {
    for &b in text {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            b'"' => out.extend_from_slice(b"&quot;"),
            // What XML cannot hold.
            0..=8 | 11..=31 => {}
            b => out.push(b),
        }
    }
}

/// How fields become cells.
#[derive(Clone, Copy)]
pub struct Options {
    /// The first row is bold and stays in view.
    pub header: bool,
    /// A field that begins with `=` is a formula.
    pub formulas: bool,
    /// Every field is text.
    pub all_text: bool,
    /// What parts the fields of a record.
    pub delimiter: u8,
    /// The styles of the workbook that cells may name.
    pub styles: Styles,
}

/// The cell styles of a workbook that show a date, a date with a time, and
/// bold type, by their place in its `cellXfs`. Without a style for dates a
/// date is written as text; without one for bold a header is not bold.
#[derive(Clone, Copy)]
pub struct Styles {
    /// For `2026-12-17`.
    pub date: Option<u32>,
    /// For `2026-12-17 08:30:00`.
    pub date_time: Option<u32>,
    /// For the first row under `--header`.
    pub bold: Option<u32>,
}

/// What a cell is, for the choice of its style.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A number, a boolean, a formula or text.
    Plain,
    /// A date.
    Date,
    /// A date with a time.
    DateTime,
    /// A cell of the first row under `--header`.
    Header,
}

impl Styles {
    /// The style of a cell of the kind `kind`.
    pub fn pick(&self, kind: Kind) -> Option<u32> {
        match kind {
            Kind::Plain => None,
            Kind::Date => self.date,
            Kind::DateTime => self.date_time,
            Kind::Header => self.bold,
        }
    }
}

/// Appends the cell for `field` at `reference` (`B7`) to `out`; nothing for
/// an empty field. `kept` is a style the cell has already and keeps, with
/// whether that style shows dates; otherwise `pick` gives the style for
/// what the cell turns out to be. `true` if the cell is a formula.
pub fn cell(
    field: &[u8],
    reference: &[u8],
    header: bool,
    kept: Option<(&[u8], bool)>,
    options: Options,
    pick: &mut dyn FnMut(Kind) -> Option<u32>,
    out: &mut Vec<u8>,
) -> bool {
    if field.is_empty() {
        return false;
    }
    out.extend_from_slice(b"<c r=\"");
    out.extend_from_slice(reference);
    out.push(b'"');
    let style = |s: Option<u32>, out: &mut Vec<u8>| {
        if let Some((kept, _)) = kept {
            out.extend_from_slice(b" s=\"");
            out.extend_from_slice(kept);
            out.push(b'"');
        } else if let Some(s) = s.filter(|&s| s > 0) {
            out.extend_from_slice(b" s=\"");
            push_number(s as usize, out);
            out.push(b'"');
        }
    };
    // The first row is text, in its own style, if there is such a style.
    let head = if header { pick(Kind::Header) } else { None };
    // A formula that is not UTF-8 would make the file unreadable: it is
    // text, as it is without `formulas`.
    if options.formulas && field.len() > 1 && field[0] == b'=' && std::str::from_utf8(field).is_ok()
    {
        let chosen = head.or_else(|| pick(Kind::Plain));
        style(chosen, out);
        out.extend_from_slice(b"><f>");
        escaped(&crate::formula::prefixed(&field[1..]), out);
        out.extend_from_slice(b"</f></c>");
        return true;
    }
    if !options.all_text && head.is_none() {
        if is_number(field) {
            style(pick(Kind::Plain), out);
            out.extend_from_slice(b"><v>");
            out.extend_from_slice(field);
            out.extend_from_slice(b"</v></c>");
            return false;
        }
        // A date needs a style that shows it as one: the cell's own, if it
        // is such a style, or the workbook's.
        if let Some((serial, with_time)) = date(field) {
            let wanted = pick(if with_time {
                Kind::DateTime
            } else {
                Kind::Date
            });
            let shown = match kept {
                Some((_, is_date)) => is_date,
                None => wanted.is_some(),
            };
            if shown {
                style(wanted, out);
                out.extend_from_slice(b"><v>");
                out.extend_from_slice(serial.to_string().as_bytes());
                out.extend_from_slice(b"</v></c>");
                return false;
            }
        }
        if field == b"TRUE" || field == b"FALSE" {
            style(pick(Kind::Plain), out);
            out.extend_from_slice(b" t=\"b\"><v>");
            out.push(if field == b"TRUE" { b'1' } else { b'0' });
            out.extend_from_slice(b"</v></c>");
            return false;
        }
    }
    let chosen = head.or_else(|| pick(Kind::Plain));
    style(chosen, out);
    // Spaces at the ends of a text count only if the element says so.
    let edges = field[0].is_ascii_whitespace() || field[field.len() - 1].is_ascii_whitespace();
    out.extend_from_slice(if edges {
        &b" t=\"inlineStr\"><is><t xml:space=\"preserve\">"[..]
    } else {
        &b" t=\"inlineStr\"><is><t>"[..]
    });
    // Text that is not UTF-8 would make the file unreadable.
    match std::str::from_utf8(field) {
        Ok(_) => escaped(field, out),
        Err(_) => escaped(String::from_utf8_lossy(field).as_bytes(), out),
    }
    out.extend_from_slice(b"</t></is></c>");
    false
}

/// What a sheet has beside its cells.
#[derive(Default)]
pub struct Extras<'a> {
    /// The style of the cell at a row and a column, from 0, of a kind; the
    /// styles of [`Options`] without it.
    pub pick: Option<&'a mut dyn FnMut(usize, usize, Kind) -> Option<u32>>,
    /// Ranges of cells that are shown as one (`A1:C1`).
    pub merges: &'a [String],
    /// Widths of columns, in characters: the column from 0, the width.
    pub widths: &'a [(usize, u32)],
    /// Whether the first row gets the buttons that filter the rows.
    pub filter: bool,
    /// What follows the merged cells as it is: conditional formats, and
    /// the link to a drawing.
    pub tail: &'a [u8],
}

/// Writes `data` as the sheet that was begun in `archive`. Returns the
/// number of rows, whether a formula is among the cells, and the number of
/// columns.
pub fn sheet(
    data: &[u8],
    options: Options,
    archive: &mut zip::Writer,
    mut extras: Extras,
) -> Result<(usize, bool, usize), Error> {
    // A mark some programs put before the text.
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut records = Records {
        data,
        at: 0,
        delimiter: options.delimiter,
    };
    let (mut text, mut fields) = (Vec::new(), Vec::new());

    // The widths of the columns precede the rows in the file: they are
    // taken from the first rows, which are read a second time below.
    let mut widths: Vec<usize> = Vec::new();
    for _ in 0..MEASURED {
        if !records.next(&mut text, &mut fields) {
            break;
        }
        for (i, &(from, to)) in fields.iter().enumerate().take(COLUMNS) {
            if widths.len() <= i {
                widths.push(0);
            }
            let longest = text[from..to]
                .split(|&b| b == b'\n')
                .map(<[u8]>::len)
                .max()
                .unwrap_or(0);
            widths[i] = widths[i].max(longest);
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(
        format!("{HEAD}<worksheet xmlns=\"{MAIN}\"><sheetViews><sheetView workbookViewId=\"0\"")
            .as_bytes(),
    );
    out.extend_from_slice(if options.header {
        &b"><pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews>"[..]
    } else {
        &b"/></sheetViews>"[..]
    });
    let mut widths: Vec<u32> = widths
        .iter()
        .map(|&w| (w as u32 + 2).clamp(6, 60))
        .collect();
    for &(column, width) in extras.widths {
        if column < COLUMNS {
            if widths.len() <= column {
                widths.resize(column + 1, 9);
            }
            widths[column] = width.clamp(1, 255);
        }
    }
    if !widths.is_empty() {
        out.extend_from_slice(b"<cols>");
        for (i, width) in widths.iter().enumerate() {
            out.extend_from_slice(
                format!(
                    "<col min=\"{0}\" max=\"{0}\" width=\"{width}\" customWidth=\"1\"/>",
                    i + 1
                )
                .as_bytes(),
            );
        }
        out.extend_from_slice(b"</cols>");
    }
    out.extend_from_slice(b"<sheetData>");

    records.at = 0;
    let (mut row, mut any_formula, mut widest) = (0usize, false, 0usize);
    let mut reference = Vec::with_capacity(12);
    while records.next(&mut text, &mut fields) {
        row += 1;
        if row > ROWS || fields.len() > COLUMNS {
            return Err(Error::new(format!(
                "row {row}: a sheet has at most {ROWS} rows and {COLUMNS} columns"
            )));
        }
        out.extend_from_slice(b"<row r=\"");
        push_number(row, &mut out);
        out.extend_from_slice(b"\">");
        for (i, &(from, to)) in fields.iter().enumerate() {
            let (letters, count) = column(i);
            reference.clear();
            reference.extend_from_slice(&letters[..count]);
            push_number(row, &mut reference);
            let at = row - 1;
            let mut pick = |kind: Kind| match extras.pick.as_mut() {
                Some(pick) => pick(at, i, kind),
                None => options.styles.pick(kind),
            };
            any_formula |= cell(
                &text[from..to],
                &reference,
                options.header && row == 1,
                None,
                options,
                &mut pick,
                &mut out,
            );
        }
        widest = widest.max(fields.len());
        out.extend_from_slice(b"</row>");
        if out.len() >= 1 << 16 {
            if let Some(buffer) = archive.buffer() {
                buffer.append(&mut out);
            }
            archive.flush();
        }
    }
    out.extend_from_slice(b"</sheetData>");
    if extras.filter && row > 0 && widest > 0 {
        let (letters, count) = column(widest - 1);
        out.extend_from_slice(b"<autoFilter ref=\"A1:");
        out.extend_from_slice(&letters[..count]);
        push_number(row, &mut out);
        out.extend_from_slice(b"\"/>");
    }
    if !extras.merges.is_empty() {
        out.extend_from_slice(format!("<mergeCells count=\"{}\">", extras.merges.len()).as_bytes());
        for range in extras.merges {
            out.extend_from_slice(b"<mergeCell ref=\"");
            escaped(range.as_bytes(), &mut out);
            out.extend_from_slice(b"\"/>");
        }
        out.extend_from_slice(b"</mergeCells>");
    }
    out.extend_from_slice(extras.tail);
    out.extend_from_slice(b"</worksheet>");
    if let Some(buffer) = archive.buffer() {
        buffer.append(&mut out);
    }
    Ok((row, any_formula, widest))
}

/// A name a sheet may have, from `wanted`: at most 31 characters, none of
/// `[]:*?/\`, and not the name of a sheet before it.
pub fn sheet_name(wanted: &str, taken: &[String]) -> String {
    let mut name: String = wanted
        .chars()
        .map(|c| {
            if "[]:*?/\\".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .take(31)
        .collect();
    // No space and no apostrophe at either end, whichever is outermost.
    name = name
        .trim_matches(|c: char| c == '\'' || c.is_whitespace())
        .to_string();
    if name.is_empty() {
        name = format!("Sheet{}", taken.len() + 1);
    }
    let mut n = 2;
    let base = name.clone();
    while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
        let suffix = format!(" ({n})");
        name = base.chars().take(31 - suffix.len()).collect::<String>() + &suffix;
        n += 1;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_a_sheet_cannot_hold_is_text() {
        for number in [
            "1e307",
            "9.99999999999999e307",
            "-1E-307",
            "0e999",
            "12.5",
            "1e99",
        ] {
            assert!(is_number(number.as_bytes()), "{number}");
        }
        for text in [
            "1e309", "-1e309", "1e308", "1.8e308", "1e-320", "1e-999", "1e1000",
        ] {
            assert!(!is_number(text.as_bytes()), "{text}");
        }
    }

    #[test]
    fn a_formula_that_is_not_utf8_is_text() {
        let options = Options {
            header: false,
            formulas: true,
            all_text: false,
            delimiter: b',',
            styles: Styles {
                date: None,
                date_time: None,
                bold: None,
            },
        };
        let mut out = Vec::new();
        assert!(!cell(
            b"=\xff+1",
            b"A1",
            false,
            None,
            options,
            &mut |_| None,
            &mut out
        ));
        let written = String::from_utf8(out).expect("UTF-8");
        assert!(
            written.contains("inlineStr") && !written.contains("<f>"),
            "{written}"
        );
        let mut out = Vec::new();
        assert!(cell(
            "=\u{e9}+1".as_bytes(),
            b"A1",
            false,
            None,
            options,
            &mut |_| None,
            &mut out
        ));
        assert_eq!(out, "<c r=\"A1\"><f>\u{e9}+1</f></c>".as_bytes());
    }

    #[test]
    fn a_name_has_no_space_or_apostrophe_at_its_ends() {
        assert_eq!(sheet_name(" 'Report' ", &[]), "Report");
        assert_eq!(sheet_name("' It's '", &[]), "It's");
        assert_eq!(sheet_name(" ' ", &[]), "Sheet1");
        assert_eq!(sheet_name("'a'", &["A".to_string()]), "a (2)");
    }
}
