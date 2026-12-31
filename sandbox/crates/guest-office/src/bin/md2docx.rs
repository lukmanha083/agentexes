//! `md2docx`: writes a Word document (`.docx`) from text in Markdown.
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.21).
//!
//! ```text
//! md2docx [--number-headings] [--page-numbers] [--letter] [--font NAME]
//!         [--size POINTS] INPUT OUTPUT
//! ```
//!
//! INPUT is a file, or `-` for standard input. What is read of Markdown:
//! headings (`#` to `######`), a title (`% Title` as the first line),
//! paragraphs, lists with `-` or `1.` in levels by their indent, tables of
//! lines that begin with `|`, quotations (`>`), code between lines of
//! three backticks, a page break (`---` alone on a line), and in a line
//! `**bold**`, `*italic*`, `` `code` ``, `~~struck~~`, `[text](address)`
//! and `\` before a character that is to stand for itself. Two spaces or a
//! `\` at the end of a line break the line. Anything else is text.
//!
//! A picture is a line of its own, `![Caption](file.png)`, a PNG or a
//! JPEG seen from the folder of INPUT, with `{width=12cm}` after it for
//! another width than its own. A chart is a block that begins with
//! ` ```chart ` and the words of `csv2xlsx --chart` (without `at=` and
//! `rows=`; `size=14x8` in centimetres, `caption=`, `noheader`) and holds
//! its figures as lines of CSV. Captions are numbered ("Figure 1: …")
//! unless `--no-caption-numbers` (contract 04).
//!
//! A line `{table: style=bands; header; widths=4,2,2; align=l,r,r;
//! caption=…}` before a table sets its look; a line `[[toc]]` is the list
//! of the headings, which Word fills with their pages. `--header` and
//! `--footer` take a text in which `{page}` and `{pages}` are numbers;
//! `--landscape`, `--paper letter` and `--margins 2.5cm` set the page.
//!
//! `--number-headings` numbers the headings as clauses: 1., 1.1, 1.1.1.
//! `--page-numbers` puts the page number at the foot of each page.
//! The page is A4, or with `--letter` US Letter; the type is Calibri 11.

use std::io::Read;
use std::process::ExitCode;

use guest_office::figure::{self, CM, Media, length};
use guest_office::markdown::{Type, cells, fence, fence_ends, item, spans};
use guest_office::{Error, finish, zip};

const USAGE: &str = "usage: md2docx [--number-headings] [--page-numbers] [--header TEXT] [--footer TEXT] [--no-caption-numbers] [--paper a4|letter] [--landscape] [--margins 2.5cm] [--font NAME] [--size POINTS] INPUT OUTPUT";

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const TYPES: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

/// No more input than this is read.
const LIMIT: usize = 8 << 20;
/// The list of bullets, and the first of the numbered lists.
const BULLETS: usize = 1;
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006";
/// A point of a picture, at 96 to an inch, in the lengths of a drawing.
const POINT: u64 = 9_525;

fn escaped(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // What XML cannot hold.
            c if (c as u32) < 0x20 && c != '\t' => {}
            c => out.push(c),
        }
    }
}

/// What is written of the document so far.
#[derive(Default)]
struct Document {
    body: String,
    /// The addresses of links, in the order of their relationships.
    links: Vec<String>,
    /// How many numbered lists there are.
    lists: usize,
    /// The pictures and the charts.
    media: Media,
    /// How many pictures and charts stand in the text, and how many of
    /// them have a caption.
    drawn: usize,
    figures: usize,
    /// The width and the height of the text on a page.
    width: u64,
    height: u64,
    /// Whether captions are numbered.
    numbered: bool,
    /// How many tables have a caption.
    tables: usize,
    /// The width of the text in twentieths of a point.
    measure: u64,
    /// The headings: level and text; and whether a list of them is asked for.
    headings: Vec<(usize, String)>,
    contents: bool,
}

/// What stands in the text where the list of headings goes, until all
/// headings are read.
const CONTENTS: &str = "\u{1}contents\u{1}";

/// The look of a table, as the line before it says it.
#[derive(Default)]
struct Look {
    /// `grid`, `plain` or `bands`.
    style: String,
    /// The first row is a header, and shaded.
    header: bool,
    /// The widths of the columns, as parts of the whole.
    widths: Vec<f64>,
    /// How the columns are aligned: `l`, `c`, `r`.
    align: Vec<char>,
    caption: String,
}

impl Look {
    /// Reads `{table: style=bands; header; widths=4,2,2; align=l,r,r}`.
    fn parse(line: &str) -> Option<Result<Look, Error>> {
        let said = line.strip_prefix("{table:")?.strip_suffix('}')?;
        let mut look = Look {
            style: "grid".to_string(),
            ..Look::default()
        };
        for part in said
            .split(';')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            let (key, value) = (key.trim(), value.trim());
            match key {
                "style" if matches!(value, "grid" | "plain" | "bands") => {
                    look.style = value.to_string();
                }
                "header" if value.is_empty() => look.header = true,
                "caption" => look.caption = value.to_string(),
                "widths" => {
                    let widths: Option<Vec<f64>> = value
                        .split(',')
                        .map(|part| {
                            part.trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|n| *n > 0.0 && *n <= 1000.0)
                        })
                        .collect();
                    match widths {
                        Some(widths) => look.widths = widths,
                        None => {
                            return Some(Err(Error::new(format!(
                                "widths={value} is not the widths of the columns as parts of the whole, as widths=4,2,2 is"
                            ))));
                        }
                    }
                }
                "align" => {
                    let align: Option<Vec<char>> = value
                        .split(',')
                        .map(|part| match part.trim() {
                            "l" | "left" => Some('l'),
                            "c" | "center" | "centre" => Some('c'),
                            "r" | "right" => Some('r'),
                            _ => None,
                        })
                        .collect();
                    match align {
                        Some(align) => look.align = align,
                        None => {
                            return Some(Err(Error::new(format!(
                                "align={value} is not l, c or r for each column, as align=l,r,r is"
                            ))));
                        }
                    }
                }
                _ => {
                    return Some(Err(Error::new(format!(
                        "\"{part}\" is not said of a table; that is style=grid, plain or bands, header, widths=4,2,2, align=l,r,r and caption=…"
                    ))));
                }
            }
        }
        Some(Ok(look))
    }
}

/// Whether the text of a cell is a number: digits with a sign, points,
/// commas, a sign of a currency or of a hundredth.
fn numeric(text: &str) -> bool {
    let text = text.trim();
    text.chars().any(|c| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || " .,+-−%€$£()".contains(c))
}

/// The runs of a field with the result `shown`.
fn field(code: &str, shown: &str) -> String {
    format!(
        "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> {code} </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>{shown}</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r>"
    )
}

/// The part of a header (`hdr`) or a footer (`ftr`) with the text `text`,
/// in which `{page}` is the page's number and `{pages}` how many there are.
fn band(kind: &str, style: &str, text: &str) -> String {
    let mut runs = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let next = [("{page}", "PAGE"), ("{pages}", "NUMPAGES")]
            .iter()
            .filter_map(|(word, code)| Some((rest.find(word)?, *word, *code)))
            .min();
        let (at, word, code) = next.unwrap_or((rest.len(), "", ""));
        if at > 0 {
            runs.push_str("<w:r><w:t xml:space=\"preserve\">");
            escaped(&rest[..at], &mut runs);
            runs.push_str("</w:t></w:r>");
        }
        if !code.is_empty() {
            runs.push_str(&field(code, "1"));
        }
        rest = &rest[at + word.len()..];
    }
    format!(
        "{HEAD}<w:{kind} xmlns:w=\"{W}\"><w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr>{runs}</w:p></w:{kind}>"
    )
}

impl Document {
    fn run(&mut self, text: &str, how: Type, link: bool) {
        if text.is_empty() {
            return;
        }
        self.body.push_str("<w:r>");
        if how != Type::default() || link {
            self.body.push_str("<w:rPr>");
            if link {
                self.body.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
            }
            if how.code {
                self.body.push_str("<w:rFonts w:ascii=\"Courier New\" w:hAnsi=\"Courier New\" w:cs=\"Courier New\"/>");
            }
            if how.bold {
                self.body.push_str("<w:b/>");
            }
            if how.italic {
                self.body.push_str("<w:i/>");
            }
            if how.struck {
                self.body.push_str("<w:strike/>");
            }
            self.body.push_str("</w:rPr>");
        }
        // A line break in the text is one in the document.
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.body.push_str("<w:br/>");
            }
            if !line.is_empty() {
                self.body.push_str("<w:t xml:space=\"preserve\">");
                escaped(line, &mut self.body);
                self.body.push_str("</w:t>");
            }
        }
        self.body.push_str("</w:r>");
    }

    /// Writes the text of a line with what Markdown marks in it.
    fn inline(&mut self, text: &str, base: Type) {
        for span in spans(text, base) {
            match span.link {
                Some(address) => {
                    self.links.push(address);
                    self.body.push_str(&format!(
                        "<w:hyperlink r:id=\"rIdLink{}\">",
                        self.links.len()
                    ));
                    self.run(&span.text, span.how, true);
                    self.body.push_str("</w:hyperlink>");
                }
                None => self.run(&span.text, span.how, false),
            }
        }
    }

    /// A paragraph with the properties `properties` and the text `text`.
    fn paragraph(&mut self, properties: &str, text: &str, base: Type) {
        self.body.push_str("<w:p>");
        if !properties.is_empty() {
            self.body.push_str("<w:pPr>");
            self.body.push_str(properties);
            self.body.push_str("</w:pPr>");
        }
        self.inline(text, base);
        self.body.push_str("</w:p>");
    }

    /// A paragraph that holds what `graphic` draws, so wide and so high,
    /// in the middle of the line, and under it its caption.
    fn figure(&mut self, graphic: &str, (wide, high): (u64, u64), name: &str, caption: &str) {
        self.drawn += 1;
        let mut described = String::new();
        escaped(caption, &mut described);
        self.body.push_str(&format!(
            "<w:p><w:pPr>{}<w:jc w:val=\"center\"/></w:pPr><w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{wide}\" cy=\"{high}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/><wp:docPr id=\"{}\" name=\"{name} {}\" descr=\"{described}\"/><wp:cNvGraphicFramePr/>{graphic}</wp:inline></w:drawing></w:r></w:p>",
            if caption.is_empty() { "" } else { "<w:keepNext/>" },
            self.drawn,
            self.drawn
        ));
        if caption.is_empty() {
            return;
        }
        self.figures += 1;
        self.caption("Figure", self.figures, caption, false);
    }

    /// A caption: "Figure 3: …" under a picture, "Table 2: …" over a table,
    /// which it then stays with.
    fn caption(&mut self, kind: &str, number: usize, text: &str, over: bool) {
        self.body.push_str(&format!(
            "<w:p><w:pPr><w:pStyle w:val=\"Caption\"/>{}</w:pPr>",
            if over { "<w:keepNext/>" } else { "" }
        ));
        if self.numbered {
            // A field that counts them, with the number it has.
            self.body.push_str(&format!(
                "<w:r><w:t xml:space=\"preserve\">{kind} </w:t></w:r>{}<w:r><w:t xml:space=\"preserve\">: </w:t></w:r>",
                field(&format!("SEQ {kind} \\* ARABIC"), &number.to_string())
            ));
        }
        self.inline(text, Type::default());
        self.body.push_str("</w:p>");
    }

    /// A table with the look the line before it asked for.
    fn styled(&mut self, rows: &[Vec<String>], header: bool, look: &Look) {
        let columns = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .clamp(1, COLUMNS);
        if !look.caption.is_empty() {
            self.tables += 1;
            self.caption("Table", self.tables, &look.caption, true);
        }
        // The widths of the columns: the parts asked for, of the width of
        // the text; a column that was given none has a part of 1.
        let part = |c: usize| look.widths.get(c).copied().unwrap_or(1.0);
        let sum: f64 = (0..columns).map(part).sum();
        let measure = self.measure as f64;
        let wide = |c: usize| ((measure * part(c) / sum).round() as u64).max(1);
        self.body.push_str("<w:tbl><w:tblPr>");
        if look.style == "grid" {
            self.body.push_str("<w:tblStyle w:val=\"TableGrid\"/>");
        }
        self.body.push_str("<w:tblW w:w=\"5000\" w:type=\"pct\"/>");
        if look.style == "bands" {
            self.body.push_str("<w:tblBorders><w:top w:val=\"single\" w:sz=\"8\" w:space=\"0\" w:color=\"auto\"/><w:bottom w:val=\"single\" w:sz=\"8\" w:space=\"0\" w:color=\"auto\"/></w:tblBorders>");
        }
        if !look.widths.is_empty() {
            self.body.push_str("<w:tblLayout w:type=\"fixed\"/>");
        }
        self.body.push_str("</w:tblPr><w:tblGrid>");
        for c in 0..columns {
            self.body
                .push_str(&format!("<w:gridCol w:w=\"{}\"/>", wide(c)));
        }
        self.body.push_str("</w:tblGrid>");
        let header = header || look.header;
        // A column of numbers: every cell under the header that is not
        // empty is one. Its header stands over them.
        let numbers: Vec<bool> = (0..columns)
            .map(|c| {
                let mut cells = rows
                    .iter()
                    .skip(usize::from(header))
                    .filter_map(|row| row.get(c))
                    .filter(|cell| !cell.trim().is_empty())
                    .peekable();
                cells.peek().is_some() && cells.all(|cell| numeric(cell))
            })
            .collect();
        for (r, row) in rows.iter().enumerate() {
            let head = header && r == 0;
            self.body.push_str("<w:tr>");
            if head {
                self.body.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            let fill = if head && look.header {
                "D9E2F3"
            } else if look.style == "bands" && (r + usize::from(!header)) % 2 == 0 && !head {
                "F2F2F2"
            } else {
                ""
            };
            for (c, &number) in numbers.iter().enumerate() {
                self.body.push_str(&format!(
                    "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/>",
                    wide(c)
                ));
                if !fill.is_empty() {
                    self.body.push_str(&format!(
                        "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{fill}\"/>"
                    ));
                }
                self.body.push_str("</w:tcPr>");
                let how = Type {
                    bold: head,
                    ..Type::default()
                };
                let text = row.get(c).map_or("", String::as_str);
                // Numbers stand at the right unless the line says where.
                let side = match look.align.get(c) {
                    Some('l') => "",
                    Some('c') => "<w:jc w:val=\"center\"/>",
                    Some(_) => "<w:jc w:val=\"right\"/>",
                    None if number => "<w:jc w:val=\"right\"/>",
                    None => "",
                };
                self.paragraph(&format!("<w:spacing w:after=\"0\"/>{side}"), text, how);
                self.body.push_str("</w:tc>");
            }
            self.body.push_str("</w:tr>");
        }
        self.body.push_str("</w:tbl>");
    }

    /// The picture of the file `file`, with the caption `caption`; `said`
    /// is what stood in braces after it.
    fn picture(&mut self, caption: &str, file: &str, said: &str) -> Result<(), Error> {
        let (at, wide, high) = self.media.picture(file)?;
        // Its own size, or the width asked for; no wider than the text,
        // and no higher than most of a page.
        let own = (u64::from(wide) * POINT, u64::from(high) * POINT);
        let mut wide = figure::width(said, file)?.unwrap_or(own.0 as f64);
        let ratio = own.1 as f64 / own.0 as f64;
        wide = wide.min(self.width as f64);
        if wide * ratio > self.height as f64 * 0.8 {
            wide = self.height as f64 * 0.8 / ratio;
        }
        let size = (
            (wide.round() as u64).max(1),
            ((wide * ratio).round() as u64).max(1),
        );
        let graphic = format!(
            "<a:graphic xmlns:a=\"{DRAWING}/main\"><a:graphicData uri=\"{DRAWING}/picture\"><pic:pic xmlns:pic=\"{DRAWING}/picture\"><pic:nvPicPr><pic:cNvPr id=\"0\" name=\"{}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"rIdImage{}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>",
            self.media.pictures[at].1,
            at + 1,
            size.0,
            size.1
        );
        self.figure(&graphic, size, "Picture", caption);
        Ok(())
    }

    /// The chart that the words `spec` describe, of the figures `csv`.
    fn chart(&mut self, spec: &str, csv: &str) -> Result<(), Error> {
        let said = self.media.chart(spec, csv)?;
        let (size, caption) = (said.size.unwrap_or((15.0 * CM, 8.0 * CM)), &said.caption);
        // No wider than the text.
        let scale = (self.width as f64 / size.0).min(1.0);
        let size = (
            (size.0 * scale).round() as u64,
            (size.1 * scale).round() as u64,
        );
        let graphic = format!(
            "<a:graphic xmlns:a=\"{DRAWING}/main\"><a:graphicData uri=\"{DRAWING}/chart\"><c:chart xmlns:c=\"{DRAWING}/chart\" r:id=\"rIdChart{}\"/></a:graphicData></a:graphic>",
            self.media.charts.len()
        );
        self.figure(&graphic, size, "Chart", caption);
        Ok(())
    }

    fn table(&mut self, rows: &[Vec<String>], header: bool) {
        let columns = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .clamp(1, COLUMNS);
        self.body.push_str("<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/><w:tblW w:w=\"5000\" w:type=\"pct\"/></w:tblPr><w:tblGrid>");
        for _ in 0..columns {
            self.body
                .push_str(&format!("<w:gridCol w:w=\"{}\"/>", 9000 / columns));
        }
        self.body.push_str("</w:tblGrid>");
        for (r, row) in rows.iter().enumerate() {
            let head = header && r == 0;
            self.body.push_str("<w:tr>");
            if head {
                self.body.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            for c in 0..columns {
                self.body.push_str("<w:tc>");
                let how = Type {
                    bold: head,
                    ..Type::default()
                };
                let text = row.get(c).map_or("", String::as_str);
                self.paragraph("<w:spacing w:after=\"0\"/>", text, how);
                self.body.push_str("</w:tc>");
            }
            self.body.push_str("</w:tr>");
        }
        // A table is followed by a paragraph, or two tables would be one.
        self.body.push_str("</w:tbl>");
    }
}

/// The columns a table of Word can have.
const COLUMNS: usize = 63;

/// Writes the Markdown `input` into `document`.
fn body(input: &str, document: &mut Document) -> Result<(), Error> {
    let lines: Vec<&str> = input.lines().collect();
    let mut i = 0;
    // The text of the paragraph that is being read.
    let mut open = String::new();
    // The look the line before a table asked for.
    let mut pending: Option<Look> = None;
    let close = |open: &mut String, document: &mut Document| {
        if !open.is_empty() {
            document.paragraph("", open.trim_end(), Type::default());
            open.clear();
        }
    };
    if let Some(title) = lines.first().and_then(|l| l.strip_prefix("% ")) {
        document.paragraph("<w:pStyle w:val=\"Title\"/>", title.trim(), Type::default());
        i = 1;
    }
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            close(&mut open, document);
            i += 1;
        } else if let Some((caption, file, said)) = figure::line(trimmed) {
            close(&mut open, document);
            document
                .picture(caption, file, said)
                .map_err(|e| Error::new(format!("line {}: {}", i + 1, e.message())))?;
            i += 1;
        } else if let Some(spec) = trimmed
            .strip_prefix("```chart")
            .filter(|spec| spec.starts_with([' ', '\t']))
        {
            close(&mut open, document);
            let from = i;
            let mut csv = String::new();
            i += 1;
            while i < lines.len() && !fence_ends(lines[i], 3) {
                csv.push_str(lines[i]);
                csv.push('\n');
                i += 1;
            }
            i += 1;
            document.chart(spec, &csv).map_err(|e| {
                Error::new(format!("the chart of line {}: {}", from + 1, e.message()))
            })?;
        } else if let Some(marks) = fence(trimmed) {
            close(&mut open, document);
            i += 1;
            while i < lines.len() && !fence_ends(lines[i], marks) {
                let how = Type {
                    code: true,
                    ..Type::default()
                };
                document
                    .body
                    .push_str("<w:p><w:pPr><w:pStyle w:val=\"Code\"/></w:pPr>");
                document.run(lines[i], how, false);
                document.body.push_str("</w:p>");
                i += 1;
            }
            i += 1;
        } else if let Some(level) = (1..=6)
            .rev()
            .find(|&n| trimmed.starts_with(&"#".repeat(n)) && trimmed[n..].starts_with([' ', '\t']))
        {
            close(&mut open, document);
            let text = trimmed[level..].trim().trim_end_matches('#').trim_end();
            let plain: String = spans(text, Type::default())
                .iter()
                .map(|span| span.text.as_str())
                .collect();
            document.headings.push((level, plain));
            document.paragraph(
                &format!("<w:pStyle w:val=\"Heading{level}\"/>"),
                text,
                Type::default(),
            );
            i += 1;
        } else if trimmed.len() >= 3
            && (trimmed.chars().all(|c| c == '-')
                || trimmed.chars().all(|c| c == '*')
                || trimmed.chars().all(|c| c == '_'))
        {
            close(&mut open, document);
            document
                .body
                .push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>");
            i += 1;
        } else if trimmed == "[[toc]]" {
            close(&mut open, document);
            document.contents = true;
            document.body.push_str(CONTENTS);
            i += 1;
        } else if let Some(look) = Look::parse(trimmed).filter(|_| {
            lines
                .get(i + 1)
                .is_some_and(|next| next.trim().starts_with('|'))
        }) {
            close(&mut open, document);
            pending =
                Some(look.map_err(|e| Error::new(format!("line {}: {}", i + 1, e.message())))?);
            i += 1;
        } else if trimmed.starts_with('|') {
            close(&mut open, document);
            let mut rows: Vec<Vec<String>> = Vec::new();
            let mut header = false;
            let from = i;
            while i < lines.len() && lines[i].trim().starts_with('|') {
                let row = cells(lines[i]);
                let rule = row
                    .iter()
                    .all(|c| !c.is_empty() && c.chars().all(|c| c == '-' || c == ':' || c == ' '))
                    && row.iter().any(|c| c.contains('-'));
                if rule {
                    header = rows.len() == 1 || header;
                } else {
                    rows.push(row);
                }
                i += 1;
            }
            // More columns than a table of Word has would be left out.
            let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
            if columns > COLUMNS {
                return Err(Error::new(format!(
                    "the table of line {}: {columns} columns, and a table has {COLUMNS} at most",
                    from + 1
                )));
            }
            match pending.take() {
                Some(look) => document.styled(&rows, header, &look),
                None => document.table(&rows, header),
            }
            document
                .body
                .push_str("<w:p><w:pPr><w:spacing w:after=\"0\"/></w:pPr></w:p>");
        } else if let Some(text) = trimmed.strip_prefix('>') {
            close(&mut open, document);
            let mut quoted = text.trim().to_string();
            i += 1;
            while let Some(more) = lines.get(i).and_then(|l| l.trim().strip_prefix('>')) {
                quoted.push(if more.trim().is_empty() { '\n' } else { ' ' });
                quoted.push_str(more.trim());
                i += 1;
            }
            document.paragraph("<w:pStyle w:val=\"Quote\"/>", &quoted, Type::default());
        } else if item(line).is_some() && open.is_empty() {
            // A list: its items, and under an item the lines that go on.
            let mut indents: Vec<usize> = Vec::new();
            let mut numbered: Vec<Option<usize>> = Vec::new();
            while i < lines.len() {
                let Some((indent, is_numbered, text)) = item(lines[i]) else {
                    break;
                };
                while indents.last().is_some_and(|&last| last > indent) {
                    indents.pop();
                }
                if indents.last().is_none_or(|&last| last < indent) && indents.len() < 9 {
                    indents.push(indent);
                }
                let level = indents.len().saturating_sub(1);
                // A numbered list counts from 1; its lower levels with it.
                numbered.truncate(level + 1);
                numbered.resize(level + 1, None);
                let list = if is_numbered {
                    let outer = numbered[..level].iter().rev().find_map(|n| *n);
                    *numbered[level].get_or_insert_with(|| {
                        outer.unwrap_or_else(|| {
                            document.lists += 1;
                            BULLETS + document.lists
                        })
                    })
                } else {
                    numbered[level] = None;
                    BULLETS
                };
                let mut whole = text.to_string();
                i += 1;
                while let Some(more) = lines.get(i).filter(|l| {
                    !l.trim().is_empty() && item(l).is_none() && l.starts_with([' ', '\t'])
                }) {
                    whole.push(' ');
                    whole.push_str(more.trim());
                    i += 1;
                }
                document.paragraph(
                    &format!("<w:pStyle w:val=\"ListParagraph\"/><w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{list}\"/></w:numPr>"),
                    &whole,
                    Type::default(),
                );
            }
        } else {
            // A line of a paragraph; two spaces or `\` at its end break it.
            let broken = line.ends_with("  ") || trimmed.ends_with('\\');
            let text = trimmed.strip_suffix('\\').unwrap_or(trimmed).trim_end();
            if !open.is_empty() && !open.ends_with('\n') {
                open.push(' ');
            }
            open.push_str(text);
            if broken {
                open.push('\n');
            }
            i += 1;
        }
    }
    close(&mut open, document);
    if document.contents {
        // The list of the headings to the third level: a field that Word
        // fills with their pages, and until then the headings themselves.
        let mut list = String::from(
            "<w:p><w:pPr><w:pStyle w:val=\"TOC1\"/></w:pPr><w:r><w:fldChar w:fldCharType=\"begin\" w:dirty=\"true\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> TOC \\o \"1-3\" \\h \\z \\u </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>",
        );
        let mut first = true;
        for (level, text) in document.headings.iter().filter(|(level, _)| *level <= 3) {
            if !first {
                list.push_str(&format!(
                    "</w:p><w:p><w:pPr><w:pStyle w:val=\"TOC{level}\"/></w:pPr>"
                ));
            } else if *level > 1 {
                list = list.replacen("TOC1", &format!("TOC{level}"), 1);
            }
            first = false;
            list.push_str("<w:r><w:t xml:space=\"preserve\">");
            escaped(text, &mut list);
            list.push_str("</w:t></w:r>");
        }
        list.push_str("<w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>");
        document.body = document
            .body
            .replacen(CONTENTS, &list, 1)
            .replace(CONTENTS, "");
    }
    Ok(())
}

/// What the caller chose.
struct Choice<'a> {
    number_headings: bool,
    page_numbers: bool,
    letter: bool,
    font: &'a str,
    /// The size of the type, in half points.
    size: u32,
    /// The texts at the head and at the foot of each page.
    header: Option<&'a str>,
    footer: Option<&'a str>,
    landscape: bool,
    /// The margins, in twentieths of a point.
    margins: u64,
}

fn styles(choice: &Choice, heading_list: usize, captions: bool, contents: Option<u64>) -> String {
    let mut font = String::new();
    escaped(choice.font, &mut font);
    let size = choice.size;
    let mut out = format!(
        "{HEAD}<w:styles xmlns:w=\"{W}\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\" w:eastAsia=\"{font}\" w:cs=\"{font}\"/><w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/></w:rPr></w:rPrDefault>\
<w:pPrDefault><w:pPr><w:spacing w:after=\"160\" w:line=\"259\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>\
<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>\
<w:style w:type=\"character\" w:default=\"1\" w:styleId=\"DefaultParagraphFont\"><w:name w:val=\"Default Paragraph Font\"/><w:uiPriority w:val=\"1\"/><w:semiHidden/></w:style>\
<w:style w:type=\"table\" w:default=\"1\" w:styleId=\"TableNormal\"><w:name w:val=\"Normal Table\"/><w:uiPriority w:val=\"99\"/><w:semiHidden/><w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/><w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"108\" w:type=\"dxa\"/><w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Title\"><w:name w:val=\"Title\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:after=\"240\"/><w:jc w:val=\"center\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"{}\"/><w:szCs w:val=\"{}\"/></w:rPr></w:style>",
        size + 14,
        size + 14
    );
    // Headings: each a little smaller than the one above it.
    for level in 1..=6u32 {
        let larger = size + 10u32.saturating_sub(level * 4).min(10);
        let list = if choice.number_headings {
            format!(
                "<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{heading_list}\"/></w:numPr>",
                level - 1
            )
        } else {
            String::new()
        };
        out.push_str(&format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"Heading{level}\"><w:name w:val=\"heading {level}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/>{list}<w:spacing w:before=\"240\" w:after=\"120\"/><w:outlineLvl w:val=\"{}\"/></w:pPr><w:rPr><w:b/>{}<w:sz w:val=\"{larger}\"/><w:szCs w:val=\"{larger}\"/></w:rPr></w:style>",
            level - 1,
            if level > 3 { "<w:i/>" } else { "" }
        ));
    }
    if let Some(measure) = contents {
        for level in 1..=3u64 {
            out.push_str(&format!(
                "<w:style w:type=\"paragraph\" w:styleId=\"TOC{level}\"><w:name w:val=\"toc {level}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:uiPriority w:val=\"39\"/><w:pPr><w:tabs><w:tab w:val=\"right\" w:leader=\"dot\" w:pos=\"{measure}\"/></w:tabs><w:spacing w:after=\"60\"/><w:ind w:left=\"{}\"/></w:pPr></w:style>",
                (level - 1) * 240
            ));
        }
    }
    if choice.header.is_some() {
        out.push_str("<w:style w:type=\"paragraph\" w:styleId=\"Header\"><w:name w:val=\"header\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"0\"/><w:jc w:val=\"center\"/></w:pPr></w:style>");
    }
    if captions {
        out.push_str("<w:style w:type=\"paragraph\" w:styleId=\"Caption\"><w:name w:val=\"caption\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:before=\"60\" w:after=\"240\"/><w:jc w:val=\"center\"/></w:pPr><w:rPr><w:i/><w:color w:val=\"595959\"/></w:rPr></w:style>");
    }
    out.push_str(
        "<w:style w:type=\"paragraph\" w:styleId=\"ListParagraph\"><w:name w:val=\"List Paragraph\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:after=\"80\"/><w:contextualSpacing/></w:pPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Quote\"><w:name w:val=\"Quote\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:ind w:left=\"720\" w:right=\"720\"/></w:pPr><w:rPr><w:i/></w:rPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Code\"><w:name w:val=\"Code\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"0\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Courier New\" w:hAnsi=\"Courier New\" w:cs=\"Courier New\"/></w:rPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Footer\"><w:name w:val=\"footer\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"0\"/><w:jc w:val=\"center\"/></w:pPr></w:style>\
<w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr></w:style>\
<w:style w:type=\"table\" w:styleId=\"TableGrid\"><w:name w:val=\"Table Grid\"/><w:basedOn w:val=\"TableNormal\"/><w:tblPr><w:tblBorders>",
    );
    for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
        out.push_str(&format!(
            "<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/>"
        ));
    }
    out.push_str("</w:tblBorders></w:tblPr></w:style></w:styles>");
    out
}

fn numbering(lists: usize, number_headings: bool) -> String {
    let mut out = format!("{HEAD}<w:numbering xmlns:w=\"{W}\">");
    let level = |i: usize, format: &str, text: &str, style: &str, hang: usize| {
        format!(
            "<w:lvl w:ilvl=\"{i}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/>{style}<w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"{hang}\"/></w:pPr></w:lvl>",
            if style.is_empty() {
                720 * (i + 1)
            } else {
                hang
            }
        )
    };
    // Bullets, then numbers as clauses of a contract have them, then headings.
    out.push_str(
        "<w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"hybridMultilevel\"/>",
    );
    for i in 0..9 {
        out.push_str(&level(i, "bullet", ["•", "–", "▪"][i % 3], "", 360));
    }
    out.push_str("</w:abstractNum><w:abstractNum w:abstractNumId=\"1\"><w:multiLevelType w:val=\"multilevel\"/>");
    for i in 0..9 {
        let (format, text) = [
            ("decimal", format!("%{}.", i + 1)),
            ("lowerLetter", format!("(%{})", i + 1)),
            ("lowerRoman", format!("(%{})", i + 1)),
        ][i % 3]
            .clone();
        out.push_str(&level(i, format, &text, "", 360));
    }
    out.push_str("</w:abstractNum><w:abstractNum w:abstractNumId=\"2\"><w:multiLevelType w:val=\"multilevel\"/>");
    for i in 0..9 {
        let text: String = (1..=i + 1).map(|n| format!("%{n}.")).collect();
        let text = if i == 0 {
            text
        } else {
            text.trim_end_matches('.').to_string()
        };
        let style = if i < 6 {
            format!("<w:pStyle w:val=\"Heading{}\"/>", i + 1)
        } else {
            String::new()
        };
        out.push_str(&level(i, "decimal", &text, &style, 432 + 144 * i));
    }
    out.push_str("</w:abstractNum>");
    out.push_str(&format!(
        "<w:num w:numId=\"{BULLETS}\"><w:abstractNumId w:val=\"0\"/></w:num>"
    ));
    // Every numbered list counts from 1.
    for list in 0..lists {
        out.push_str(&format!(
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/>",
            BULLETS + 1 + list
        ));
        for i in 0..9 {
            out.push_str(&format!(
                "<w:lvlOverride w:ilvl=\"{i}\"><w:startOverride w:val=\"1\"/></w:lvlOverride>"
            ));
        }
        out.push_str("</w:num>");
    }
    if number_headings {
        out.push_str(&format!(
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"2\"/></w:num>",
            BULLETS + 1 + lists
        ));
    }
    out.push_str("</w:numbering>");
    out
}

fn run(args: &[String]) -> Result<(), Error> {
    let usage = || Error::new(USAGE);
    let mut choice = Choice {
        number_headings: false,
        page_numbers: false,
        letter: false,
        font: "Calibri",
        size: 22,
        header: None,
        footer: None,
        landscape: false,
        margins: 1440,
    };
    let mut files = Vec::new();
    let mut numbered = true;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--number-headings" => choice.number_headings = true,
            "--page-numbers" => choice.page_numbers = true,
            "--letter" => choice.letter = true,
            "--landscape" => choice.landscape = true,
            "--paper" => match rest.next().map(String::as_str) {
                Some("a4") => choice.letter = false,
                Some("letter") => choice.letter = true,
                _ => return Err(Error::new("--paper takes a4 or letter")),
            },
            "--header" => choice.header = Some(rest.next().ok_or_else(usage)?),
            "--footer" => choice.footer = Some(rest.next().ok_or_else(usage)?),
            "--margins" => {
                // From half a centimetre to seven; a centimetre is 567
                // twentieths of a point.
                choice.margins = rest
                    .next()
                    .and_then(|text| length(text))
                    .map(|wide| (wide / 635.0).round() as u64)
                    .filter(|wide| (283..=3969).contains(wide))
                    .ok_or_else(|| {
                        Error::new("--margins takes a width from 0.5cm to 7cm, as 2.5cm or 1in")
                    })?;
            }
            "--no-caption-numbers" => numbered = false,
            "--font" => choice.font = rest.next().ok_or_else(usage)?,
            "--size" => {
                let points: f64 = rest
                    .next()
                    .and_then(|s| s.parse().ok())
                    .filter(|p| (6.0..=72.0).contains(p))
                    .ok_or_else(|| Error::new("--size takes a number of points from 6 to 72"))?;
                choice.size = (points * 2.0).round() as u32;
            }
            "-" => files.push("-"),
            other if other.starts_with("--") => return Err(usage()),
            other => files.push(other),
        }
    }
    let [input, output] = files[..] else {
        return Err(usage());
    };
    let mut data = Vec::new();
    if input == "-" {
        std::io::stdin()
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)?;
    } else {
        data = std::fs::read(input).map_err(|e| Error::new(format!("{input}: {e}")))?;
    }
    if data.len() > LIMIT {
        return Err(Error::new(format!("more than {} MiB of text", LIMIT >> 20)));
    }
    let text = String::from_utf8_lossy(&data);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);

    if choice.page_numbers {
        if choice.footer.is_some() {
            return Err(Error::new(
                "--page-numbers is --footer '{page}': say one of the two",
            ));
        }
        choice.footer = Some("{page}");
    }
    if [choice.header, choice.footer]
        .iter()
        .flatten()
        .any(|text| text.len() > 500 || text.contains('\n'))
    {
        return Err(Error::new(
            "--header and --footer take one line of up to 500 characters",
        ));
    }
    let (width, height): (u64, u64) = match (choice.letter, choice.landscape) {
        (true, false) => (12240, 15840),
        (true, true) => (15840, 12240),
        (false, false) => (11906, 16838),
        (false, true) => (16838, 11906),
    };
    let margins = choice.margins;
    // The text is what the margins leave; a twentieth of a point is 635
    // of a drawing's lengths.
    let mut document = Document {
        media: Media {
            folder: std::path::Path::new(input)
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default(),
            ..Media::default()
        },
        width: (width - 2 * margins) * 635,
        height: (height - 2 * margins) * 635,
        measure: width - 2 * margins,
        numbered,
        ..Document::default()
    };
    body(text, &mut document)?;
    let heading_list = BULLETS + 1 + document.lists;
    let drawing = if document.drawn > 0 {
        format!(" xmlns:wp=\"{DRAWING}/wordprocessingDrawing\"")
    } else {
        String::new()
    };
    let mut footer = String::new();
    if choice.header.is_some() {
        footer.push_str("<w:headerReference w:type=\"default\" r:id=\"rIdHeader\"/>");
    }
    if choice.footer.is_some() {
        footer.push_str("<w:footerReference w:type=\"default\" r:id=\"rIdFooter\"/>");
    }
    let orient = if choice.landscape {
        " w:orient=\"landscape\""
    } else {
        ""
    };
    // Header and footer stand half way into the margin, as before.
    let band_at = if margins == 1440 { 708 } else { margins / 2 };
    let whole = format!(
        "{HEAD}<w:document xmlns:w=\"{W}\" xmlns:r=\"{R}\"{drawing}><w:body>{}<w:sectPr>{footer}<w:pgSz w:w=\"{width}\" w:h=\"{height}\"{orient}/><w:pgMar w:top=\"{margins}\" w:right=\"{margins}\" w:bottom=\"{margins}\" w:left=\"{margins}\" w:header=\"{band}\" w:footer=\"{band}\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
        document.body,
        band = band_at
    );

    let mut types = format!(
        "{HEAD}<Types xmlns=\"{PACKAGE}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/word/document.xml\" ContentType=\"{TYPES}.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"{TYPES}.styles+xml\"/><Override PartName=\"/word/numbering.xml\" ContentType=\"{TYPES}.numbering+xml\"/>"
    );
    let mut links = format!(
        "{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rIdStyles\" Type=\"{R}/styles\" Target=\"styles.xml\"/><Relationship Id=\"rIdNumbering\" Type=\"{R}/numbering\" Target=\"numbering.xml\"/>"
    );
    if choice.footer.is_some() {
        types.push_str(&format!(
            "<Override PartName=\"/word/footer1.xml\" ContentType=\"{TYPES}.footer+xml\"/>"
        ));
        links.push_str(&format!(
            "<Relationship Id=\"rIdFooter\" Type=\"{R}/footer\" Target=\"footer1.xml\"/>"
        ));
    }
    if choice.header.is_some() {
        types.push_str(&format!(
            "<Override PartName=\"/word/header1.xml\" ContentType=\"{TYPES}.header+xml\"/>"
        ));
        links.push_str(&format!(
            "<Relationship Id=\"rIdHeader\" Type=\"{R}/header\" Target=\"header1.xml\"/>"
        ));
    }
    for kind in ["png", "jpeg"] {
        if document
            .media
            .pictures
            .iter()
            .any(|(_, name, _)| name.ends_with(kind))
        {
            types.insert_str(
                types.find("<Override").unwrap_or(types.len()),
                &format!("<Default Extension=\"{kind}\" ContentType=\"image/{kind}\"/>"),
            );
        }
    }
    for (i, (_, name, _)) in document.media.pictures.iter().enumerate() {
        links.push_str(&format!(
            "<Relationship Id=\"rIdImage{}\" Type=\"{R}/image\" Target=\"media/{name}\"/>",
            i + 1
        ));
    }
    for n in 1..=document.media.charts.len() {
        types.push_str(&format!(
            "<Override PartName=\"/word/charts/chart{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/><Override PartName=\"/word/embeddings/{}\" ContentType=\"{}\"/>",
            figure::book_name(n),
            figure::BOOK_TYPE
        ));
        links.push_str(&format!(
            "<Relationship Id=\"rIdChart{n}\" Type=\"{R}/chart\" Target=\"charts/chart{n}.xml\"/>"
        ));
    }
    for (i, address) in document.links.iter().enumerate() {
        let mut target = String::new();
        escaped(address, &mut target);
        links.push_str(&format!(
            "<Relationship Id=\"rIdLink{}\" Type=\"{R}/hyperlink\" Target=\"{target}\" TargetMode=\"External\"/>",
            i + 1
        ));
    }
    types.push_str("</Types>");
    links.push_str("</Relationships>");

    let mut archive = zip::Writer::default();
    archive.add("[Content_Types].xml", types.as_bytes())?;
    archive.add(
        "_rels/.rels",
        format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" Type=\"{R}/officeDocument\" Target=\"word/document.xml\"/></Relationships>").as_bytes(),
    )?;
    archive.add("word/document.xml", whole.as_bytes())?;
    archive.add("word/_rels/document.xml.rels", links.as_bytes())?;
    archive.add(
        "word/styles.xml",
        styles(
            &choice,
            heading_list,
            document.figures + document.tables > 0,
            document.contents.then_some(document.measure),
        )
        .as_bytes(),
    )?;
    archive.add(
        "word/numbering.xml",
        numbering(document.lists, choice.number_headings).as_bytes(),
    )?;
    if let Some(text) = choice.footer {
        archive.add("word/footer1.xml", band("ftr", "Footer", text).as_bytes())?;
    }
    if let Some(text) = choice.header {
        archive.add("word/header1.xml", band("hdr", "Header", text).as_bytes())?;
    }
    for (n, (chart, book)) in document
        .media
        .charts
        .iter()
        .zip(&document.media.books)
        .enumerate()
    {
        let n = n + 1;
        archive.add(&format!("word/charts/chart{n}.xml"), chart.as_bytes())?;
        archive.add(
            &format!("word/charts/_rels/chart{n}.xml.rels"),
            figure::chart_links(n).as_bytes(),
        )?;
        // A workbook is compressed already.
        archive.store(&format!("word/embeddings/{}", figure::book_name(n)), book)?;
    }
    for (_, name, data) in &document.media.pictures {
        archive.store(&format!("word/media/{name}"), data)?;
    }
    std::fs::write(output, archive.finish()?).map_err(|e| Error::new(format!("{output}: {e}")))?;
    let paragraphs = whole.matches("<w:p>").count();
    print!("wrote {paragraphs} paragraphs");
    if document.drawn > 0 {
        print!(
            ", {} pictures and {} charts",
            document.drawn - document.media.charts.len(),
            document.media.charts.len()
        );
    }
    println!();
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("md2docx", USAGE, run(&args))
}
