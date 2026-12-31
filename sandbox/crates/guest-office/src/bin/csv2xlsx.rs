//! `csv2xlsx`: writes CSV files as the sheets of an Excel workbook (`.xlsx`).
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.17). A library written in Python
//! writes some 5,000 rows a command there; this does the same compiled.
//!
//! ```text
//! csv2xlsx [--header] [--formulas] [--text] [--delimiter C] OUTPUT
//!          [--sheet NAME] [--style RANGE=PROPERTIES]... [--merge RANGE]...
//!          [--width COLUMN=N]... [--filter]
//!          [--when RANGE CONDITION LOOK]... [--chart SPEC]... FILE...
//! ```
//!
//! Every FILE becomes a sheet, with the name `--sheet NAME` before it
//! gives, or else the name of the file without its ending; a `--sheet`
//! after the last FILE names nothing and is refused. `-` is standard input. A field that is a number becomes a
//! number, `2026-12-17` and `2026-12-17 08:30:00` a date, `TRUE` and
//! `FALSE` a boolean, anything else text; a number with zeros in front
//! (`007`) or of more than 15 digits stays text, as it is no quantity.
//! `--text` makes every field text.
//!
//! `--header` makes the first row of every sheet bold and keeps it in view.
//! `--formulas` makes a field that begins with `=` a formula, which the
//! spreadsheet program computes when it opens the file; without it such a
//! field is text, because data from elsewhere must not become formulas.
//!
//! What stands before a FILE is for its sheet. `--style RANGE=PROPERTIES`
//! gives cells a look: the range is `A1:E1`, a column `C` or `C:D`, a row
//! `1` or `2:9`; the properties, parted by commas, are `bold`, `italic`,
//! `border`, `wrap`, `left`, `center`, `right`, `color=RRGGBB`,
//! `fill=RRGGBB` and, last, `format=` with a number format of Excel
//! (`#,##0.00`, `0.0%`, `dd/mm/yyyy`). Of two styles for a cell that say
//! the same property the later counts. `--merge A1:C1` shows cells as one;
//! `--width C=30` sets a column's width; `--filter` gives the first row the
//! buttons that filter and sort the rows.
//!
//! `--when C2:C99 '>100' fill=FFC7CE` gives cells a look while they hold
//! certain values (a conditional format). The condition is `>N`, `>=N`,
//! `<N`, `<=N`, `=N`, `<>N` with a number or a text, `10..20`,
//! `contains:TEXT`, `duplicate`, `unique`, `blank`, `not-blank`, `top:3`,
//! `bottom:3`, `top:10%`, `above-average`, `below-average`, or
//! `formula:$C2>$F$1`, a formula written for the first cell of the range;
//! the look is `bold`, `italic`, `border`, `color=` and `fill=`. `--when
//! C2:C99 scale F8696B:FFEB84:63BE7B` colours each cell between two or
//! three colours by its value, and `--when C2:C99 bar 638EC6` draws a bar
//! in each. Of two conditions for a cell the earlier is asked first.
//!
//! `--chart 'column; x=A; y=C,D; title=Units by region'` puts a chart on
//! the sheet: `column`, `bar`, `line`, `area`, `pie`, `doughnut` or
//! `scatter`; `x=` is the column of the names along the axis (of the x
//! values for `scatter`), `y=` the columns of the values, one series
//! each, named by the first row under `--header`. Further: `stacked`,
//! `xtitle=`, `ytitle=`, `rows=2:20` for other rows than all, `at=H2` for
//! the place and `size=8x15` for the columns and rows it covers.

use std::io::Read;
use std::process::ExitCode;

use guest_office::chart::{Chart, drawing};
use guest_office::look::{Look, Looks, Range};
use guest_office::sheet::{Extras, Options, Styles, escaped, sheet, sheet_name};
use guest_office::when::When;
use guest_office::{Error, finish, zip};

const USAGE: &str = "usage: csv2xlsx [--header] [--formulas] [--text] [--delimiter C] OUTPUT [--sheet NAME] [--style RANGE=PROPERTIES]... [--merge RANGE]... [--width COLUMN=N]... [--filter] [--when RANGE CONDITION LOOK]... [--chart SPEC]... FILE...";

use guest_office::sheet::{HEAD, MAIN};
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";

/// What is asked for one sheet beside its cells.
#[derive(Default)]
struct Layout {
    rules: Vec<(Range, Look)>,
    merges: Vec<String>,
    widths: Vec<(usize, u32)>,
    filter: bool,
    whens: Vec<When>,
    charts: Vec<Chart>,
}

fn run(args: &[String]) -> Result<(), Error> {
    let usage = || Error::new(USAGE);
    let mut options = Options {
        header: false,
        formulas: false,
        all_text: false,
        delimiter: b',',
        styles: Styles {
            date: Some(1),
            date_time: Some(2),
            bold: Some(3),
        },
    };
    let mut output = None;
    // The sheets: the name asked for, the file, and what else is asked for it.
    let mut inputs: Vec<(Option<&str>, &str, Layout)> = Vec::new();
    let mut named = None;
    let mut layout = Layout::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--header" => options.header = true,
            "--formulas" => options.formulas = true,
            "--text" => options.all_text = true,
            "--delimiter" => {
                options.delimiter = match rest.next().ok_or_else(usage)?.as_bytes() {
                    b"\\t" | b"tab" => b'\t',
                    &[b] if b != b'"' && b != b'\n' && b != b'\r' => b,
                    _ => return Err(Error::new("--delimiter takes one character, or tab")),
                };
            }
            "--sheet" => named = Some(rest.next().ok_or_else(usage)?.as_str()),
            "--filter" => layout.filter = true,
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
                layout.rules.push((range, Look::parse(look)?));
            }
            "--merge" => {
                let range = rest.next().ok_or_else(usage)?;
                if !Range::parse(range).is_some_and(|r| r.is_cells()) {
                    return Err(Error::new(format!(
                        "\"{range}\" is not a range of cells, as A1:C1 is"
                    )));
                }
                layout.merges.push(range.to_ascii_uppercase());
            }
            "--width" => {
                let width = rest.next().ok_or_else(usage)?;
                let parsed = width.split_once('=').and_then(|(column, width)| {
                    let column = column
                        .bytes()
                        .all(|b| b.is_ascii_alphabetic())
                        .then(|| Range::parse(column))??;
                    Some((column, width.parse::<u32>().ok()?))
                });
                let (column, width) = parsed.ok_or_else(|| {
                    Error::new(format!("\"{width}\" is not COLUMN=WIDTH, as C=30 is"))
                })?;
                layout.widths.push((column.first_column(), width));
            }
            "--when" => {
                let range = rest.next().ok_or_else(usage)?;
                let condition = rest.next().ok_or_else(usage)?;
                let last = rest.next().ok_or_else(usage)?;
                layout.whens.push(When::parse(range, condition, last)?);
            }
            "--chart" => layout
                .charts
                .push(Chart::parse(rest.next().ok_or_else(usage)?)?),
            other if other.starts_with("--") => return Err(usage()),
            other if output.is_none() => output = Some(other),
            other => inputs.push((named.take(), other, std::mem::take(&mut layout))),
        }
    }
    let output = output.ok_or_else(usage)?;
    let unused = !layout.rules.is_empty()
        || !layout.merges.is_empty()
        || !layout.widths.is_empty()
        || !layout.whens.is_empty()
        || !layout.charts.is_empty()
        || layout.filter;
    if inputs.is_empty() || named.is_some() || unused {
        return Err(usage());
    }

    let mut archive = zip::Writer::default();
    let mut names: Vec<String> = Vec::new();
    let (mut rows, mut any_formula) = (0, false);
    let mut looks = Looks::default();
    // The sheets with charts: the number of the sheet, its last row, its columns.
    let mut drawn: Vec<(usize, usize, usize)> = Vec::new();
    for (i, (named, file, layout)) in inputs.iter_mut().enumerate() {
        let (named, file): (Option<&str>, &str) = (*named, *file);
        let data = if file == "-" {
            let mut all = Vec::new();
            std::io::stdin().lock().read_to_end(&mut all)?;
            all
        } else {
            std::fs::read(file).map_err(|e| Error::new(format!("{file}: {e}")))?
        };
        let stem = file.rsplit('/').next().unwrap_or(file);
        let stem = stem.rsplit_once('.').map_or(stem, |(stem, _)| stem);
        let wanted = named.unwrap_or(if file == "-" { "" } else { stem });
        names.push(sheet_name(wanted, &names));
        archive.begin(&format!("xl/worksheets/sheet{}.xml", i + 1))?;
        looks.rules(std::mem::take(&mut layout.rules))?;
        if layout.whens.len() > 64 || layout.charts.len() > 16 {
            return Err(Error::new("more than 64 --when or 16 --chart for a sheet"));
        }
        let (mut tail, mut newer) = (String::new(), String::new());
        for (n, when) in layout.whens.iter().enumerate() {
            let look = when.look.as_ref().map(|look| looks.conditional(look));
            tail.push_str(&when.xml(i + 1, n + 1, look));
            newer.push_str(&when.extension(i + 1, n + 1).unwrap_or_default());
        }
        if !layout.charts.is_empty() {
            tail.push_str(&format!(
                "<drawing xmlns:r=\"{RELATIONSHIPS}\" r:id=\"rId1\"/>"
            ));
        }
        if !newer.is_empty() {
            tail.push_str(&guest_office::when::extensions(&newer));
        }
        let extras = Extras {
            pick: Some(&mut |row, column, kind| looks.pick(row, column, kind)),
            merges: &layout.merges,
            widths: &layout.widths,
            filter: layout.filter,
            tail: tail.as_bytes(),
        };
        let (count, formula, columns) = sheet(&data, options, &mut archive, extras)
            .map_err(|e| Error::new(format!("{file}: {}", e.message())))?;
        archive.end()?;
        rows += count;
        any_formula |= formula;
        if !layout.charts.is_empty() {
            drawn.push((i, count, columns));
        }
    }
    // The charts: a part each, and for each sheet that has some a drawing
    // that places them, with the links from the sheet to the drawing and
    // from the drawing to the charts.
    let mut charts = 0;
    let mut drawings = String::new();
    for &(i, last, columns) in &drawn {
        let n = i + 1;
        let mut places = Vec::new();
        let mut links = format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\">");
        let (mut unplaced, mut link) = (0, 0);
        for chart in &inputs[i].2.charts {
            charts += 1;
            link += 1;
            let part = chart
                .xml(&names[i], options.header, last)
                .map_err(|e| Error::new(format!("{}: {}", inputs[i].1, e.message())))?;
            archive.add(&format!("xl/charts/chart{charts}.xml"), part.as_bytes())?;
            let (place, asked) = chart.place(unplaced, columns);
            places.push((place, chart.size()));
            unplaced += usize::from(!asked);
            links.push_str(&format!("<Relationship Id=\"rId{link}\" Type=\"{RELATIONSHIPS}/chart\" Target=\"../charts/chart{charts}.xml\"/>"));
            drawings.push_str(&format!("<Override PartName=\"/xl/charts/chart{charts}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/>"));
        }
        links.push_str("</Relationships>");
        archive.add(
            &format!("xl/drawings/drawing{n}.xml"),
            drawing(&places).as_bytes(),
        )?;
        archive.add(
            &format!("xl/drawings/_rels/drawing{n}.xml.rels"),
            links.as_bytes(),
        )?;
        archive.add(
            &format!("xl/worksheets/_rels/sheet{n}.xml.rels"),
            format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" Type=\"{RELATIONSHIPS}/drawing\" Target=\"../drawings/drawing{n}.xml\"/></Relationships>").as_bytes(),
        )?;
        drawings.push_str(&format!("<Override PartName=\"/xl/drawings/drawing{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawing+xml\"/>"));
    }

    let mut types = format!(
        "{HEAD}<Types xmlns=\"{PACKAGE}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>"
    );
    let mut workbook =
        format!("{HEAD}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\"><sheets>");
    let mut relationships = format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\">");
    for (i, name) in names.iter().enumerate() {
        let n = i + 1;
        types.push_str(&format!("<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"));
        let mut shown = Vec::new();
        escaped(name.as_bytes(), &mut shown);
        workbook.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>",
            String::from_utf8_lossy(&shown)
        ));
        relationships.push_str(&format!("<Relationship Id=\"rId{n}\" Type=\"{RELATIONSHIPS}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"));
    }
    types.push_str(&drawings);
    types.push_str("</Types>");
    workbook.push_str("</sheets>");
    if any_formula {
        // No formula has a value in the file: the program that opens it computes them.
        workbook.push_str("<calcPr fullCalcOnLoad=\"1\"/>");
    }
    workbook.push_str("</workbook>");
    relationships.push_str(&format!(
        "<Relationship Id=\"rId{}\" Type=\"{RELATIONSHIPS}/styles\" Target=\"styles.xml\"/></Relationships>",
        names.len() + 1
    ));
    archive.add("xl/workbook.xml", workbook.as_bytes())?;
    archive.add("xl/_rels/workbook.xml.rels", relationships.as_bytes())?;
    archive.add("xl/styles.xml", looks.styles_xml().as_bytes())?;
    archive.add(
        "_rels/.rels",
        format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" Type=\"{RELATIONSHIPS}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>").as_bytes(),
    )?;
    archive.add("[Content_Types].xml", types.as_bytes())?;
    std::fs::write(output, archive.finish()?).map_err(|e| Error::new(format!("{output}: {e}")))?;
    print!("wrote {rows} rows in {} sheets", names.len());
    if charts > 0 {
        print!(", {charts} charts");
    }
    println!();
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("csv2xlsx", USAGE, run(&args))
}
