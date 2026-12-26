//! Looks that cells take when they hold certain values: the conditional
//! formats `csv2xlsx` writes into a sheet (specification §5.17).

use crate::Error;
use crate::look::{Look, Range, colour};
use crate::sheet::{COLUMNS, ROWS, column};

/// When cells get their look.
#[derive(Clone, PartialEq, Debug)]
enum Condition {
    /// Compared with a value: the operator as the file names it, the value.
    Compared(&'static str, String),
    /// Between two values, both included.
    Between(String, String),
    /// The text holds this text.
    Contains(String),
    /// A value another cell of the range has too, or none has.
    Duplicate(bool),
    /// Empty, or not.
    Blank(bool),
    /// Among the largest or the smallest: how many, whether that is a
    /// share of the cells in hundredths, whether the smallest.
    Rank(u32, bool, bool),
    /// Above the average of the range, or below it.
    Average(bool),
    /// A formula that is true, written for the first cell of the range.
    Formula(String),
    /// A colour for each cell between two or three, by its value.
    Scale(Vec<String>),
    /// A bar in each cell as long as its value is large.
    Bar(Bar),
    /// One of a set of small pictures in each cell, by its value: the set
    /// as the file names it, how many it has, whether in the other order.
    Icons(Icons),
}

/// How the bars of cells look.
#[derive(Clone, PartialEq, Debug)]
struct Bar {
    colour: String,
    /// One colour throughout, not fading to the right.
    solid: bool,
    /// The values of the shortest and of the longest bar, where they are
    /// not the least and the greatest of the cells.
    min: Option<String>,
    max: Option<String>,
    /// The colour of the bars of values below 0.
    negative: Option<String>,
}

/// Small pictures in cells.
#[derive(Clone, PartialEq, Debug)]
struct Icons {
    /// The set, as the file names it.
    set: &'static str,
    /// Whether the set is of the format after 2007.
    newer: bool,
    /// The greatest values get the first picture, not the last.
    reverse: bool,
    /// The pictures without the values.
    only: bool,
    /// Where the second picture and those after it begin, and whether
    /// these are values, not parts of a hundred of the span.
    steps: Vec<String>,
    numbers: bool,
}

/// The sets of small pictures, as a condition names them and as the file does.
const ICONS: [&str; 20] = [
    "3Arrows",
    "3ArrowsGray",
    "3Flags",
    "3TrafficLights1",
    "3TrafficLights2",
    "3Signs",
    "3Symbols",
    "3Symbols2",
    "4Arrows",
    "4ArrowsGray",
    "4RedToBlack",
    "4Rating",
    "4TrafficLights",
    "5Arrows",
    "5ArrowsGray",
    "5Rating",
    "5Quarters",
    // The format after 2007.
    "3Stars",
    "3Triangles",
    "5Boxes",
];
const OLDER: usize = 17;

const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";

/// A conditional format: cells, a condition, a look.
#[derive(Clone, PartialEq, Debug)]
pub struct When {
    range: Range,
    condition: Condition,
    /// The look, for the conditions that give one.
    pub look: Option<Look>,
}

/// A value as a formula holds it: a number as it is, a text in quotes.
fn operand(text: &str) -> Result<String, Error> {
    if text.is_empty() {
        return Err(Error::new("a condition needs a value, as >100 has"));
    }
    let number = text.parse::<f64>().is_ok_and(f64::is_finite)
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'));
    Ok(if number {
        text.to_string()
    } else {
        format!("\"{}\"", text.replace('"', "\"\""))
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

impl Icons {
    /// What the element of the set says beside its name.
    fn said(&self) -> String {
        format!(
            "{}{}",
            if self.only { " showValue=\"0\"" } else { "" },
            if self.reverse { " reverse=\"1\"" } else { "" }
        )
    }
}

/// The name that joins the two parts of a condition: no other condition
/// of the sheet has it.
fn name(sheet: usize, priority: usize) -> String {
    format!(
        "{{A6E1DE00-{:04X}-4000-8000-{priority:012X}}}",
        sheet & 0xFFFF
    )
}

/// What stands at the end of a sheet for the conditions with a part of the
/// newer kind, around those parts.
pub fn extensions(parts: &str) -> String {
    format!("<extLst>{}</extLst>", extension_of(parts))
}

/// The same without the list around it, for a sheet that has such a list.
pub fn extension_of(parts: &str) -> String {
    format!(
        "<ext xmlns:x14=\"{X14}\" uri=\"{{78C0D931-6437-407d-A8EE-F0AAD7539E65}}\"><x14:conditionalFormattings>{parts}</x14:conditionalFormattings></ext>"
    )
}

impl When {
    /// Reads a range (`C2:C99`, `C`), a condition and what follows it: a
    /// look, as `--style` takes one, or colours for `scale` and `bar`.
    ///
    /// Conditions: `>100`, `>=`, `<`, `<=`, `=`, `<>` with a number or a
    /// text; `10..20`; `contains:TEXT`; `duplicate`, `unique`; `blank`,
    /// `not-blank`; `top:3`, `bottom:3`, `top:10%`; `above-average`,
    /// `below-average`; `formula:C2>$F$1`; `scale` with two or three
    /// colours (`F8696B:FFEB84:63BE7B`); `bar` with one, and then `solid`,
    /// `min=N`, `max=N`, `negative=RRGGBB`; `icons` with the name of a set
    /// (`3TrafficLights1`, `5Arrows`, `3Stars`), and then `reverse`, `only`,
    /// `at=50:80` and `numbers`.
    pub fn parse(range: &str, condition: &str, last: &str) -> Result<When, Error> {
        let cells = Range::parse(range)
            .ok_or_else(|| Error::new(format!("\"{range}\" is not a range, as C2:C99 or C is")))?;
        let unknown = || {
            Error::new(format!(
                "\"{condition}\" is no condition; they are >N, >=N, <N, <=N, =N, <>N, A..B, contains:TEXT, duplicate, unique, blank, not-blank, top:N, bottom:N, top:N%, above-average, below-average, formula:…, scale, bar and icons"
            ))
        };
        let rank = |text: &str, bottom: bool| -> Result<Condition, Error> {
            let (digits, percent) = match text.strip_suffix('%') {
                Some(digits) => (digits, true),
                None => (text, false),
            };
            let most = if percent { 100 } else { 1000 };
            digits
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=most).contains(n))
                .map(|n| Condition::Rank(n, percent, bottom))
                .ok_or_else(|| {
                    Error::new(format!(
                        "\"{text}\" is not a number of cells from 1 to 1000, or a share as 10%"
                    ))
                })
        };
        let parsed = match condition {
            "duplicate" => Condition::Duplicate(true),
            "unique" => Condition::Duplicate(false),
            "blank" => Condition::Blank(true),
            "not-blank" => Condition::Blank(false),
            "above-average" => Condition::Average(true),
            "below-average" => Condition::Average(false),
            "scale" => {
                let colours = last
                    .split(':')
                    .map(colour)
                    .collect::<Result<Vec<String>, Error>>()?;
                if !(2..=3).contains(&colours.len()) {
                    return Err(Error::new(
                        "scale takes two or three colours, as F8696B:FFEB84:63BE7B",
                    ));
                }
                Condition::Scale(colours)
            }
            "bar" => {
                let mut parts = last.split(',').map(str::trim);
                let mut bar = Bar {
                    colour: colour(parts.next().unwrap_or_default())?,
                    solid: false,
                    min: None,
                    max: None,
                    negative: None,
                };
                let value = |text: &str| {
                    text.parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .map(|_| Some(text.to_string()))
                        .ok_or_else(|| Error::new(format!("\"{text}\" is not a number")))
                };
                for part in parts {
                    match part.split_once('=') {
                        None if part == "solid" => bar.solid = true,
                        Some(("min", text)) => bar.min = value(text)?,
                        Some(("max", text)) => bar.max = value(text)?,
                        Some(("negative", text)) => bar.negative = Some(colour(text)?),
                        _ => {
                            return Err(Error::new(format!(
                                "\"{part}\" is not said of bars; that is a colour and then solid, min=N, max=N and negative=RRGGBB, as 638EC6,solid,min=0"
                            )));
                        }
                    }
                }
                Condition::Bar(bar)
            }
            "icons" => {
                let mut parts = last.split(',').map(str::trim);
                let first = parts.next().unwrap_or_default();
                let (name, mut reverse) = match first.strip_suffix(":reverse") {
                    Some(name) => (name, true),
                    None => (first, false),
                };
                let at = ICONS
                    .iter()
                    .position(|set| set.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        Error::new(format!(
                            "\"{name}\" is no set of icons; they are {}",
                            ICONS.join(", ")
                        ))
                    })?;
                let set = ICONS[at];
                let count = usize::from(set.as_bytes()[0] - b'0');
                let (mut only, mut numbers, mut steps) = (false, false, Vec::new());
                for part in parts {
                    match part.split_once('=') {
                        None if part == "reverse" => reverse = true,
                        None if part == "only" => only = true,
                        None if part == "numbers" => numbers = true,
                        Some(("at", values)) => {
                            steps = values.split(':').map(str::to_string).collect();
                            let mut before = f64::NEG_INFINITY;
                            for step in &steps {
                                let value = step.parse::<f64>().ok().filter(|n| n.is_finite());
                                let Some(value) = value.filter(|&value| value > before) else {
                                    return Err(Error::new(format!(
                                        "at={values} is not rising numbers, as at=50:80 is"
                                    )));
                                };
                                before = value;
                            }
                            if steps.len() != count - 1 {
                                return Err(Error::new(format!(
                                    "{set} has {count} icons, so at= takes {} numbers parted by colons: where the second icon begins, and each one after it",
                                    count - 1
                                )));
                            }
                        }
                        _ => {
                            return Err(Error::new(format!(
                                "\"{part}\" is not said of icons; that is a set and then reverse, only, at=50:80 and numbers, as 3TrafficLights1,at=50:80,numbers"
                            )));
                        }
                    }
                }
                if steps.is_empty() {
                    if numbers {
                        return Err(Error::new("numbers says what at= counts in: give at= too"));
                    }
                    steps = (1..count)
                        .map(|step| (step * 100 / count).to_string())
                        .collect();
                } else if !numbers
                    && steps.iter().any(|step| {
                        step.parse::<f64>()
                            .is_ok_and(|n| !(0.0..=100.0).contains(&n))
                    })
                {
                    return Err(Error::new(
                        "at= counts in parts of a hundred of the span of the values, 0 to 100; say numbers if it holds values",
                    ));
                }
                Condition::Icons(Icons {
                    set,
                    newer: at >= OLDER,
                    reverse,
                    only,
                    steps,
                    numbers,
                })
            }
            other => {
                if let Some(text) = other.strip_prefix("contains:") {
                    if text.is_empty() {
                        return Err(unknown());
                    }
                    Condition::Contains(text.to_string())
                } else if let Some(formula) = other.strip_prefix("formula:") {
                    let formula = formula.strip_prefix('=').unwrap_or(formula);
                    if formula.is_empty() || formula.len() > 2000 {
                        return Err(unknown());
                    }
                    let prefixed = crate::formula::prefixed(formula.as_bytes());
                    Condition::Formula(String::from_utf8_lossy(&prefixed).into_owned())
                } else if let Some(count) = other.strip_prefix("top:") {
                    rank(count, false)?
                } else if let Some(count) = other.strip_prefix("bottom:") {
                    rank(count, true)?
                } else if let Some((operator, value)) = [
                    (">=", "greaterThanOrEqual"),
                    ("<=", "lessThanOrEqual"),
                    ("<>", "notEqual"),
                    (">", "greaterThan"),
                    ("<", "lessThan"),
                    ("=", "equal"),
                ]
                .iter()
                .find_map(|(sign, name)| Some((*name, other.strip_prefix(sign)?)))
                {
                    Condition::Compared(operator, operand(value)?)
                } else if let Some((low, high)) = other.split_once("..") {
                    Condition::Between(operand(low)?, operand(high)?)
                } else {
                    return Err(unknown());
                }
            }
        };
        let look = match parsed {
            Condition::Scale(_) | Condition::Bar(_) | Condition::Icons(..) => None,
            _ => {
                let look = Look::parse(last)?;
                if look.align.is_some() || look.wrap.is_some() || look.format.is_some() {
                    return Err(Error::new(
                        "a look for a condition is bold, italic, border, color=RRGGBB and fill=RRGGBB; left, center, right, wrap and format= are not for it",
                    ));
                }
                if look == Look::default() {
                    return Err(Error::new("a condition needs a look, as fill=FFC7CE"));
                }
                Some(look)
            }
        };
        Ok(When {
            range: cells,
            condition: parsed,
            look,
        })
    }

    /// The first cell and the range, as the file writes them.
    fn cells(&self) -> (String, String) {
        let ((top, bottom), (left, right)) = self.range.ends();
        let cell = |row: usize, col: usize| {
            let (letters, count) = column(col.min(COLUMNS - 1));
            format!(
                "{}{}",
                String::from_utf8_lossy(&letters[..count]),
                row.min(ROWS - 1) + 1
            )
        };
        let first = cell(top, left);
        let range = format!("{first}:{}", cell(bottom, right));
        (first, range)
    }

    /// What says, at the end of the sheet, the part of a condition that
    /// the format got after 2007: bars of one colour throughout, or with a
    /// colour of their own below 0. `None` for a condition without such a
    /// part. `sheet` and `priority` make the name that joins the two.
    pub fn extension(&self, sheet: usize, priority: usize) -> Option<String> {
        if let Condition::Icons(icons) = &self.condition {
            if !icons.newer {
                return None;
            }
            let kind = if icons.numbers { "num" } else { "percent" };
            let steps: String = icons
                .steps
                .iter()
                .map(|step| format!("<x14:cfvo type=\"{kind}\"><xm:f>{step}</xm:f></x14:cfvo>"))
                .collect();
            return Some(format!(
                "<x14:conditionalFormatting xmlns:x14=\"{X14}\" xmlns:xm=\"http://schemas.microsoft.com/office/excel/2006/main\"><x14:cfRule type=\"iconSet\" priority=\"{priority}\" id=\"{}\"><x14:iconSet iconSet=\"{}\"{}><x14:cfvo type=\"percent\"><xm:f>0</xm:f></x14:cfvo>{steps}</x14:iconSet></x14:cfRule><xm:sqref>{}</xm:sqref></x14:conditionalFormatting>",
                name(sheet, priority),
                icons.set,
                icons.said(),
                self.cells().1
            ));
        }
        let Condition::Bar(bar) = &self.condition else {
            return None;
        };
        if !bar.solid && bar.negative.is_none() {
            return None;
        }
        let end = |value: &Option<String>, auto: &str| match value {
            Some(value) => format!("<x14:cfvo type=\"num\"><xm:f>{value}</xm:f></x14:cfvo>"),
            None => format!("<x14:cfvo type=\"{auto}\"/>"),
        };
        let negative = bar.negative.as_ref().map_or(String::new(), |colour| {
            format!("<x14:negativeFillColor rgb=\"FF{colour}\"/>")
        });
        Some(format!(
            "<x14:conditionalFormatting xmlns:x14=\"{X14}\" xmlns:xm=\"http://schemas.microsoft.com/office/excel/2006/main\"><x14:cfRule type=\"dataBar\" id=\"{}\"><x14:dataBar minLength=\"0\" maxLength=\"100\" gradient=\"{}\" negativeBarColorSameAsPositive=\"{}\">{}{}{negative}<x14:axisColor rgb=\"FF000000\"/></x14:dataBar></x14:cfRule><xm:sqref>{}</xm:sqref></x14:conditionalFormatting>",
            name(sheet, priority),
            u8::from(!bar.solid),
            u8::from(bar.negative.is_none()),
            end(&bar.min, "autoMin"),
            end(&bar.max, "autoMax"),
            self.cells().1
        ))
    }

    /// The element for the sheet. `priority` is its place among the
    /// conditions of the sheet, from 1; `look` the number of its look among
    /// those of the workbook (`dxfs`); `sheet` the number of the sheet.
    pub fn xml(&self, sheet: usize, priority: usize, look: Option<usize>) -> String {
        // A set of the format after 2007 is said at the end of the sheet only.
        if matches!(&self.condition, Condition::Icons(icons) if icons.newer) {
            return String::new();
        }
        let (first, range) = self.cells();
        let mut rule = format!("<conditionalFormatting sqref=\"{range}\"><cfRule type=\"");
        let look = look.map_or(String::new(), |look| format!(" dxfId=\"{look}\""));
        let plain = |kind: &str, more: &str, formulas: &[String]| {
            let mut out = format!("{kind}\"{look} priority=\"{priority}\"{more}");
            if formulas.is_empty() {
                out.push_str("/>");
            } else {
                out.push('>');
                for formula in formulas {
                    out.push_str(&format!("<formula>{}</formula>", escape(formula)));
                }
                out.push_str("</cfRule>");
            }
            out
        };
        let colours = |colours: &[String]| {
            colours
                .iter()
                .map(|colour| format!("<color rgb=\"FF{colour}\"/>"))
                .collect::<String>()
        };
        rule.push_str(&match &self.condition {
            Condition::Compared(operator, value) => plain(
                "cellIs",
                &format!(" operator=\"{operator}\""),
                std::slice::from_ref(value),
            ),
            Condition::Between(low, high) => plain(
                "cellIs",
                " operator=\"between\"",
                &[low.clone(), high.clone()],
            ),
            Condition::Contains(text) => plain(
                "containsText",
                &format!(" operator=\"containsText\" text=\"{}\"", escape(text)),
                &[format!(
                    "NOT(ISERROR(SEARCH(\"{}\",{first})))",
                    text.replace('"', "\"\"")
                )],
            ),
            Condition::Duplicate(true) => plain("duplicateValues", "", &[]),
            Condition::Duplicate(false) => plain("uniqueValues", "", &[]),
            Condition::Blank(true) => {
                plain("containsBlanks", "", &[format!("LEN(TRIM({first}))=0")])
            }
            Condition::Blank(false) => {
                plain("notContainsBlanks", "", &[format!("LEN(TRIM({first}))>0")])
            }
            Condition::Rank(count, percent, bottom) => plain(
                "top10",
                &format!(
                    "{}{} rank=\"{count}\"",
                    if *percent { " percent=\"1\"" } else { "" },
                    if *bottom { " bottom=\"1\"" } else { "" }
                ),
                &[],
            ),
            Condition::Average(true) => plain("aboveAverage", "", &[]),
            Condition::Average(false) => plain("aboveAverage", " aboveAverage=\"0\"", &[]),
            Condition::Formula(formula) => plain("expression", "", std::slice::from_ref(formula)),
            Condition::Scale(list) => format!(
                "colorScale\" priority=\"{priority}\"><colorScale><cfvo type=\"min\"/>{}<cfvo type=\"max\"/>{}</colorScale></cfRule>",
                if list.len() == 3 {
                    "<cfvo type=\"percentile\" val=\"50\"/>"
                } else {
                    ""
                },
                colours(list)
            ),
            Condition::Bar(bar) => {
                let end = |value: &Option<String>, auto: &str| match value {
                    Some(value) => format!("<cfvo type=\"num\" val=\"{value}\"/>"),
                    None => format!("<cfvo type=\"{auto}\"/>"),
                };
                let more = if self.extension(sheet, priority).is_some() {
                    format!(
                        "<extLst><ext xmlns:x14=\"{X14}\" uri=\"{{B025F937-C7B1-47D3-B67F-A62EFF666E3E}}\"><x14:id>{}</x14:id></ext></extLst>",
                        name(sheet, priority)
                    )
                } else {
                    String::new()
                };
                format!(
                    "dataBar\" priority=\"{priority}\"><dataBar>{}{}{}</dataBar>{more}</cfRule>",
                    end(&bar.min, "min"),
                    end(&bar.max, "max"),
                    colours(std::slice::from_ref(&bar.colour))
                )
            }
            Condition::Icons(icons) => {
                let kind = if icons.numbers { "num" } else { "percent" };
                let steps: String = icons
                    .steps
                    .iter()
                    .map(|step| format!("<cfvo type=\"{kind}\" val=\"{step}\"/>"))
                    .collect();
                format!(
                    "iconSet\" priority=\"{priority}\"><iconSet iconSet=\"{}\"{}><cfvo type=\"percent\" val=\"0\"/>{steps}</iconSet></cfRule>",
                    icons.set,
                    icons.said()
                )
            }
        });
        rule.push_str("</conditionalFormatting>");
        rule
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(range: &str, condition: &str, last: &str) -> String {
        When::parse(range, condition, last)
            .expect("condition")
            .xml(1, 1, Some(0))
    }

    #[test]
    fn conditions_are_written_as_excel_reads_them() {
        assert_eq!(
            written("C2:C9", ">100", "fill=FFC7CE"),
            "<conditionalFormatting sqref=\"C2:C9\"><cfRule type=\"cellIs\" dxfId=\"0\" priority=\"1\" operator=\"greaterThan\"><formula>100</formula></cfRule></conditionalFormatting>"
        );
        assert!(written("B", "=EU", "bold").contains(
            "sqref=\"B1:B1048576\"><cfRule type=\"cellIs\" dxfId=\"0\" priority=\"1\" operator=\"equal\"><formula>&quot;EU&quot;</formula>"
        ));
        assert!(
            written("C2:C9", "10..20.5", "bold")
                .contains("operator=\"between\"><formula>10</formula><formula>20.5</formula>")
        );
        assert!(written("A2:A9", "contains:a\"<b", "bold").contains(
            "type=\"containsText\" dxfId=\"0\" priority=\"1\" operator=\"containsText\" text=\"a&quot;&lt;b\"><formula>NOT(ISERROR(SEARCH(&quot;a&quot;&quot;&lt;b&quot;,A2)))</formula>"
        ));
        assert!(
            written("A2:A9", "duplicate", "bold")
                .contains("<cfRule type=\"duplicateValues\" dxfId=\"0\" priority=\"1\"/>")
        );
        assert!(written("A2:A9", "blank", "bold").contains(
            "type=\"containsBlanks\" dxfId=\"0\" priority=\"1\"><formula>LEN(TRIM(A2))=0</formula>"
        ));
        assert!(written("A2:A9", "bottom:10%", "bold").contains(
            "type=\"top10\" dxfId=\"0\" priority=\"1\" percent=\"1\" bottom=\"1\" rank=\"10\"/>"
        ));
        assert!(
            written("A2:A9", "below-average", "bold")
                .contains("type=\"aboveAverage\" dxfId=\"0\" priority=\"1\" aboveAverage=\"0\"/>")
        );
        assert!(written("A2:E9", "formula:=AND($C2>5,IFS($D2>1,TRUE))", "bold").contains("type=\"expression\" dxfId=\"0\" priority=\"1\"><formula>AND($C2&gt;5,_xlfn.IFS($D2&gt;1,TRUE))</formula>"));
        assert!(written("A2:A9", "scale", "F8696B:FFEB84:63BE7B").contains("<cfRule type=\"colorScale\" priority=\"1\"><colorScale><cfvo type=\"min\"/><cfvo type=\"percentile\" val=\"50\"/><cfvo type=\"max\"/><color rgb=\"FFF8696B\"/><color rgb=\"FFFFEB84\"/><color rgb=\"FF63BE7B\"/></colorScale>"));
        assert!(written("A2:A9", "bar", "638EC6").contains(
            "<dataBar><cfvo type=\"min\"/><cfvo type=\"max\"/><color rgb=\"FF638EC6\"/></dataBar>"
        ));
        assert!(written("A2:A9", "bar", "638EC6,min=0,max=100").contains("<dataBar><cfvo type=\"num\" val=\"0\"/><cfvo type=\"num\" val=\"100\"/><color rgb=\"FF638EC6\"/></dataBar></cfRule>"));
        // Bars of one colour, red below 0: said twice, joined by a name.
        let bar = When::parse("A2:A9", "bar", "638EC6,solid,negative=FF0000,min=-5").expect("bar");
        assert!(bar.xml(2, 3, None).contains("</dataBar><extLst><ext xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\" uri=\"{B025F937-C7B1-47D3-B67F-A62EFF666E3E}\"><x14:id>{A6E1DE00-0002-4000-8000-000000000003}</x14:id></ext></extLst></cfRule>"));
        let more = bar.extension(2, 3).expect("extension");
        assert!(more.contains("<x14:cfRule type=\"dataBar\" id=\"{A6E1DE00-0002-4000-8000-000000000003}\"><x14:dataBar minLength=\"0\" maxLength=\"100\" gradient=\"0\" negativeBarColorSameAsPositive=\"0\"><x14:cfvo type=\"num\"><xm:f>-5</xm:f></x14:cfvo><x14:cfvo type=\"autoMax\"/><x14:negativeFillColor rgb=\"FFFF0000\"/>"), "{more}");
        assert!(more.ends_with("<xm:sqref>A2:A9</xm:sqref></x14:conditionalFormatting>"));
        assert!(
            When::parse("A2:A9", "bar", "638EC6")
                .expect("bar")
                .extension(1, 1)
                .is_none()
        );
        assert!(written("A2:A9", "icons", "4arrows:reverse").contains("<cfRule type=\"iconSet\" priority=\"1\"><iconSet iconSet=\"4Arrows\" reverse=\"1\"><cfvo type=\"percent\" val=\"0\"/><cfvo type=\"percent\" val=\"25\"/><cfvo type=\"percent\" val=\"50\"/><cfvo type=\"percent\" val=\"75\"/></iconSet></cfRule>"));
        assert!(written("A2:A9", "icons", "3Flags,at=50:180.5,numbers,only").contains("<iconSet iconSet=\"3Flags\" showValue=\"0\"><cfvo type=\"percent\" val=\"0\"/><cfvo type=\"num\" val=\"50\"/><cfvo type=\"num\" val=\"180.5\"/></iconSet>"));
        let stars = When::parse("A2:A9", "icons", "3stars,reverse").expect("stars");
        assert_eq!(stars.xml(1, 4, None), "");
        let more = stars.extension(1, 4).expect("extension");
        assert!(more.contains("<x14:cfRule type=\"iconSet\" priority=\"4\" id=\"{A6E1DE00-0001-4000-8000-000000000004}\"><x14:iconSet iconSet=\"3Stars\" reverse=\"1\"><x14:cfvo type=\"percent\"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type=\"percent\"><xm:f>33</xm:f></x14:cfvo><x14:cfvo type=\"percent\"><xm:f>66</xm:f></x14:cfvo></x14:iconSet></x14:cfRule><xm:sqref>A2:A9</xm:sqref>"), "{more}");
        for (condition, last) in [
            ("icons", "3Hearts"),
            ("icons", "3Arrows,at=50"),
            ("icons", "3Arrows,at=80:50"),
            ("icons", "3Arrows,at=50:180"),
            ("icons", "3Arrows,numbers"),
            ("bar", "638EC6,wide"),
            ("bar", "638EC6,min=low"),
            ("larger", "bold"),
            (">", "bold"),
            (">5", ""),
            (">5", "center"),
            ("top:0", "bold"),
            ("top:101%", "bold"),
            ("scale", "FFFFFF"),
            ("bar", "blue"),
            ("contains:", "bold"),
        ] {
            assert!(
                When::parse("A1:A9", condition, last).is_err(),
                "{condition}"
            );
        }
        assert!(When::parse("A1:", ">5", "bold").is_err());
    }
}
