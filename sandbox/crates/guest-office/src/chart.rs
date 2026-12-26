//! Charts `csv2xlsx` puts on a sheet: columns, bars, lines, areas, a pie, a
//! doughnut, points (specification §5.17). A chart is a part of its own
//! that names the cells it shows; a drawing places it on the sheet.

use crate::Error;
use crate::look::Range;
use crate::sheet::{COLUMNS, HEAD, column};

const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const SHEET_DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";

/// The colours of the series, and of the parts of a pie: those Excel takes.
const PALETTE: [&str; 6] = ["4472C4", "ED7D31", "A5A5A5", "FFC000", "5B9BD5", "70AD47"];
/// The parts of a pie that get a colour said; further ones are left to the
/// program that opens the file.
const PARTS: usize = 60;

/// The kinds of chart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Column,
    Bar,
    Line,
    Area,
    Pie,
    Doughnut,
    Scatter,
}

/// A chart, as it was asked for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Chart {
    kind: Kind,
    stacked: bool,
    /// The column of the names along the axis, or of the x values; from 0.
    x: Option<usize>,
    /// The columns of the values: one series each.
    y: Vec<usize>,
    title: Option<String>,
    x_title: Option<String>,
    y_title: Option<String>,
    /// The rows of the values, from 1; all rows of the sheet without it.
    rows: Option<(usize, usize)>,
    /// The cell of its upper left corner: row and column from 0.
    at: Option<(usize, usize)>,
    /// How many columns and rows it covers.
    size: (usize, usize),
    /// Whether each value is written beside its bar, point or part.
    labels: bool,
    /// The colours of the series, in place of the usual ones.
    colors: Vec<String>,
    /// The columns of a column chart that are drawn as lines over it.
    lines: Vec<usize>,
    /// The columns whose values are read from an axis of their own, at the
    /// right, and drawn as lines.
    right: Vec<usize>,
    right_title: Option<String>,
    /// The columns whose series get a straight line through their values;
    /// all of them if none is named.
    trend: Option<Vec<usize>>,
    /// The kind of that line, as the file names it, with the number a
    /// kind takes, and whether its equation and how well it fits are shown.
    fit: (&'static str, Option<u8>),
    equation: bool,
    r2: bool,
    /// Bars of error on every value: the kind, as the file names it, and
    /// its number.
    errors: Option<(&'static str, Option<String>)>,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn letters(col: usize) -> String {
    let (letters, count) = column(col.min(COLUMNS - 1));
    String::from_utf8_lossy(&letters[..count]).into_owned()
}

impl Chart {
    /// Reads `column; x=A; y=C,D; title=Units by region`: the kind, then
    /// what else is said, parted by semicolons. Kinds: `column`, `bar`,
    /// `line`, `area`, `pie`, `doughnut`, `scatter`. `x=A` is the column of
    /// the names (of the x values for `scatter`), `y=C,D` or `y=C:E` the
    /// columns of the values, a series each. `stacked`; `labels` writes
    /// each value beside its mark; `trend` draws a straight line through
    /// the values of every series, `trend=C` of some; `colors=4472C4,ED7D31` are the colours
    /// of the series; `line=D` draws columns of a column chart as lines
    /// over it and `right=D` reads series from an axis of their own at the
    /// right (`rtitle=` is its title); `title=`,
    /// `xtitle=`, `ytitle=`; `rows=2:20` for other rows than all;
    /// `at=H2` for its place and `size=8x15` for the columns and rows it
    /// covers.
    pub fn parse(spec: &str) -> Result<Chart, Error> {
        let mut parts = spec.split(';').map(str::trim);
        let kind = match parts.next().unwrap_or_default() {
            "column" => Kind::Column,
            "bar" => Kind::Bar,
            "line" => Kind::Line,
            "area" => Kind::Area,
            "pie" => Kind::Pie,
            "doughnut" => Kind::Doughnut,
            "scatter" => Kind::Scatter,
            other => {
                return Err(Error::new(format!(
                    "\"{other}\" is no kind of chart; they are column, bar, line, area, pie, doughnut and scatter, as in --chart 'column; x=A; y=C,D; title=Units'"
                )));
            }
        };
        let mut chart = Chart {
            kind,
            stacked: false,
            x: None,
            y: Vec::new(),
            title: None,
            x_title: None,
            y_title: None,
            rows: None,
            at: None,
            size: (8, 15),
            labels: false,
            colors: Vec::new(),
            lines: Vec::new(),
            right: Vec::new(),
            right_title: None,
            trend: None,
            fit: ("linear", None),
            equation: false,
            r2: false,
            errors: None,
        };
        let one = |text: &str| {
            text.bytes()
                .all(|b| b.is_ascii_alphabetic())
                .then(|| Range::parse(text))
                .flatten()
                .map(|range| range.first_column())
                .ok_or_else(|| Error::new(format!("\"{text}\" is not a column, as C is")))
        };
        let several = |value: &str| -> Result<Vec<usize>, Error> {
            let mut all = Vec::new();
            for columns in value.split(',').map(str::trim) {
                let (from, to) = columns.split_once(':').unwrap_or((columns, columns));
                let (from, to) = (one(from)?, one(to)?);
                if from > to {
                    return Err(Error::new(format!(
                        "\"{columns}\": the first column comes after the last"
                    )));
                }
                all.extend(from..=to);
            }
            Ok(all)
        };
        for part in parts.filter(|part| !part.is_empty()) {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            let (key, value) = (key.trim(), value.trim());
            let text = || {
                if value.is_empty() || value.len() > 255 {
                    Err(Error::new(format!(
                        "{key}= needs a text of up to 255 characters"
                    )))
                } else {
                    Ok(Some(value.to_string()))
                }
            };
            match key {
                "stacked" if value.is_empty() => chart.stacked = true,
                "x" => chart.x = Some(one(value)?),
                "y" => chart.y.extend(several(value)?),
                "line" => chart.lines.extend(several(value)?),
                "right" => chart.right.extend(several(value)?),
                "rtitle" => chart.right_title = text()?,
                "labels" if value.is_empty() => chart.labels = true,
                "trend" if value.is_empty() => chart.trend = Some(Vec::new()),
                "trend" => chart.trend = Some(several(value)?),
                "equation" if value.is_empty() => chart.equation = true,
                "r2" if value.is_empty() => chart.r2 = true,
                "fit" => {
                    let numbered = |word: &str, range: std::ops::RangeInclusive<u8>| {
                        value
                            .strip_prefix(word)
                            .and_then(|n| n.parse::<u8>().ok())
                            .filter(|n| range.contains(n))
                    };
                    chart.fit = match value {
                        "linear" => ("linear", None),
                        "exp" => ("exp", None),
                        "log" => ("log", None),
                        "power" => ("power", None),
                        _ => match (numbered("poly", 2..=6), numbered("avg", 2..=255)) {
                            (Some(order), _) => ("poly", Some(order)),
                            (_, Some(period)) => ("movingAvg", Some(period)),
                            _ => {
                                return Err(Error::new(format!(
                                    "fit={value} is no kind of trend line; they are linear, exp, log, power, poly2 to poly6 and avg2 and more (the mean of so many values)"
                                )));
                            }
                        },
                    };
                }
                "errors" => {
                    let number = |text: &str| {
                        text.parse::<f64>()
                            .ok()
                            .filter(|n| n.is_finite() && *n >= 0.0)
                            .map(|_| Some(text.to_string()))
                            .ok_or_else(|| {
                                Error::new(format!(
                                    "errors={value} is not understood; it is a number (errors=5), a part of each value (errors=10%), sd or se"
                                ))
                            })
                    };
                    chart.errors = Some(match value {
                        "sd" => ("stdDev", Some("1".to_string())),
                        "se" => ("stdErr", None),
                        _ => match value.strip_suffix('%') {
                            Some(part) => ("percentage", number(part)?),
                            None => ("fixedVal", number(value)?),
                        },
                    });
                }
                "colors" | "colours" => {
                    chart.colors = value
                        .split(',')
                        .map(|colour| crate::look::colour(colour.trim()))
                        .collect::<Result<Vec<String>, Error>>()?;
                }
                "title" => chart.title = text()?,
                "xtitle" => chart.x_title = text()?,
                "ytitle" => chart.y_title = text()?,
                "rows" => {
                    let range = Range::parse(value).filter(|_| {
                        value.bytes().all(|b| b.is_ascii_digit() || b == b':')
                            && value.contains(':')
                    });
                    let ((first, last), _) = range
                        .ok_or_else(|| Error::new(format!("\"{value}\" is not rows, as 2:20 is")))?
                        .ends();
                    chart.rows = Some((first + 1, last + 1));
                }
                "at" => {
                    let ((row, _), (col, _)) = Range::parse(value)
                        .filter(|range| range.is_cells() && !value.contains(':'))
                        .ok_or_else(|| Error::new(format!("\"{value}\" is not a cell, as H2 is")))?
                        .ends();
                    chart.at = Some((row, col));
                }
                "size" => {
                    let size = value.split_once('x').and_then(|(columns, rows)| {
                        let columns = columns
                            .parse::<usize>()
                            .ok()
                            .filter(|n| (2..=50).contains(n))?;
                        let rows = rows
                            .parse::<usize>()
                            .ok()
                            .filter(|n| (4..=200).contains(n))?;
                        Some((columns, rows))
                    });
                    chart.size = size.ok_or_else(|| {
                        Error::new(format!(
                            "\"{value}\" is not a size, as 8x15 is: 2 to 50 columns by 4 to 200 rows"
                        ))
                    })?;
                }
                _ => {
                    return Err(Error::new(format!(
                        "\"{part}\" is not said of a chart; that is x=A, y=C,D, stacked, labels, trend, fit=poly2, equation, r2, errors=10%, colors=4472C4,ED7D31, line=D, right=D, title=…, xtitle=…, ytitle=…, rtitle=…, rows=2:20, at=H2 and size=8x15"
                    )));
                }
            }
        }
        let series = chart.y.len();
        if series == 0 || series > 50 {
            return Err(Error::new(
                "a chart needs the columns of its values, 1 to 50: y=C or y=C,D",
            ));
        }
        let round = matches!(kind, Kind::Pie | Kind::Doughnut);
        if round && series != 1 {
            return Err(Error::new("a pie or a doughnut shows one column: y=C"));
        }
        if kind == Kind::Scatter && chart.x.is_none() {
            return Err(Error::new(
                "a scatter chart needs the column of its x values: x=A",
            ));
        }
        if chart.stacked && (round || kind == Kind::Scatter) {
            return Err(Error::new(
                "stacked is for column, bar, line and area charts",
            ));
        }
        if round && (chart.x_title.is_some() || chart.y_title.is_some()) {
            return Err(Error::new(
                "a pie or a doughnut has no axes to give a title",
            ));
        }
        if chart.colors.len() > 50 {
            return Err(Error::new("colors= takes up to 50 colours"));
        }
        // A line over the columns, and an axis of its own for some series.
        let missing = chart
            .lines
            .iter()
            .chain(&chart.right)
            .find(|col| !chart.y.contains(col));
        if let Some(&col) = missing {
            return Err(Error::new(format!(
                "line= and right= name columns of y=: {} is not among them",
                letters(col)
            )));
        }
        if !chart.lines.is_empty() && kind != Kind::Column {
            return Err(Error::new(
                "line= is for a column chart: the columns named are drawn as lines over it",
            ));
        }
        if !chart.right.is_empty() {
            if !matches!(kind, Kind::Column | Kind::Line) || (kind == Kind::Line && chart.stacked) {
                return Err(Error::new(
                    "right= is for a column chart and for a line chart that is not stacked",
                ));
            }
            if kind == Kind::Column && chart.right.iter().any(|col| !chart.lines.contains(col)) {
                return Err(Error::new(
                    "in a column chart the series of right= are lines: name them in line= too",
                ));
            }
        }
        let others = |set: &[usize]| chart.y.iter().any(|col| !set.contains(col));
        if !others(&chart.lines) || !others(&chart.right) {
            return Err(Error::new(
                "line= and right= leave at least one series as it is",
            ));
        }
        if let Some(columns) = &chart.trend {
            if !matches!(kind, Kind::Column | Kind::Bar | Kind::Line | Kind::Scatter)
                || chart.stacked
            {
                return Err(Error::new(
                    "trend is for column, bar, line and scatter charts that are not stacked",
                ));
            }
            if let Some(&col) = columns.iter().find(|col| !chart.y.contains(col)) {
                return Err(Error::new(format!(
                    "trend= names columns of y=: {} is not among them",
                    letters(col)
                )));
            }
        }
        if chart.trend.is_none() && (chart.equation || chart.r2 || chart.fit != ("linear", None)) {
            return Err(Error::new(
                "fit=, equation and r2 are said of a trend line: say trend too",
            ));
        }
        if chart.errors.is_some()
            && !matches!(kind, Kind::Column | Kind::Bar | Kind::Line | Kind::Scatter)
        {
            return Err(Error::new(
                "errors= is for column, bar, line and scatter charts",
            ));
        }
        if chart.right_title.is_some() && chart.right.is_empty() {
            return Err(Error::new("rtitle= is the title of the axis of right="));
        }
        Ok(chart)
    }

    /// The cell of the upper left corner, row and column from 0, and
    /// whether that is the place asked for. Without one the chart is `nth`
    /// among such of its sheet, right of its `columns` columns, one below
    /// the other.
    pub fn place(&self, nth: usize, columns: usize) -> ((usize, usize), bool) {
        match self.at {
            Some(at) => (at, true),
            None => ((1 + nth * 17, (columns + 1).min(COLUMNS - 1)), false),
        }
    }

    /// How many columns and rows the chart covers.
    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    /// The part of the chart, for the sheet `sheet` whose first row holds
    /// names if `header` and whose last row is `last`.
    pub fn xml(&self, sheet: &str, header: bool, last: usize) -> Result<String, Error> {
        self.written(sheet, header, last, None)
    }

    /// The part of a chart that stands in a document, not on a sheet: it
    /// holds the values of `table`, the rows of the sheet `sheet` that its
    /// references name, beside each reference, because the program that
    /// opens it has no sheet to read them from. It leads by the
    /// relationship `rId1` to a workbook of those rows (`externalData`),
    /// which the caller writes beside it ([`crate::figure::workbook`]).
    pub fn with_values(
        &self,
        sheet: &str,
        header: bool,
        table: &[Vec<String>],
    ) -> Result<String, Error> {
        self.written(sheet, header, table.len(), Some(table))
    }

    /// The columns the chart shows, from 0: that of `x=` and those of `y=`.
    pub fn columns(&self) -> impl Iterator<Item = usize> + '_ {
        self.x.into_iter().chain(self.y.iter().copied())
    }

    fn written(
        &self,
        sheet: &str,
        header: bool,
        last: usize,
        table: Option<&[Vec<String>]>,
    ) -> Result<String, Error> {
        let (first, last) = self.rows.unwrap_or((if header { 2 } else { 1 }, last));
        if first > last {
            return Err(Error::new("the sheet has no rows for the chart to show"));
        }
        let sheet = format!("'{}'", escape(&sheet.replace('\'', "''")));
        let cells = |col: usize| {
            let letters = letters(col);
            format!("{sheet}!${letters}${first}:${letters}${last}")
        };
        // The values kept beside a reference: the cells of a column in
        // the rows `from` to `to`, as texts or, of those that are numbers,
        // as numbers. Nothing for a chart on a sheet.
        let kept = |col: usize, from: usize, to: usize, numbers: bool| {
            let Some(table) = table else {
                return String::new();
            };
            let mut points = String::new();
            for row in from..=to {
                let cell = table
                    .get(row - 1)
                    .and_then(|cells| cells.get(col))
                    .map_or("", |cell| cell.trim());
                let number = cell.parse::<f64>().is_ok_and(f64::is_finite);
                if cell.is_empty() || (numbers && !number) {
                    continue;
                }
                points.push_str(&format!(
                    "<c:pt idx=\"{}\"><c:v>{}</c:v></c:pt>",
                    row - from,
                    escape(cell)
                ));
            }
            let count = to + 1 - from;
            if numbers {
                format!(
                    "<c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"{count}\"/>{points}</c:numCache>"
                )
            } else {
                format!("<c:strCache><c:ptCount val=\"{count}\"/>{points}</c:strCache>")
            }
        };
        // The name of a series is the cell above its values, if the first
        // row holds names and the values begin below it.
        let named = header && first > 1;
        let palette: Vec<&str> = if self.colors.is_empty() {
            PALETTE.to_vec()
        } else {
            self.colors.iter().map(String::as_str).collect()
        };
        let round = matches!(self.kind, Kind::Pie | Kind::Doughnut);
        // Each value beside its mark; of a pie, its share.
        let labels = if self.labels {
            format!(
                "<c:dLbls><c:showLegendKey val=\"0\"/><c:showVal val=\"{}\"/><c:showCatName val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"{}\"/><c:showBubbleSize val=\"0\"/></c:dLbls>",
                u8::from(!round),
                u8::from(round)
            )
        } else {
            String::new()
        };
        // The series `i`, of the column `col`, drawn as a chart of `kind`.
        let one = |i: usize, col: usize, kind: Kind| {
            let mut series = String::new();
            series.push_str(&format!(
                "<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/>"
            ));
            if named {
                series.push_str(&format!(
                    "<c:tx><c:strRef><c:f>{sheet}!${}$1</c:f>{}</c:strRef></c:tx>",
                    letters(col),
                    kept(col, 1, 1, false)
                ));
            }
            // The colours are said, not left to the program that opens the
            // file: one that finds no theme in the workbook draws nothing.
            let colour = palette[i % palette.len()];
            let fill = format!("<a:solidFill><a:srgbClr val=\"{colour}\"/></a:solidFill>");
            match kind {
                Kind::Line => series.push_str(&format!(
                    "<c:spPr><a:ln w=\"28575\" cap=\"rnd\">{fill}<a:round/></a:ln></c:spPr><c:marker><c:symbol val=\"none\"/></c:marker>"
                )),
                // Points without a line between them.
                Kind::Scatter => series.push_str(&format!(
                    "<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"6\"/><c:spPr>{fill}<a:ln w=\"9525\">{fill}</a:ln></c:spPr></c:marker>"
                )),
                // A colour for each part of the ring.
                Kind::Pie | Kind::Doughnut => {
                    for point in 0..(last + 1 - first).min(PARTS) {
                        series.push_str(&format!(
                            "<c:dPt><c:idx val=\"{point}\"/><c:bubble3D val=\"0\"/><c:spPr><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill><a:ln w=\"9525\"><a:solidFill><a:srgbClr val=\"FFFFFF\"/></a:solidFill></a:ln></c:spPr></c:dPt>",
                            palette[point % palette.len()]
                        ));
                    }
                }
                // A bar below 0 has the colour of the others: without
                // this word LibreOffice drew it to the other side.
                Kind::Column | Kind::Bar => series.push_str(&format!(
                    "<c:spPr>{fill}</c:spPr><c:invertIfNegative val=\"0\"/>"
                )),
                _ => series.push_str(&format!("<c:spPr>{fill}</c:spPr>")),
            }
            series.push_str(&labels);
            // A straight line through the values, dotted, in their colour.
            if self
                .trend
                .as_ref()
                .is_some_and(|columns| columns.is_empty() || columns.contains(&col))
            {
                let (fit, number) = self.fit;
                let number = match (fit, number) {
                    ("poly", Some(order)) => format!("<c:order val=\"{order}\"/>"),
                    (_, Some(period)) => format!("<c:period val=\"{period}\"/>"),
                    _ => String::new(),
                };
                series.push_str(&format!(
                    "<c:trendline><c:spPr><a:ln w=\"19050\" cap=\"rnd\">{fill}<a:prstDash val=\"sysDot\"/></a:ln></c:spPr><c:trendlineType val=\"{fit}\"/>{number}<c:dispRSqr val=\"{}\"/><c:dispEq val=\"{}\"/></c:trendline>",
                    u8::from(self.r2),
                    u8::from(self.equation)
                ));
            }
            // Bars of error, up and down from every value.
            if let Some((how, number)) = &self.errors {
                let direction = match kind {
                    Kind::Scatter => "<c:errDir val=\"y\"/>",
                    _ => "",
                };
                let number = number
                    .as_ref()
                    .map_or(String::new(), |number| format!("<c:val val=\"{number}\"/>"));
                series.push_str(&format!(
                    "<c:errBars>{direction}<c:errBarType val=\"both\"/><c:errValType val=\"{how}\"/><c:noEndCap val=\"0\"/>{number}<c:spPr><a:ln w=\"9525\"><a:solidFill><a:srgbClr val=\"595959\"/></a:solidFill></a:ln></c:spPr></c:errBars>"
                ));
            }
            let values = format!(
                "<c:numRef><c:f>{}</c:f>{}</c:numRef>",
                cells(col),
                kept(col, first, last, true)
            );
            if kind == Kind::Scatter {
                let (x, held) = self.x.map_or((String::new(), String::new()), |x| {
                    (cells(x), kept(x, first, last, true))
                });
                series.push_str(&format!(
                    "<c:xVal><c:numRef><c:f>{x}</c:f>{held}</c:numRef></c:xVal><c:yVal>{values}</c:yVal><c:smooth val=\"0\"/>"
                ));
            } else {
                if let Some(x) = self.x {
                    series.push_str(&format!(
                        "<c:cat><c:strRef><c:f>{}</c:f>{}</c:strRef></c:cat>",
                        cells(x),
                        kept(x, first, last, false)
                    ));
                }
                series.push_str(&format!("<c:val>{values}</c:val>"));
                if kind == Kind::Line {
                    series.push_str("<c:smooth val=\"0\"/>");
                }
            }
            series.push_str("</c:ser>");
            series
        };
        // The series by where they are drawn: as the chart is, as lines
        // over it, and as lines read from the axis at the right.
        let (mut series, mut over, mut beside) = (String::new(), String::new(), String::new());
        for (i, &col) in self.y.iter().enumerate() {
            if self.right.contains(&col) {
                beside.push_str(&one(i, col, Kind::Line));
            } else if self.lines.contains(&col) {
                over.push_str(&one(i, col, Kind::Line));
            } else {
                series.push_str(&one(i, col, self.kind));
            }
        }
        // The size is said: without one Excel takes its largest.
        let sized = |text: &str, size: u32| {
            format!(
                "<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz=\"{size}\" b=\"0\"/></a:pPr><a:r><a:rPr lang=\"en-US\" sz=\"{size}\" b=\"0\"/><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title>",
                escape(text)
            )
        };
        let text = |text: &str| sized(text, 1000);
        let title = |title: &Option<String>| title.as_deref().map(text).unwrap_or_default();
        let heading = self
            .title
            .as_deref()
            .map(|title| sized(title, 1400))
            .unwrap_or_default();
        let (names, values) = (100_000_001u32, 100_000_002u32);
        let ids = format!("<c:axId val=\"{names}\"/><c:axId val=\"{values}\"/>");
        let grouping = if self.stacked { "stacked" } else { "standard" };
        let plot = match self.kind {
            Kind::Column | Kind::Bar => format!(
                "<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>{series}<c:gapWidth val=\"150\"/>{}{ids}</c:barChart>",
                if self.kind == Kind::Bar { "bar" } else { "col" },
                if self.stacked { "stacked" } else { "clustered" },
                if self.stacked {
                    "<c:overlap val=\"100\"/>"
                } else {
                    ""
                }
            ),
            Kind::Line => format!(
                "<c:lineChart><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>{series}<c:marker val=\"1\"/>{ids}</c:lineChart>"
            ),
            Kind::Area => format!(
                "<c:areaChart><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>{series}{ids}</c:areaChart>"
            ),
            Kind::Pie => format!(
                "<c:pieChart><c:varyColors val=\"1\"/>{series}<c:firstSliceAng val=\"0\"/></c:pieChart>"
            ),
            Kind::Doughnut => format!(
                "<c:doughnutChart><c:varyColors val=\"1\"/>{series}<c:firstSliceAng val=\"0\"/><c:holeSize val=\"50\"/></c:doughnutChart>"
            ),
            Kind::Scatter => format!(
                "<c:scatterChart><c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>{series}{ids}</c:scatterChart>"
            ),
        };
        // Lines over the chart, on its axes and on a second pair.
        let (names2, values2) = (100_000_003u32, 100_000_004u32);
        let lines = |series: &str, names: u32, values: u32| {
            if series.is_empty() {
                String::new()
            } else {
                format!(
                    "<c:lineChart><c:grouping val=\"standard\"/><c:varyColors val=\"0\"/>{series}<c:marker val=\"1\"/><c:axId val=\"{names}\"/><c:axId val=\"{values}\"/></c:lineChart>"
                )
            }
        };
        let plot = format!(
            "{plot}{}{}",
            lines(&over, names, values),
            lines(&beside, names2, values2)
        );
        // The axis of the values: where it stands, what it crosses.
        let value_axis = |id: u32,
                          crosses: u32,
                          position: &str,
                          lines: bool,
                          title: &Option<String>,
                          between: &str| {
            format!(
                "<c:valAx><c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{position}\"/>{}{}<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{crosses}\"/><c:crosses val=\"autoZero\"/><c:crossBetween val=\"{between}\"/></c:valAx>",
                if lines {
                    "<c:majorGridlines><c:spPr><a:ln w=\"9525\"><a:solidFill><a:srgbClr val=\"D9D9D9\"/></a:solidFill></a:ln></c:spPr></c:majorGridlines>"
                } else {
                    ""
                },
                title.as_deref().map(text).unwrap_or_default(),
            )
        };
        let flat = self.kind == Kind::Bar;
        let axes = match self.kind {
            Kind::Pie | Kind::Doughnut => String::new(),
            Kind::Scatter => format!(
                "{}{}",
                value_axis(names, values, "b", false, &self.x_title, "midCat"),
                value_axis(values, names, "l", true, &self.y_title, "midCat")
            ),
            // The names stand at the low end, clear of bars below 0.
            _ => format!(
                "<c:catAx><c:axId val=\"{names}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{}\"/>{}<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"low\"/><c:crossAx val=\"{values}\"/><c:crosses val=\"autoZero\"/><c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>{}",
                if flat { "l" } else { "b" },
                title(&self.x_title),
                value_axis(
                    values,
                    names,
                    if flat { "b" } else { "l" },
                    true,
                    &self.y_title,
                    if self.kind == Kind::Area {
                        "midCat"
                    } else {
                        "between"
                    }
                )
            ),
        };
        // The second pair: an axis of values at the right, and one of
        // names that is not shown.
        let axes = if beside.is_empty() {
            axes
        } else {
            format!(
                "{axes}<c:valAx><c:axId val=\"{values2}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"r\"/>{}<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{names2}\"/><c:crosses val=\"max\"/><c:crossBetween val=\"between\"/></c:valAx><c:catAx><c:axId val=\"{names2}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"1\"/><c:axPos val=\"b\"/><c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{values2}\"/><c:crosses val=\"autoZero\"/><c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>",
                title(&self.right_title)
            )
        };
        // A legend where there is more than one thing to tell apart.
        let legend = if round || self.y.len() > 1 {
            "<c:legend><c:legendPos val=\"r\"/><c:overlay val=\"0\"/></c:legend>"
        } else {
            ""
        };
        Ok(format!(
            "{HEAD}<c:chartSpace xmlns:c=\"{CHART}\" xmlns:a=\"{DRAWING}\" xmlns:r=\"{RELATIONSHIPS}\"><c:chart>{}<c:autoTitleDeleted val=\"{}\"/><c:plotArea><c:layout/>{plot}{axes}</c:plotArea>{legend}<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart>{}</c:chartSpace>",
            heading,
            u8::from(self.title.is_none()),
            // A chart in a document leads to the workbook of its values,
            // which the program that opens it edits ("Edit data").
            if table.is_some() {
                "<c:externalData r:id=\"rId1\"><c:autoUpdate val=\"0\"/></c:externalData>"
            } else {
                ""
            },
        ))
    }
}

/// Where a chart is: its upper left cell, row and column from 0, and the
/// columns and rows it covers.
pub type Place = ((usize, usize), (usize, usize));

/// The element that places one chart: `id` is its number among what lies
/// on the sheet, `relationship` leads from the drawing to the chart. With
/// `alone` the element says its namespaces itself, to stand in a drawing
/// another program wrote.
pub fn anchor(place: Place, id: usize, relationship: &str, alone: bool) -> String {
    let ((row, col), (columns, rows)) = place;
    let corner = |name: &str, col: usize, row: usize| {
        format!(
            "<xdr:{name}><xdr:col>{col}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:{name}>"
        )
    };
    let spaces = if alone {
        format!(" xmlns:xdr=\"{SHEET_DRAWING}\" xmlns:a=\"{DRAWING}\"")
    } else {
        String::new()
    };
    format!(
        "<xdr:twoCellAnchor{spaces}>{}{}<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{id}\" name=\"Chart {id}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"{CHART}\"><c:chart xmlns:c=\"{CHART}\" xmlns:r=\"{RELATIONSHIPS}\" r:id=\"{relationship}\"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>",
        corner("from", col, row),
        corner("to", col + columns, row + rows),
    )
}

/// The part that places charts on a sheet: for each its upper left cell
/// (row and column from 0) and the columns and rows it covers. The chart
/// `n`, from 1, is the relationship `rIdn` of the part.
pub fn drawing(places: &[Place]) -> String {
    let mut out = format!("{HEAD}<xdr:wsDr xmlns:xdr=\"{SHEET_DRAWING}\" xmlns:a=\"{DRAWING}\">");
    for (i, &place) in places.iter().enumerate() {
        out.push_str(&anchor(place, i + 2, &format!("rId{}", i + 1), false));
    }
    out.push_str("</xdr:wsDr>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chart_names_the_cells_it_shows() {
        let chart = Chart::parse("column; x=A; y=C,E:F; title=Units & more; stacked; ytitle=pcs")
            .expect("chart");
        assert_eq!(chart.place(0, 6), ((1, 7), false));
        assert_eq!(chart.place(1, 6), ((18, 7), false));
        let xml = chart.xml("It's", true, 9).expect("xml");
        for wanted in [
            "<a:rPr lang=\"en-US\" sz=\"1400\" b=\"0\"/><a:t>Units &amp; more</a:t>",
            "<a:rPr lang=\"en-US\" sz=\"1000\" b=\"0\"/><a:t>pcs</a:t>",
            "<c:autoTitleDeleted val=\"0\"/>",
            "<c:barDir val=\"col\"/><c:grouping val=\"stacked\"/>",
            "<c:ser><c:idx val=\"1\"/><c:order val=\"1\"/><c:tx><c:strRef><c:f>'It''s'!$E$1</c:f></c:strRef></c:tx><c:spPr><a:solidFill><a:srgbClr val=\"ED7D31\"/></a:solidFill></c:spPr><c:invertIfNegative val=\"0\"/><c:cat><c:strRef><c:f>'It''s'!$A$2:$A$9</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>'It''s'!$E$2:$E$9</c:f></c:numRef></c:val></c:ser>",
            "<c:overlap val=\"100\"/><c:axId val=\"100000001\"/><c:axId val=\"100000002\"/></c:barChart><c:catAx>",
            "<c:legend>",
        ] {
            assert!(xml.contains(wanted), "{wanted}\n{xml}");
        }
        assert_eq!(xml.matches("<c:ser>").count(), 3);
        // Without names in the first row, and other rows; one series: no legend.
        let xml = Chart::parse("line;y=B;rows=3:5")
            .expect("chart")
            .xml("S", false, 9)
            .expect("xml");
        assert!(xml.contains("<c:ser><c:idx val=\"0\"/><c:order val=\"0\"/><c:spPr><a:ln w=\"28575\" cap=\"rnd\"><a:solidFill><a:srgbClr val=\"4472C4\"/></a:solidFill><a:round/></a:ln></c:spPr><c:marker><c:symbol val=\"none\"/></c:marker><c:val><c:numRef><c:f>'S'!$B$3:$B$5</c:f></c:numRef></c:val><c:smooth val=\"0\"/></c:ser>"), "{xml}");
        assert!(!xml.contains("<c:legend>") && xml.contains("<c:autoTitleDeleted val=\"1\"/>"));
        let xml = Chart::parse("scatter; x=A; y=B")
            .expect("chart")
            .xml("S", true, 4)
            .expect("xml");
        assert!(xml.contains("<c:xVal><c:numRef><c:f>'S'!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>'S'!$B$2:$B$4</c:f></c:numRef></c:yVal>"));
        assert_eq!(xml.matches("<c:valAx>").count(), 2);
        let xml = Chart::parse("pie; x=A; y=B; at=D3; size=6x12")
            .expect("chart")
            .xml("S", true, 4)
            .expect("xml");
        assert!(
            xml.contains("<c:pieChart><c:varyColors val=\"1\"/>")
                && !xml.contains("Ax>")
                && xml.contains("<c:legend>")
        );
        assert!(
            Chart::parse("pie; y=B")
                .expect("chart")
                .xml("S", true, 1)
                .is_err()
        );
        for spec in [
            "",
            "cake; y=B",
            "pie; y=B,C",
            "scatter; y=B",
            "column",
            "column; y=B; colour=red",
            "pie; y=B; stacked",
            "line; y=1",
            "line; y=D:B",
            "line; y=B; size=1x1",
            "line; y=B; at=H",
            "line; y=B; rows=5",
        ] {
            assert!(Chart::parse(spec).is_err(), "{spec}");
        }
        // A line over the columns, read from an axis at the right; values
        // beside the marks; colours of one's own.
        let xml = Chart::parse(
            "column; x=A; y=B:D; line=C,D; right=D; rtitle=Share; labels; colors=#112233,445566",
        )
        .expect("chart")
        .xml("S", true, 5)
        .expect("xml");
        assert_eq!(xml.matches("<c:lineChart>").count(), 2);
        assert_eq!(xml.matches("<c:valAx>").count(), 2);
        assert_eq!(xml.matches("<c:catAx>").count(), 2);
        assert_eq!(xml.matches("<c:dLbls>").count(), 3);
        for wanted in [
            "<c:idx val=\"2\"/><c:order val=\"2\"/><c:tx><c:strRef><c:f>'S'!$D$1</c:f></c:strRef></c:tx><c:spPr><a:ln w=\"28575\" cap=\"rnd\"><a:solidFill><a:srgbClr val=\"112233\"/>",
            "<c:axId val=\"100000003\"/><c:axId val=\"100000004\"/></c:lineChart><c:catAx><c:axId val=\"100000001\"/>",
            "<c:axPos val=\"r\"/><c:title>",
            "<a:t>Share</a:t>",
            "<c:crossAx val=\"100000003\"/><c:crosses val=\"max\"/>",
            "<c:showVal val=\"1\"/><c:showCatName val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"0\"/>",
        ] {
            assert!(xml.contains(wanted), "{wanted}\n{xml}");
        }
        let xml = Chart::parse("scatter; x=A; y=B,C; trend=C")
            .expect("chart")
            .xml("S", true, 5)
            .expect("xml");
        assert_eq!(xml.matches("<c:trendline>").count(), 1);
        assert!(xml.contains("<c:trendlineType val=\"linear\"/><c:dispRSqr val=\"0\"/><c:dispEq val=\"0\"/></c:trendline><c:xVal>"), "{xml}");
        for spec in [
            "pie; y=B; trend",
            "column; y=B,C; stacked; trend",
            "line; y=B; trend=C",
            "area; y=B; trend",
        ] {
            assert!(Chart::parse(spec).is_err(), "{spec}");
        }
        let xml = Chart::parse("scatter; x=A; y=B; trend; fit=poly3; equation; r2; errors=10%")
            .expect("chart")
            .xml("S", true, 5)
            .expect("xml");
        assert!(xml.contains("<c:trendlineType val=\"poly\"/><c:order val=\"3\"/><c:dispRSqr val=\"1\"/><c:dispEq val=\"1\"/></c:trendline><c:errBars><c:errDir val=\"y\"/><c:errBarType val=\"both\"/><c:errValType val=\"percentage\"/><c:noEndCap val=\"0\"/><c:val val=\"10\"/><c:spPr>"), "{xml}");
        let xml = Chart::parse("column; y=B; trend; fit=avg3; errors=se")
            .expect("chart")
            .xml("S", true, 5)
            .expect("xml");
        assert!(xml.contains("<c:trendlineType val=\"movingAvg\"/><c:period val=\"3\"/>") && xml.contains("<c:errBars><c:errBarType val=\"both\"/><c:errValType val=\"stdErr\"/><c:noEndCap val=\"0\"/><c:spPr>"), "{xml}");
        for spec in [
            "column; y=B; fit=exp",
            "column; y=B; trend; fit=poly7",
            "column; y=B; trend; fit=cubic",
            "pie; y=B; errors=5",
            "column; y=B; errors=-1",
            "column; y=B; errors=x%",
        ] {
            assert!(Chart::parse(spec).is_err(), "{spec}");
        }
        // In a document: the values stand beside each reference.
        let table: Vec<Vec<String>> =
            ["Region,Units", "North,120", "South,n/a", "East & West,45.5"]
                .iter()
                .map(|row| row.split(',').map(str::to_string).collect())
                .collect();
        let xml = Chart::parse("column; x=A; y=B")
            .expect("chart")
            .with_values("Sheet1", true, &table)
            .expect("xml");
        assert!(xml.contains("<c:tx><c:strRef><c:f>'Sheet1'!$B$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>Units</c:v></c:pt></c:strCache></c:strRef></c:tx>"), "{xml}");
        assert!(xml.contains("<c:cat><c:strRef><c:f>'Sheet1'!$A$2:$A$4</c:f><c:strCache><c:ptCount val=\"3\"/><c:pt idx=\"0\"><c:v>North</c:v></c:pt><c:pt idx=\"1\"><c:v>South</c:v></c:pt><c:pt idx=\"2\"><c:v>East &amp; West</c:v></c:pt></c:strCache></c:strRef></c:cat>"), "{xml}");
        assert!(xml.contains("<c:val><c:numRef><c:f>'Sheet1'!$B$2:$B$4</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"3\"/><c:pt idx=\"0\"><c:v>120</c:v></c:pt><c:pt idx=\"2\"><c:v>45.5</c:v></c:pt></c:numCache></c:numRef></c:val>"), "{xml}");
        let xml = Chart::parse("scatter; x=B; y=B")
            .expect("chart")
            .with_values("Sheet1", true, &table)
            .expect("xml");
        assert!(
            xml.contains("<c:xVal><c:numRef><c:f>'Sheet1'!$B$2:$B$4</c:f><c:numCache>"),
            "{xml}"
        );
        let xml = Chart::parse("pie; y=B; labels")
            .expect("chart")
            .xml("S", true, 5)
            .expect("xml");
        assert!(
            xml.contains("<c:showVal val=\"0\"/>") && xml.contains("<c:showPercent val=\"1\"/>")
        );
        for spec in [
            "line; y=B; line=B",
            "column; y=B,C; line=B,C",
            "column; y=B,C; right=C",
            "pie; y=B; right=B",
            "column; y=B,C; line=D",
            "line; y=B,C; rtitle=x",
            "column; y=B; colors=red",
            "line; y=B,C; stacked; right=C",
        ] {
            assert!(Chart::parse(spec).is_err(), "{spec}");
        }
        let placed = drawing(&[((1, 7), (8, 15)), ((18, 7), (8, 15))]);
        assert!(placed.contains("<xdr:from><xdr:col>7</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>18</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>15</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>33</xdr:row>"));
        assert!(placed.contains("r:id=\"rId2\""));
    }
}
