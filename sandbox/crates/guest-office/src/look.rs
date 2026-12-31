//! How cells look: the properties a caller asks for by ranges of a sheet,
//! and the styles of a workbook that give them.

use crate::Error;
use crate::sheet::{COLUMNS, HEAD, Kind, MAIN, ROWS};

/// The look of a cell. What is `None` is not said, and stays as it is.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Look {
    /// Bold type.
    pub bold: Option<bool>,
    /// Italic type.
    pub italic: Option<bool>,
    /// The colour of the type, as six hexadecimal digits (`FF0000`).
    pub color: Option<String>,
    /// The colour of the cell.
    pub fill: Option<String>,
    /// A thin line around the cell.
    pub border: Option<bool>,
    /// `left`, `center` or `right`.
    pub align: Option<&'static str>,
    /// Text that does not fit goes on in further lines.
    pub wrap: Option<bool>,
    /// The number format, as Excel writes one (`#,##0.00`, `0.0%`).
    pub format: Option<String>,
}

/// A colour as six hexadecimal digits, from `FF0000` or `#ff0000`.
pub fn colour(text: &str) -> Result<String, Error> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(digits.to_ascii_uppercase())
    } else {
        Err(Error::new(format!(
            "\"{text}\" is not a colour, as FF0000 is"
        )))
    }
}

impl Look {
    /// Reads properties parted by commas: `bold`, `italic`, `border`,
    /// `wrap`, `left`, `center`, `right`, `color=FF0000`, `fill=FFFF99`,
    /// and, as the last because it may hold commas, `format=#,##0.00`.
    pub fn parse(properties: &str) -> Result<Look, Error> {
        let mut look = Look::default();
        let mut rest = properties;
        while !rest.is_empty() {
            if let Some(format) = rest.strip_prefix("format=") {
                if format.is_empty() || format.len() > 200 {
                    return Err(Error::new("format= needs a number format, as #,##0.00 is"));
                }
                // A property after the format would be taken for a part of it.
                let last = format.rsplit(',').next().unwrap_or_default();
                let named = [
                    "bold", "italic", "border", "wrap", "left", "center", "centre", "right",
                ];
                if format.contains(',')
                    && (named.contains(&last)
                        || ["color=", "colour=", "fill="]
                            .iter()
                            .any(|p| last.starts_with(p)))
                {
                    return Err(Error::new(format!(
                        "format= must be the last property: \"{last}\" after it would be part of the number format"
                    )));
                }
                look.format = Some(format.to_string());
                break;
            }
            let (property, after) = rest.split_once(',').unwrap_or((rest, ""));
            rest = after;
            match property {
                "bold" => look.bold = Some(true),
                "italic" => look.italic = Some(true),
                "border" => look.border = Some(true),
                "wrap" => look.wrap = Some(true),
                "left" => look.align = Some("left"),
                "center" | "centre" => look.align = Some("center"),
                "right" => look.align = Some("right"),
                other => match other.split_once('=') {
                    Some(("color" | "colour", value)) => look.color = Some(colour(value)?),
                    Some(("fill", value)) => look.fill = Some(colour(value)?),
                    _ => {
                        return Err(Error::new(format!(
                            "\"{other}\" is no property of a cell; they are bold, italic, border, wrap, left, center, right, color=RRGGBB, fill=RRGGBB and, last, format=…"
                        )));
                    }
                },
            }
        }
        Ok(look)
    }

    /// Takes from `other` what it says.
    pub fn take(&mut self, other: &Look) {
        macro_rules! take {
            ($($field:ident),*) => { $(if other.$field.is_some() { self.$field.clone_from(&other.$field); })* };
        }
        take!(bold, italic, color, fill, border, align, wrap, format);
    }
}

/// A range of cells: rows and columns from 0, both ends inside.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Range {
    rows: (usize, usize),
    columns: (usize, usize),
}

/// A row, a column or both, as one end of a range names them.
fn end(text: &str) -> Option<(Option<usize>, Option<usize>)> {
    let letters = text.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (letters, digits) = text.split_at(letters);
    if letters.len() > 3 || digits.len() > 7 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let column = (!letters.is_empty()).then(|| {
        letters.bytes().fold(0usize, |n, b| {
            n * 26 + usize::from(b.to_ascii_uppercase() - b'A') + 1
        })
    });
    let row = (!digits.is_empty())
        .then(|| digits.parse::<usize>().ok())
        .flatten();
    if column.is_none() && row.is_none() || digits.is_empty() != row.is_none() {
        return None;
    }
    if column.is_some_and(|c| c > COLUMNS) || row.is_some_and(|r| r == 0 || r > ROWS) {
        return None;
    }
    Some((row.map(|r| r - 1), column.map(|c| c - 1)))
}

impl Range {
    /// Reads `A1`, `A1:C3`, whole columns `B:D` or `B`, whole rows `2:5` or `2`.
    pub fn parse(text: &str) -> Option<Range> {
        let (from, to) = text.split_once(':').unwrap_or((text, text));
        let ((row0, column0), (row1, column1)) = (end(from)?, end(to)?);
        if row0.is_some() != row1.is_some() || column0.is_some() != column1.is_some() {
            return None;
        }
        let rows = (row0.unwrap_or(0), row1.unwrap_or(usize::MAX));
        let columns = (column0.unwrap_or(0), column1.unwrap_or(usize::MAX));
        (rows.0 <= rows.1 && columns.0 <= columns.1).then_some(Range { rows, columns })
    }

    /// Whether the range ends above `row`.
    pub fn above(&self, row: usize) -> bool {
        self.rows.1 < row
    }

    /// Whether the cell is in the range.
    pub fn has(&self, row: usize, column: usize) -> bool {
        row >= self.rows.0
            && row <= self.rows.1
            && column >= self.columns.0
            && column <= self.columns.1
    }

    /// The first column of the range, from 0.
    pub fn first_column(&self) -> usize {
        self.columns.0
    }

    /// Whether the two ranges share a cell.
    pub fn overlaps(&self, other: &Range) -> bool {
        self.rows.0 <= other.rows.1
            && other.rows.0 <= self.rows.1
            && self.columns.0 <= other.columns.1
            && other.columns.0 <= self.columns.1
    }

    /// The first and the last row, and the first and the last column, from 0.
    pub fn ends(&self) -> ((usize, usize), (usize, usize)) {
        (self.rows, self.columns)
    }

    /// Whether the range names cells at both ends, as a merged range must.
    pub fn is_cells(&self) -> bool {
        self.rows.1 != usize::MAX && self.columns.1 != usize::MAX
    }
}

/// The format of a date and of a date with a time.
const DATE: &str = "yyyy\\-mm\\-dd";
const DATE_TIME: &str = "yyyy\\-mm\\-dd\\ hh:mm:ss";

/// The styles of a workbook that is being written, made as cells need them.
pub struct Looks {
    /// The rules of the sheet that is being written, in the caller's order:
    /// of two that say the same property, the later counts.
    rules: Vec<(Range, Look)>,
    /// For the rules a cell is under and its kind, the style.
    known: Vec<(u64, Kind, u32)>,
    /// The styles, by their place in `cellXfs`; the first is no style.
    styles: Vec<Look>,
    /// The looks of conditional formats, by their place in `dxfs`.
    conditional: Vec<Look>,
}

impl Default for Looks {
    fn default() -> Self {
        Looks {
            rules: Vec::new(),
            known: Vec::new(),
            styles: vec![Look::default()],
            conditional: Vec::new(),
        }
    }
}

impl Looks {
    /// Sets the rules for the next sheet: at most 64.
    pub fn rules(&mut self, rules: Vec<(Range, Look)>) -> Result<(), Error> {
        if rules.len() > 64 {
            return Err(Error::new("more than 64 --style for a sheet"));
        }
        self.rules = rules;
        self.known.clear();
        Ok(())
    }

    /// The style of the cell at `row` and `column`, from 0, of the kind `kind`.
    pub fn pick(&mut self, row: usize, column: usize, kind: Kind) -> Option<u32> {
        let mut under = 0u64;
        for (i, (range, _)) in self.rules.iter().enumerate() {
            if range.has(row, column) {
                under |= 1 << i;
            }
        }
        if let Some(&(_, _, style)) = self.known.iter().find(|k| k.0 == under && k.1 == kind) {
            return Some(style);
        }
        let mut look = Look::default();
        match kind {
            Kind::Plain => {}
            Kind::Date => look.format = Some(DATE.to_string()),
            Kind::DateTime => look.format = Some(DATE_TIME.to_string()),
            Kind::Header => look.bold = Some(true),
        }
        for (i, (_, rule)) in self.rules.iter().enumerate() {
            // A number format for a column is not one for its dates.
            if under & (1 << i) != 0 {
                let format = look.format.clone();
                look.take(rule);
                if matches!(kind, Kind::Date | Kind::DateTime)
                    && rule.format.as_deref().is_some_and(|f| !is_date_format(f))
                {
                    look.format = format;
                }
            }
        }
        let style = match self.styles.iter().position(|s| *s == look) {
            Some(at) => at,
            None => {
                self.styles.push(look);
                self.styles.len() - 1
            }
        } as u32;
        self.known.push((under, kind, style));
        Some(style)
    }

    /// The number of a look for a conditional format, among those of the
    /// workbook.
    pub fn conditional(&mut self, look: &Look) -> usize {
        match self.conditional.iter().position(|known| known == look) {
            Some(at) => at,
            None => {
                self.conditional.push(look.clone());
                self.conditional.len() - 1
            }
        }
    }

    /// The part `xl/styles.xml` for the styles that were picked.
    pub fn styles_xml(&self) -> String {
        let escape = |text: &str| {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('"', "&quot;")
        };
        let mut formats: Vec<&str> = Vec::new();
        let mut fonts: Vec<(bool, bool, Option<&str>)> = vec![(false, false, None)];
        let mut fills: Vec<&str> = Vec::new();
        let mut xfs = String::new();
        for look in &self.styles {
            let format = look.format.as_deref().map_or(0, |format| {
                let at = formats
                    .iter()
                    .position(|f| *f == format)
                    .unwrap_or_else(|| {
                        formats.push(format);
                        formats.len() - 1
                    });
                164 + at
            });
            let font = (
                look.bold == Some(true),
                look.italic == Some(true),
                look.color.as_deref(),
            );
            let font = fonts.iter().position(|f| *f == font).unwrap_or_else(|| {
                fonts.push(font);
                fonts.len() - 1
            });
            // The first two fills are the format's own.
            let fill = look.fill.as_deref().map_or(0, |fill| {
                2 + fills.iter().position(|f| *f == fill).unwrap_or_else(|| {
                    fills.push(fill);
                    fills.len() - 1
                })
            });
            let border = usize::from(look.border == Some(true));
            xfs.push_str(&format!(
                "<xf numFmtId=\"{format}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\" xfId=\"0\" applyNumberFormat=\"1\" applyFont=\"1\" applyFill=\"1\" applyBorder=\"1\""
            ));
            if look.align.is_some() || look.wrap == Some(true) {
                xfs.push_str(" applyAlignment=\"1\"><alignment");
                if let Some(align) = look.align {
                    xfs.push_str(&format!(" horizontal=\"{align}\""));
                }
                if look.wrap == Some(true) {
                    xfs.push_str(" wrapText=\"1\" vertical=\"top\"");
                }
                xfs.push_str("/></xf>");
            } else {
                xfs.push_str("/>");
            }
        }
        let mut out = format!("{HEAD}<styleSheet xmlns=\"{MAIN}\">");
        if !formats.is_empty() {
            out.push_str(&format!("<numFmts count=\"{}\">", formats.len()));
            for (i, format) in formats.iter().enumerate() {
                out.push_str(&format!(
                    "<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>",
                    164 + i,
                    escape(format)
                ));
            }
            out.push_str("</numFmts>");
        }
        out.push_str(&format!("<fonts count=\"{}\">", fonts.len()));
        for (bold, italic, color) in &fonts {
            out.push_str("<font>");
            if *bold {
                out.push_str("<b/>");
            }
            if *italic {
                out.push_str("<i/>");
            }
            out.push_str("<sz val=\"11\"/>");
            if let Some(color) = color {
                out.push_str(&format!("<color rgb=\"FF{color}\"/>"));
            }
            out.push_str("<name val=\"Calibri\"/></font>");
        }
        out.push_str(&format!(
            "</fonts><fills count=\"{}\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill>",
            fills.len() + 2
        ));
        for fill in &fills {
            out.push_str(&format!("<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{fill}\"/><bgColor indexed=\"64\"/></patternFill></fill>"));
        }
        out.push_str("</fills><borders count=\"2\"><border><left/><right/><top/><bottom/><diagonal/></border>\
<border><left style=\"thin\"><color auto=\"1\"/></left><right style=\"thin\"><color auto=\"1\"/></right><top style=\"thin\"><color auto=\"1\"/></top><bottom style=\"thin\"><color auto=\"1\"/></bottom><diagonal/></border></borders>\
<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>");
        out.push_str(&format!(
            "<cellXfs count=\"{}\">{xfs}</cellXfs>",
            self.styles.len()
        ));
        out.push_str("<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>");
        if !self.conditional.is_empty() {
            out.push_str(&format!("<dxfs count=\"{}\">", self.conditional.len()));
            for look in &self.conditional {
                out.push_str(&dxf(look));
            }
            out.push_str("</dxfs>");
        }
        out.push_str("</styleSheet>");
        out
    }
}

/// The look of a conditional format, as the styles of a workbook hold it.
pub fn dxf(look: &Look) -> String {
    let mut out = String::from("<dxf>");
    if look.bold.is_some() || look.italic.is_some() || look.color.is_some() {
        out.push_str("<font>");
        if look.bold == Some(true) {
            out.push_str("<b/>");
        }
        if look.italic == Some(true) {
            out.push_str("<i/>");
        }
        if let Some(color) = &look.color {
            out.push_str(&format!("<color rgb=\"FF{color}\"/>"));
        }
        out.push_str("</font>");
    }
    if let Some(fill) = &look.fill {
        out.push_str(&format!(
            "<fill><patternFill><bgColor rgb=\"FF{fill}\"/></patternFill></fill>"
        ));
    }
    if look.border == Some(true) {
        out.push_str("<border><left style=\"thin\"><color auto=\"1\"/></left><right style=\"thin\"><color auto=\"1\"/></right><top style=\"thin\"><color auto=\"1\"/></top><bottom style=\"thin\"><color auto=\"1\"/></bottom></border>");
    }
    out.push_str("</dxf>");
    out
}

/// Whether a number format writes a date or a time: it has one of the
/// letters of one outside quotes and brackets.
pub fn is_date_format(code: &str) -> bool {
    let mut quoted = false;
    let mut bracket = false;
    let mut escaped = false;
    for c in code.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' || c == '_' || c == '*' {
            escaped = !quoted;
        } else if c == '"' {
            quoted = !quoted;
        } else if quoted {
            continue;
        } else if c == '[' {
            bracket = true;
        } else if c == ']' {
            bracket = false;
        } else if !bracket && matches!(c.to_ascii_lowercase(), 'd' | 'm' | 'y' | 'h' | 's') {
            return true;
        }
    }
    false
}
