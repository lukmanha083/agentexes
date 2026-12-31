//! `md2pptx`: writes a PowerPoint presentation (`.pptx`) from text in
//! Markdown.
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.22).
//!
//! ```text
//! md2pptx [--4x3] INPUT OUTPUT
//! ```
//!
//! INPUT is a file, or `-` for standard input. A heading (`#`, `##`, …)
//! begins a slide and is its title; `---` alone on a line begins a slide
//! without one. `% Title` as the first line makes a title slide, and the
//! lines after it its subtitle; a heading with nothing under it is a title
//! slide too. On a slide: lists with `-` or `1.` in levels by their indent,
//! paragraphs, one table of lines that begin with `|`, code between lines
//! of three backticks, and lines that begin with `Note:` as the speaker's
//! notes. In a line `**bold**`, `*italic*`, `` `code` ``, `~~struck~~` and
//! `[text](address)` are read as in `md2docx`.
//!
//! A line `![Caption](photo.png)` is a picture, and a block that begins
//! with ` ```chart ` and the words of `csv2xlsx --chart` a chart of the
//! CSV lines in it, as in `md2docx`: up to four on a slide, beside its
//! text if it has text, and else in the whole room under the title.
//!
//! The slides are 16:9, or 4:3 with `--4x3`, in one plain look: there are
//! no designs.

use std::io::Read;
use std::process::ExitCode;

use guest_office::figure::{self, Media};
use guest_office::markdown::{Type, cells, fence, fence_ends, item, spans};
use guest_office::{Error, finish, zip};

const USAGE: &str = "usage: md2pptx [--4x3] INPUT OUTPUT";

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const A_CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const TYPES: &str = "application/vnd.openxmlformats-officedocument";

/// No more input than this is read, and no more slides are written.
const LIMIT: usize = 8 << 20;
const SLIDES: usize = 2000;
/// The height of a slide, and the room around what is on it.
const HEIGHT: usize = 6_858_000;
const MARGIN: usize = 609_600;
/// Where the room under the title begins, which a text and a table share,
/// and its height.
const TOP: usize = 1_600_200;
const ROOM: usize = HEIGHT - TOP - MARGIN / 2;
/// The height of a row of a table, which its type needs, and the columns
/// a table has at most.
const ROW: usize = 370_840;
const COLUMNS: usize = 20;

/// The height of a text over a table of `rows` rows: two fifths of the
/// room, or what the table leaves of it, and a fifth at least.
fn text_room(rows: usize) -> usize {
    let left = ROOM.saturating_sub(MARGIN / 4 + ROW * rows);
    left.clamp(ROOM / 5, ROOM * 2 / 5)
}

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

/// A paragraph of a slide.
struct Line {
    text: String,
    level: usize,
    /// A bullet, a number, or neither.
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bullet,
    Number,
    Plain,
    Code,
}

/// What a slide holds.
#[derive(Default)]
struct Slide {
    title: Option<String>,
    /// Whether it is a title slide: its lines are the subtitle.
    cover: bool,
    lines: Vec<Line>,
    table: Vec<Vec<String>>,
    /// The line its table begins on.
    table_line: usize,
    /// The rows of the table that were not kept: it is refused.
    more: usize,
    header: bool,
    notes: Vec<String>,
    figures: Vec<Figure>,
}

/// A picture or a chart on a slide.
struct Figure {
    /// The place of a picture among the pictures, from 0, with its width
    /// and height in pixels and the width asked for; or of a chart.
    what: What,
    caption: String,
    /// The line it stands in.
    line: usize,
}

enum What {
    Picture(usize, u32, u32, Option<f64>),
    Chart(usize),
}

/// The most pictures and charts on one slide.
const FIGURES: usize = 4;

impl Slide {
    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.lines.is_empty()
            && self.table.is_empty()
            && self.notes.is_empty()
            && self.figures.is_empty()
    }
}

/// The slides the Markdown `input` describes.
fn slides(input: &str, media: &mut Media) -> Result<Vec<Slide>, Error> {
    let lines: Vec<&str> = input.lines().collect();
    let mut all: Vec<Slide> = Vec::new();
    let mut slide = Slide::default();
    let mut i = 0;
    // A paragraph goes on over lines until an empty one.
    let mut open = false;
    if let Some(title) = lines.first().and_then(|l| l.strip_prefix("% ")) {
        slide.title = Some(title.trim().to_string());
        slide.cover = true;
        i = 1;
    }
    let mut indents: Vec<usize> = Vec::new();
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        i += 1;
        if trimmed.is_empty() {
            open = false;
            continue;
        }
        let heading = (1..=6).rev().find(|&n| {
            trimmed.starts_with(&"#".repeat(n)) && trimmed[n..].starts_with([' ', '\t'])
        });
        let rule = trimmed.len() >= 3
            && ['-', '*', '_']
                .iter()
                .any(|&mark| trimmed.chars().all(|c| c == mark));
        if heading.is_some() || rule {
            if !slide.is_empty() {
                all.push(std::mem::take(&mut slide));
            }
            slide = Slide::default();
            if let Some(level) = heading {
                let title = trimmed[level..].trim().trim_end_matches('#').trim_end();
                slide.title = Some(title.to_string());
            }
            open = false;
        } else if let Some(note) = trimmed
            .strip_prefix("Note:")
            .or_else(|| trimmed.strip_prefix("Notes:"))
        {
            slide.notes.push(note.trim().to_string());
            open = false;
        } else if let Some(spec) = trimmed
            .strip_prefix("```chart")
            .filter(|spec| spec.is_empty() || spec.starts_with([' ', '\t']))
        {
            let from = i;
            let mut csv = String::new();
            while i < lines.len() && !fence_ends(lines[i], 3) {
                csv.push_str(lines[i]);
                csv.push('\n');
                i += 1;
            }
            i += 1;
            let said = media
                .chart(spec.trim(), &csv)
                .map_err(|e| Error::new(format!("the chart of line {from}: {}", e.message())))?;
            if slide.cover {
                // The slide of the title has no room for it.
                all.push(std::mem::take(&mut slide));
            }
            slide.figures.push(Figure {
                what: What::Chart(media.charts.len() - 1),
                caption: said.caption,
                line: from,
            });
            open = false;
        } else if let Some((caption, file, said)) = figure::line(trimmed) {
            let at = |e: Error| Error::new(format!("line {i}: {}", e.message()));
            let (picture, wide, high) = media.picture(file).map_err(at)?;
            let asked = figure::width(said, file).map_err(at)?;
            if slide.cover {
                all.push(std::mem::take(&mut slide));
            }
            slide.figures.push(Figure {
                what: What::Picture(picture, wide, high, asked),
                caption: caption.to_string(),
                line: i,
            });
            open = false;
        } else if let Some(marks) = fence(trimmed) {
            while i < lines.len() && !fence_ends(lines[i], marks) {
                slide.lines.push(Line {
                    text: lines[i].to_string(),
                    level: 0,
                    kind: Kind::Code,
                });
                i += 1;
            }
            i += 1;
            open = false;
        } else if trimmed.starts_with('|') {
            let row = cells(trimmed);
            let is_rule = row
                .iter()
                .all(|c| !c.is_empty() && c.chars().all(|c| c == '-' || c == ':' || c == ' '))
                && row.iter().any(|c| c.contains('-'));
            if is_rule {
                slide.header = slide.table.len() == 1 || slide.header;
            } else {
                if slide.table.is_empty() {
                    slide.table_line = i;
                }
                // A row past what a slide has room for is counted, for the
                // refusal below, and not kept: a table of a million rows is
                // a few megabytes of Markdown.
                if slide.table.len() > ROOM / ROW {
                    slide.more += 1;
                    open = false;
                    continue;
                }
                slide.table.push(row);
            }
            open = false;
        } else if let Some((indent, numbered, text)) = item(line) {
            while indents.last().is_some_and(|&last| last > indent) {
                indents.pop();
            }
            if indents.last().is_none_or(|&last| last < indent) && indents.len() < 5 {
                indents.push(indent);
            }
            slide.lines.push(Line {
                text: text.to_string(),
                level: indents.len().saturating_sub(1),
                kind: if numbered { Kind::Number } else { Kind::Bullet },
            });
            open = true;
            continue;
        } else {
            // A line of a paragraph, or one that goes on under an item.
            let broken = line.ends_with("  ") || trimmed.ends_with('\\');
            let text = trimmed.strip_suffix('\\').unwrap_or(trimmed).trim_end();
            match slide.lines.last_mut().filter(|_| open) {
                Some(last) => {
                    if !last.text.ends_with('\n') {
                        last.text.push(' ');
                    }
                    last.text.push_str(text);
                    if broken {
                        last.text.push('\n');
                    }
                }
                None => {
                    slide.lines.push(Line {
                        text: format!("{text}{}", if broken { "\n" } else { "" }),
                        level: 0,
                        kind: Kind::Plain,
                    });
                    open = true;
                }
            }
            continue;
        }
        indents.clear();
    }
    if !slide.is_empty() {
        all.push(slide);
    }
    // A heading with nothing under it is the title of a part.
    for slide in &mut all {
        slide.cover |= slide.title.is_some()
            && slide.lines.is_empty()
            && slide.table.is_empty()
            && slide.figures.is_empty();
        // A table is not made smaller: what does not fit would stand below
        // the slide, or be left out.
        let (rows, text) = (slide.table.len() + slide.more, !slide.lines.is_empty());
        let fit = if text {
            (ROOM - text_room(rows) - MARGIN / 4) / ROW
        } else {
            ROOM / ROW
        };
        let columns = slide.table.iter().map(Vec::len).max().unwrap_or(0);
        if rows > fit || columns > COLUMNS {
            return Err(Error::new(format!(
                "line {}: a table of {rows} rows and {columns} columns; a slide has room for {fit} rows{} and {COLUMNS} columns; a heading or `---` begins the next",
                slide.table_line,
                if text { " under its text" } else { "" }
            )));
        }
        if let Some(figure) = slide.figures.get(FIGURES) {
            return Err(Error::new(format!(
                "line {}: more than {FIGURES} pictures and charts on one slide; a heading or `---` begins the next",
                figure.line
            )));
        }
    }
    Ok(all)
}

/// The text of a paragraph as runs; links are added to `links`.
fn runs(text: &str, base: Type, links: &mut Vec<String>, out: &mut String) {
    for span in spans(text.trim_end_matches('\n'), base) {
        let mut properties = String::from("<a:rPr lang=\"en-US\"");
        if span.how.bold {
            properties.push_str(" b=\"1\"");
        }
        if span.how.italic {
            properties.push_str(" i=\"1\"");
        }
        if span.how.struck {
            properties.push_str(" strike=\"sngStrike\"");
        }
        properties.push_str(" dirty=\"0\">");
        if span.how.code {
            properties
                .push_str("<a:latin typeface=\"Courier New\"/><a:cs typeface=\"Courier New\"/>");
        }
        if let Some(address) = span.link {
            links.push(address);
            properties.push_str(&format!("<a:hlinkClick r:id=\"rIdLink{}\"/>", links.len()));
        }
        properties.push_str("</a:rPr>");
        for (i, line) in span.text.split('\n').enumerate() {
            if i > 0 {
                out.push_str("<a:br/>");
            }
            if !line.is_empty() {
                out.push_str("<a:r>");
                out.push_str(&properties);
                out.push_str("<a:t>");
                escaped(line, out);
                out.push_str("</a:t></a:r>");
            }
        }
    }
}

const GROUP: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";

/// A shape that takes the place `holder` of its layout, at `place` if given.
fn shape(
    id: usize,
    name: &str,
    holder: &str,
    place: Option<(usize, usize, usize, usize)>,
    text: &str,
) -> String {
    let place = place.map_or(String::new(), |(x, y, cx, cy)| {
        format!("<a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>")
    });
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph {holder}/></p:nvPr></p:nvSpPr><p:spPr>{place}</p:spPr><p:txBody>{text}</p:txBody></p:sp>"
    )
}

/// The XML of a slide, and the addresses its links go to.
fn slide_xml(slide: &Slide, width: usize) -> (String, Vec<String>) {
    let mut links = Vec::new();
    let whole = width - 2 * MARGIN;
    // Pictures and charts stand beside a text or a table, at the right.
    let beside = !slide.figures.is_empty() && !(slide.lines.is_empty() && slide.table.is_empty());
    let wide = if beside {
        (whole - MARGIN / 2) / 2
    } else {
        whole
    };
    let mut tree = String::from(GROUP);
    if let Some(title) = &slide.title {
        let mut text = String::from("<a:bodyPr/><a:lstStyle/><a:p>");
        runs(title, Type::default(), &mut links, &mut text);
        text.push_str("</a:p>");
        let holder = if slide.cover {
            "type=\"ctrTitle\""
        } else {
            "type=\"title\""
        };
        tree.push_str(&shape(2, "Title", holder, None, &text));
    }
    // The room under the title, which a text and a table share.
    let (top, room) = (TOP, ROOM);
    let both = !slide.lines.is_empty() && !slide.table.is_empty();
    let text_room = if both {
        text_room(slide.table.len())
    } else {
        room
    };
    if !slide.lines.is_empty() {
        // A text that does not fit is made smaller by the program that shows it.
        let mut text = String::from("<a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/>");
        for line in &slide.lines {
            let indent = 342_900 + 342_900 * line.level;
            let properties = match line.kind {
                Kind::Bullet if slide.cover => String::new(),
                Kind::Bullet => format!("<a:pPr lvl=\"{}\"/>", line.level),
                Kind::Number => format!(
                    "<a:pPr marL=\"{indent}\" indent=\"-342900\" lvl=\"{}\"><a:buFont typeface=\"+mj-lt\"/><a:buAutoNum type=\"arabicPeriod\"/></a:pPr>",
                    line.level
                ),
                Kind::Plain | Kind::Code if slide.cover => String::new(),
                Kind::Plain | Kind::Code => {
                    "<a:pPr marL=\"0\" indent=\"0\"><a:buNone/></a:pPr>".to_string()
                }
            };
            text.push_str("<a:p>");
            text.push_str(&properties);
            let how = Type {
                code: line.kind == Kind::Code,
                ..Type::default()
            };
            if line.kind == Kind::Code {
                // As it is written, marks and all.
                let mut run = String::new();
                escaped(&line.text, &mut run);
                text.push_str(&format!("<a:r><a:rPr lang=\"en-US\" sz=\"1600\" dirty=\"0\"><a:latin typeface=\"Courier New\"/><a:cs typeface=\"Courier New\"/></a:rPr><a:t>{run}</a:t></a:r>"));
            } else {
                runs(&line.text, how, &mut links, &mut text);
            }
            text.push_str("</a:p>");
        }
        let holder = if slide.cover {
            "type=\"subTitle\" idx=\"1\""
        } else {
            "idx=\"1\""
        };
        let place = (both || beside).then_some((MARGIN, top, wide, text_room));
        tree.push_str(&shape(3, "Content", holder, place, &text));
    }
    if !slide.table.is_empty() {
        let columns = slide
            .table
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(1)
            .clamp(1, COLUMNS);
        let y = if both {
            top + text_room + MARGIN / 4
        } else {
            top
        };
        let row_height = ROW;
        tree.push_str(&format!(
            "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"4\" name=\"Table\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{MARGIN}\" y=\"{y}\"/><a:ext cx=\"{wide}\" cy=\"{}\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr firstRow=\"{}\"/><a:tblGrid>",
            row_height * slide.table.len(),
            u8::from(slide.header)
        ));
        for _ in 0..columns {
            tree.push_str(&format!("<a:gridCol w=\"{}\"/>", wide / columns));
        }
        tree.push_str("</a:tblGrid>");
        let line = |side: &str| {
            format!(
                "<a:{side} w=\"6350\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill></a:{side}>"
            )
        };
        let borders: String = ["lnL", "lnR", "lnT", "lnB"]
            .iter()
            .map(|s| line(s))
            .collect();
        for (r, row) in slide.table.iter().enumerate() {
            let head = slide.header && r == 0;
            tree.push_str(&format!("<a:tr h=\"{row_height}\">"));
            for c in 0..columns {
                tree.push_str("<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>");
                let how = Type {
                    bold: head,
                    ..Type::default()
                };
                runs(
                    row.get(c).map_or("", String::as_str),
                    how,
                    &mut links,
                    &mut tree,
                );
                tree.push_str("</a:p></a:txBody><a:tcPr>");
                tree.push_str(&borders);
                tree.push_str(if head {
                    "<a:solidFill><a:schemeClr val=\"bg2\"/></a:solidFill>"
                } else {
                    "<a:noFill/>"
                });
                tree.push_str("</a:tcPr></a:tc>");
            }
            tree.push_str("</a:tr>");
        }
        tree.push_str("</a:tbl></a:graphicData></a:graphic></p:graphicFrame>");
    }
    if !slide.figures.is_empty() {
        // Their room: the right half, one under the other; or all of it,
        // side by side, four as two rows of two.
        let (left, area) = if beside {
            (MARGIN + wide + MARGIN / 2, whole - wide - MARGIN / 2)
        } else {
            (MARGIN, whole)
        };
        let (top, room) = if slide.title.is_some() {
            (top, room)
        } else {
            (MARGIN, HEIGHT - 2 * MARGIN)
        };
        let count = slide.figures.len();
        let columns = match (beside, count) {
            (true, _) => 1,
            (false, 4) => 2,
            (false, count) => count,
        };
        let rows = count.div_ceil(columns);
        let gap = MARGIN / 3;
        let cell = (
            (area - gap * (columns - 1)) / columns,
            (room - gap * (rows - 1)) / rows,
        );
        for (n, figure) in slide.figures.iter().enumerate() {
            let (x, y) = (
                left + (n % columns) * (cell.0 + gap),
                top + (n / columns) * (cell.1 + gap),
            );
            let under = if figure.caption.is_empty() {
                0
            } else {
                320_040
            };
            let high = cell.1.saturating_sub(under).max(1);
            let id = 10 + 2 * n;
            match figure.what {
                What::Picture(picture, w, h, asked) => {
                    // As large as its room lets it be, or as wide as
                    // asked for if that is smaller; in the middle.
                    let ratio = f64::from(h) / f64::from(w);
                    let mut fit = (cell.0 as f64).min(high as f64 / ratio);
                    if let Some(asked) = asked {
                        fit = fit.min(asked);
                    }
                    let size = (
                        (fit.round() as usize).clamp(1, cell.0),
                        ((fit * ratio).round() as usize).clamp(1, high),
                    );
                    let mut name = String::new();
                    escaped(&figure.caption, &mut name);
                    tree.push_str(&format!(
                        "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"Picture {}\" descr=\"{name}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"rIdImage{}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
                        n + 1,
                        picture + 1,
                        x + (cell.0 - size.0) / 2,
                        y + (high - size.1) / 2,
                        size.0,
                        size.1
                    ));
                }
                What::Chart(chart) => {
                    tree.push_str(&format!(
                        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"Chart {}\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{}\" cy=\"{high}\"/></p:xfrm><a:graphic><a:graphicData uri=\"{A_CHART}\"><c:chart xmlns:c=\"{A_CHART}\" r:id=\"rIdChart{}\"/></a:graphicData></a:graphic></p:graphicFrame>",
                        n + 1,
                        cell.0,
                        chart + 1
                    ));
                }
            }
            if under > 0 {
                let mut text = String::new();
                escaped(&figure.caption, &mut text);
                tree.push_str(&format!(
                    "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"Caption {}\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{x}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{under}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap=\"square\" rtlCol=\"0\" anchor=\"ctr\"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr algn=\"ctr\"/><a:r><a:rPr lang=\"en-US\" sz=\"1200\" i=\"1\" dirty=\"0\"/><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>",
                    id + 1,
                    n + 1,
                    y + high,
                    cell.0
                ));
            }
        }
    }
    let xml = format!(
        "{HEAD}<p:sld xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"><p:cSld><p:spTree>{tree}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    );
    (xml, links)
}

fn relationships(items: &[(String, &str, String, bool)]) -> String {
    let mut out = format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\">");
    for (id, kind, target, outside) in items {
        let mut shown = String::new();
        escaped(target, &mut shown);
        out.push_str(&format!(
            "<Relationship Id=\"{id}\" Type=\"{R}/{kind}\" Target=\"{shown}\"{}/>",
            if *outside {
                " TargetMode=\"External\""
            } else {
                ""
            }
        ));
    }
    out.push_str("</Relationships>");
    out
}

/// The colours, fonts and line styles every part of the presentation uses.
fn theme() -> String {
    let colours = [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "1F2937"),
        ("lt2", "E5E7EB"),
        ("accent1", "2563EB"),
        ("accent2", "DC2626"),
        ("accent3", "16A34A"),
        ("accent4", "D97706"),
        ("accent5", "7C3AED"),
        ("accent6", "0891B2"),
        ("hlink", "2563EB"),
        ("folHlink", "7C3AED"),
    ];
    let mut out = format!(
        "{HEAD}<a:theme xmlns:a=\"{A}\" name=\"Plain\"><a:themeElements><a:clrScheme name=\"Plain\">"
    );
    for (name, value) in colours {
        out.push_str(&format!(
            "<a:{name}><a:srgbClr val=\"{value}\"/></a:{name}>"
        ));
    }
    let font = "<a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/>";
    let fill = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    let line = format!("<a:ln w=\"9525\">{fill}</a:ln>");
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    out.push_str(&format!(
        "</a:clrScheme><a:fontScheme name=\"Plain\"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme>\
<a:fmtScheme name=\"Plain\"><a:fillStyleLst>{fill}{fill}{fill}</a:fillStyleLst><a:lnStyleLst>{line}{line}{line}</a:lnStyleLst>\
<a:effectStyleLst>{effect}{effect}{effect}</a:effectStyleLst><a:bgFillStyleLst>{fill}{fill}{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"
    ));
    out
}

const COLOURS: &str = "<p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>";
const WHITE: &str = "<p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg>";

fn run(args: &[String]) -> Result<(), Error> {
    let usage = || Error::new(USAGE);
    let mut narrow = false;
    let mut files = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--4x3" => narrow = true,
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
    let mut media = Media {
        folder: std::path::Path::new(input)
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default(),
        ..Media::default()
    };
    let all = slides(text.strip_prefix('\u{feff}').unwrap_or(&text), &mut media)?;
    if all.is_empty() {
        return Err(Error::new(
            "the text has nothing for a slide: a heading begins one",
        ));
    }
    if all.len() > SLIDES {
        return Err(Error::new(format!("more than {SLIDES} slides")));
    }
    let width = if narrow { 9_144_000 } else { 12_192_000 };
    let wide = width - 2 * MARGIN;
    let with_notes = all.iter().any(|s| !s.notes.is_empty());

    let mut types = format!(
        "{HEAD}<Types xmlns=\"{PACKAGE}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/ppt/presentation.xml\" ContentType=\"{TYPES}.presentationml.presentation.main+xml\"/>\
<Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"{TYPES}.presentationml.slideMaster+xml\"/>\
<Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"{TYPES}.presentationml.slideLayout+xml\"/>\
<Override PartName=\"/ppt/slideLayouts/slideLayout2.xml\" ContentType=\"{TYPES}.presentationml.slideLayout+xml\"/>\
<Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"{TYPES}.theme+xml\"/>"
    );
    let mut archive = zip::Writer::default();
    let own = |target: &str| target.to_string();
    let mut of_presentation = vec![
        (
            "rId1".to_string(),
            "slideMaster",
            own("slideMasters/slideMaster1.xml"),
            false,
        ),
        ("rId2".to_string(), "theme", own("theme/theme1.xml"), false),
    ];
    let mut list = String::new();
    for (i, slide) in all.iter().enumerate() {
        let n = i + 1;
        let (xml, links) = slide_xml(slide, width);
        archive.add(&format!("ppt/slides/slide{n}.xml"), xml.as_bytes())?;
        let layout = if slide.cover { 1 } else { 2 };
        let mut of_slide = vec![(
            "rId1".to_string(),
            "slideLayout",
            format!("../slideLayouts/slideLayout{layout}.xml"),
            false,
        )];
        if !slide.notes.is_empty() {
            of_slide.push((
                "rId2".to_string(),
                "notesSlide",
                format!("../notesSlides/notesSlide{n}.xml"),
                false,
            ));
            let mut body = String::from("<a:bodyPr/><a:lstStyle/>");
            let mut none = Vec::new();
            for note in &slide.notes {
                body.push_str("<a:p>");
                runs(note, Type::default(), &mut none, &mut body);
                body.push_str("</a:p>");
            }
            // A link in a note is its text only.
            let body = if none.is_empty() {
                body
            } else {
                strip_links(&body)
            };
            let picture = "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>";
            let notes = format!(
                "{HEAD}<p:notes xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"><p:cSld><p:spTree>{GROUP}{picture}{}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>",
                shape(3, "Notes", "type=\"body\" idx=\"1\"", None, &body)
            );
            archive.add(
                &format!("ppt/notesSlides/notesSlide{n}.xml"),
                notes.as_bytes(),
            )?;
            archive.add(
                &format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
                relationships(&[
                    (
                        "rId1".to_string(),
                        "notesMaster",
                        own("../notesMasters/notesMaster1.xml"),
                        false,
                    ),
                    (
                        "rId2".to_string(),
                        "slide",
                        format!("../slides/slide{n}.xml"),
                        false,
                    ),
                ])
                .as_bytes(),
            )?;
            types.push_str(&format!("<Override PartName=\"/ppt/notesSlides/notesSlide{n}.xml\" ContentType=\"{TYPES}.presentationml.notesSlide+xml\"/>"));
        }
        for figure in &slide.figures {
            let link = match figure.what {
                What::Picture(picture, ..) => (
                    format!("rIdImage{}", picture + 1),
                    "image",
                    format!("../media/{}", media.pictures[picture].1),
                    false,
                ),
                What::Chart(chart) => (
                    format!("rIdChart{}", chart + 1),
                    "chart",
                    format!("../charts/chart{}.xml", chart + 1),
                    false,
                ),
            };
            // A picture that stands twice on a slide is named once.
            if !of_slide.iter().any(|(id, ..)| *id == link.0) {
                of_slide.push(link);
            }
        }
        for (l, address) in links.iter().enumerate() {
            of_slide.push((
                format!("rIdLink{}", l + 1),
                "hyperlink",
                address.clone(),
                true,
            ));
        }
        archive.add(
            &format!("ppt/slides/_rels/slide{n}.xml.rels"),
            relationships(&of_slide).as_bytes(),
        )?;
        types.push_str(&format!("<Override PartName=\"/ppt/slides/slide{n}.xml\" ContentType=\"{TYPES}.presentationml.slide+xml\"/>"));
        of_presentation.push((
            format!("rIdSlide{n}"),
            "slide",
            format!("slides/slide{n}.xml"),
            false,
        ));
        list.push_str(&format!(
            "<p:sldId id=\"{}\" r:id=\"rIdSlide{n}\"/>",
            255 + n
        ));
    }

    // The master: where a title and a text are, and how they are set.
    let sample = |text: &str| {
        format!(
            "<a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>{text}</a:t></a:r></a:p>"
        )
    };
    let title_at = Some((MARGIN, 365_125, wide, 1_143_000));
    let text_at = Some((MARGIN, 1_600_200, wide, HEIGHT - 1_600_200 - MARGIN / 2));
    let mut levels = String::new();
    for level in 0..5usize {
        levels.push_str(&format!(
            "<a:lvl{0}pPr marL=\"{1}\" indent=\"-342900\" algn=\"l\"><a:spcBef><a:spcPts val=\"600\"/></a:spcBef><a:buFont typeface=\"Arial\"/><a:buChar char=\"{2}\"/><a:defRPr sz=\"{3}\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl{0}pPr>",
            level + 1,
            342_900 * (level + 1),
            if level % 2 == 0 { "•" } else { "–" },
            2400usize.saturating_sub(200 * level).max(1600)
        ));
    }
    let master = format!(
        "{HEAD}<p:sldMaster xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"><p:cSld>{WHITE}<p:spTree>{GROUP}{}{}</p:spTree></p:cSld>{COLOURS}\
<p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/><p:sldLayoutId id=\"2147483650\" r:id=\"rId2\"/></p:sldLayoutIdLst>\
<p:txStyles><p:titleStyle><a:lvl1pPr algn=\"l\"><a:buNone/><a:defRPr sz=\"3600\" b=\"1\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mj-lt\"/></a:defRPr></a:lvl1pPr></p:titleStyle>\
<p:bodyStyle>{levels}</p:bodyStyle><p:otherStyle><a:defPPr><a:defRPr lang=\"en-US\"/></a:defPPr></p:otherStyle></p:txStyles></p:sldMaster>",
        shape(
            2,
            "Title",
            "type=\"title\"",
            title_at,
            "<a:bodyPr anchor=\"ctr\"/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Title</a:t></a:r></a:p>"
        ),
        shape(
            3,
            "Content",
            "type=\"body\" idx=\"1\"",
            text_at,
            &sample("Text")
        ),
    );
    archive.add("ppt/slideMasters/slideMaster1.xml", master.as_bytes())?;
    archive.add(
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        relationships(&[
            (
                "rId1".to_string(),
                "slideLayout",
                own("../slideLayouts/slideLayout1.xml"),
                false,
            ),
            (
                "rId2".to_string(),
                "slideLayout",
                own("../slideLayouts/slideLayout2.xml"),
                false,
            ),
            (
                "rId3".to_string(),
                "theme",
                own("../theme/theme1.xml"),
                false,
            ),
        ])
        .as_bytes(),
    )?;
    // Two layouts: a title in the middle with a line under it, and a title
    // with a text.
    let centred = "<a:lstStyle><a:lvl1pPr marL=\"0\" indent=\"0\" algn=\"ctr\"><a:buNone/></a:lvl1pPr></a:lstStyle>";
    let cover = format!(
        "{}{}",
        shape(
            2,
            "Title",
            "type=\"ctrTitle\"",
            Some((MARGIN, 2_130_425, wide, 1_470_025)),
            &format!(
                "<a:bodyPr anchor=\"b\"/>{centred}<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Title</a:t></a:r></a:p>"
            )
        ),
        shape(
            3,
            "Subtitle",
            "type=\"subTitle\" idx=\"1\"",
            Some((MARGIN, 3_886_200, wide, 1_752_600)),
            &format!(
                "<a:bodyPr/>{centred}<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Subtitle</a:t></a:r></a:p>"
            )
        ),
    );
    let content = format!(
        "{}{}",
        shape(2, "Title", "type=\"title\"", None, &sample("Title")),
        shape(3, "Content", "idx=\"1\"", None, &sample("Text")),
    );
    for (n, kind, name, shapes) in [
        (1, "title", "Title Slide", cover),
        (2, "obj", "Title and Content", content),
    ] {
        let layout = format!(
            "{HEAD}<p:sldLayout xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\" type=\"{kind}\" preserve=\"1\"><p:cSld name=\"{name}\"><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"
        );
        archive.add(
            &format!("ppt/slideLayouts/slideLayout{n}.xml"),
            layout.as_bytes(),
        )?;
        archive.add(
            &format!("ppt/slideLayouts/_rels/slideLayout{n}.xml.rels"),
            relationships(&[(
                "rId1".to_string(),
                "slideMaster",
                own("../slideMasters/slideMaster1.xml"),
                false,
            )])
            .as_bytes(),
        )?;
    }
    archive.add("ppt/theme/theme1.xml", theme().as_bytes())?;

    let mut notes_list = "";
    if with_notes {
        let picture = "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\" idx=\"2\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"685800\" y=\"1143000\"/><a:ext cx=\"5486400\" cy=\"3086100\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:sp>";
        let notes_master = format!(
            "{HEAD}<p:notesMaster xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"><p:cSld>{WHITE}<p:spTree>{GROUP}{picture}{}</p:spTree></p:cSld>{COLOURS}<p:notesStyle><a:lvl1pPr marL=\"0\" algn=\"l\"><a:defRPr sz=\"1200\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl1pPr></p:notesStyle></p:notesMaster>",
            shape(
                3,
                "Notes",
                "type=\"body\" idx=\"1\"",
                Some((685_800, 4_400_550, 5_486_400, 3_600_450)),
                &sample("Notes")
            ),
        );
        archive.add("ppt/notesMasters/notesMaster1.xml", notes_master.as_bytes())?;
        archive.add(
            "ppt/notesMasters/_rels/notesMaster1.xml.rels",
            relationships(&[(
                "rId1".to_string(),
                "theme",
                own("../theme/theme2.xml"),
                false,
            )])
            .as_bytes(),
        )?;
        archive.add("ppt/theme/theme2.xml", theme().as_bytes())?;
        types.push_str(&format!("<Override PartName=\"/ppt/notesMasters/notesMaster1.xml\" ContentType=\"{TYPES}.presentationml.notesMaster+xml\"/><Override PartName=\"/ppt/theme/theme2.xml\" ContentType=\"{TYPES}.theme+xml\"/>"));
        of_presentation.push((
            "rIdNotes".to_string(),
            "notesMaster",
            own("notesMasters/notesMaster1.xml"),
            false,
        ));
        notes_list =
            "<p:notesMasterIdLst><p:notesMasterId r:id=\"rIdNotes\"/></p:notesMasterIdLst>";
    }
    let presentation = format!(
        "{HEAD}<p:presentation xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>{notes_list}<p:sldIdLst>{list}</p:sldIdLst><p:sldSz cx=\"{width}\" cy=\"{HEIGHT}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>"
    );
    archive.add("ppt/presentation.xml", presentation.as_bytes())?;
    archive.add(
        "ppt/_rels/presentation.xml.rels",
        relationships(&of_presentation).as_bytes(),
    )?;
    for (n, (chart, book)) in media.charts.iter().zip(&media.books).enumerate() {
        let n = n + 1;
        archive.add(&format!("ppt/charts/chart{n}.xml"), chart.as_bytes())?;
        archive.add(
            &format!("ppt/charts/_rels/chart{n}.xml.rels"),
            figure::chart_links(n).as_bytes(),
        )?;
        // A workbook is compressed already.
        archive.store(&format!("ppt/embeddings/{}", figure::book_name(n)), book)?;
        types.push_str(&format!(
            "<Override PartName=\"/ppt/charts/chart{n}.xml\" ContentType=\"{TYPES}.drawingml.chart+xml\"/><Override PartName=\"/ppt/embeddings/{}\" ContentType=\"{}\"/>",
            figure::book_name(n),
            figure::BOOK_TYPE
        ));
    }
    for (_, name, data) in &media.pictures {
        // A picture is compressed already.
        archive.store(&format!("ppt/media/{name}"), data)?;
    }
    for kind in ["png", "jpeg"] {
        if media
            .pictures
            .iter()
            .any(|(_, name, _)| name.ends_with(kind))
        {
            types = types.replacen(
                "<Override ",
                &format!("<Default Extension=\"{kind}\" ContentType=\"image/{kind}\"/><Override "),
                1,
            );
        }
    }
    types.push_str("</Types>");
    archive.add("[Content_Types].xml", types.as_bytes())?;
    archive.add(
        "_rels/.rels",
        relationships(&[(
            "rId1".to_string(),
            "officeDocument",
            own("ppt/presentation.xml"),
            false,
        )])
        .as_bytes(),
    )?;
    std::fs::write(output, archive.finish()?).map_err(|e| Error::new(format!("{output}: {e}")))?;
    if media.pictures.is_empty() && media.charts.is_empty() {
        println!("wrote {} slides", all.len());
    } else {
        let figures: usize = all.iter().map(|slide| slide.figures.len()).sum();
        println!(
            "wrote {} slides, {} pictures and {} charts",
            all.len(),
            figures - media.charts.len(),
            media.charts.len()
        );
    }
    Ok(())
}

/// `xml` without the links of its runs.
fn strip_links(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(at) = rest.find("<a:hlinkClick") {
        out.push_str(&rest[..at]);
        rest = rest[at..]
            .find("/>")
            .map_or("", |end| &rest[at + end + 2..]);
    }
    out.push_str(rest);
    out
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("md2pptx", USAGE, run(&args))
}
