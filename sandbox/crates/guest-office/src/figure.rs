//! The pictures and charts of a document or a presentation that is
//! written from Markdown: `md2docx` and `md2pptx` read them alike
//! (contract 04).

use std::path::PathBuf;

use crate::chart::Chart;
use crate::look::Looks;
use crate::sheet::{Extras, HEAD, MAIN, Options, Records, Styles, sheet};
use crate::{Error, picture, zip};

/// The most pictures and charts in a file, and the most bytes of a
/// picture and of all of them: a sandbox holds 14 MiB.
pub const PICTURES: usize = 64;
/// The most bytes of one picture.
pub const PICTURE: usize = 4 << 20;
/// The most bytes of all pictures of a file.
pub const ALL_PICTURES: usize = 10 << 20;
/// The most charts in a file.
pub const CHARTS: usize = 32;
/// The most lines of figures in a chart.
pub const CHART_ROWS: usize = 2_000;
/// A centimetre in the lengths of a drawing.
pub const CM: f64 = 360_000.0;

/// What a file holds of pictures and charts.
#[derive(Default)]
pub struct Media {
    /// The folder paths of pictures are seen from.
    pub folder: PathBuf,
    /// The pictures: the file each was read from, its name in the
    /// archive, and its bytes.
    pub pictures: Vec<(String, String, Vec<u8>)>,
    /// The parts of the charts.
    pub charts: Vec<String>,
    /// The workbook of each chart's values, which its part leads to by
    /// `rId1`, so that its data can be edited (contract 04, step R3).
    pub books: Vec<Vec<u8>>,
}

/// The relationships of a chart's part: to its workbook, `n` from 1, in the
/// folder `embeddings` beside the folder of the charts.
pub fn chart_links(n: usize) -> String {
    format!(
        "{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" Type=\"{RELATIONSHIPS}/package\" Target=\"../embeddings/{}\"/></Relationships>",
        book_name(n)
    )
}

/// The name of the workbook of the chart `n`, from 1.
pub fn book_name(n: usize) -> String {
    format!("Microsoft_Excel_Worksheet{n}.xlsx")
}

/// The content type of a workbook inside a document.
pub const BOOK_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";

/// A workbook of one sheet, `Sheet1`, of the figures `csv` as `csv2xlsx`
/// writes them; its first row bold if `header`.
pub fn workbook(csv: &[u8], header: bool) -> Result<Vec<u8>, Error> {
    let options = Options {
        header,
        formulas: false,
        all_text: false,
        delimiter: b',',
        styles: Styles {
            date: Some(1),
            date_time: Some(2),
            bold: Some(3),
        },
    };
    let mut looks = Looks::default();
    let mut archive = zip::Writer::default();
    archive.begin("xl/worksheets/sheet1.xml")?;
    let extras = Extras {
        pick: Some(&mut |row, column, kind| looks.pick(row, column, kind)),
        ..Extras::default()
    };
    sheet(csv, options, &mut archive, extras)?;
    archive.end()?;
    archive.add(
        "xl/workbook.xml",
        format!("{HEAD}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>").as_bytes(),
    )?;
    archive.add(
        "xl/_rels/workbook.xml.rels",
        format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" Type=\"{RELATIONSHIPS}/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"rId2\" Type=\"{RELATIONSHIPS}/styles\" Target=\"styles.xml\"/></Relationships>").as_bytes(),
    )?;
    archive.add("xl/styles.xml", looks.styles_xml().as_bytes())?;
    archive.add(
        "_rels/.rels",
        format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" Type=\"{RELATIONSHIPS}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>").as_bytes(),
    )?;
    archive.add(
        "[Content_Types].xml",
        format!("{HEAD}<Types xmlns=\"{PACKAGE}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>").as_bytes(),
    )?;
    archive.finish()
}

/// What a chart block says beside the chart itself.
pub struct Said {
    /// `size=14x8`, in the lengths of a drawing.
    pub size: Option<(f64, f64)>,
    /// `caption=`.
    pub caption: String,
}

/// A length as a document writes it: `12cm`, `120mm`, `4.5in`.
pub fn length(text: &str) -> Option<f64> {
    let (number, unit) = [("cm", CM), ("mm", CM / 10.0), ("in", 914_400.0)]
        .iter()
        .find_map(|(word, unit)| Some((text.trim().strip_suffix(word)?, *unit)))?;
    let number: f64 = number.trim().parse().ok()?;
    (number.is_finite() && number > 0.0).then_some(number * unit)
}

/// A line that is a picture, `![caption](file){width=12cm}`: the caption,
/// the file, and what stands in the braces.
pub fn line(line: &str) -> Option<(&str, &str, &str)> {
    let rest = line.strip_prefix("![")?;
    let (caption, rest) = rest.split_once("](")?;
    let (file, rest) = rest.split_once(')')?;
    let rest = rest.trim();
    let said = match rest.strip_prefix('{') {
        Some(said) => said.strip_suffix('}')?,
        None if rest.is_empty() => "",
        None => return None,
    };
    (!file.trim().is_empty()).then_some((caption.trim(), file.trim(), said.trim()))
}

/// The width that `said`, what stood in braces after the picture `file`,
/// asks for; none if nothing stood there.
pub fn width(said: &str, file: &str) -> Result<Option<f64>, Error> {
    if said.is_empty() {
        return Ok(None);
    }
    said.split_once('=')
        .filter(|(key, _)| key.trim() == "width")
        .and_then(|(_, value)| length(value))
        .map(Some)
        .ok_or_else(|| {
            Error::new(format!(
                "{{{said}}} after the picture {file} is not understood; it is {{width=12cm}}, in cm, mm or in"
            ))
        })
}

impl Media {
    /// Reads the picture `file`, unless it was read before: its place
    /// among the pictures, from 0, and its width and height in pixels.
    pub fn picture(&mut self, file: &str) -> Result<(usize, u32, u32), Error> {
        let known = self.pictures.iter().position(|(from, _, _)| from == file);
        let at = match known {
            Some(at) => at,
            None => {
                let path = self.folder.join(file);
                let size = std::fs::metadata(&path)
                    .map_err(|e| Error::new(format!("{file}: {e}")))?
                    .len();
                let held: usize = self.pictures.iter().map(|(_, _, data)| data.len()).sum();
                if size > PICTURE as u64 || held as u64 + size > ALL_PICTURES as u64 {
                    return Err(Error::new(format!(
                        "{file}: a picture may have {} MiB and all pictures of a document {} MiB",
                        PICTURE >> 20,
                        ALL_PICTURES >> 20
                    )));
                }
                if self.pictures.len() == PICTURES {
                    return Err(Error::new(format!("more than {PICTURES} pictures")));
                }
                let data = std::fs::read(&path).map_err(|e| Error::new(format!("{file}: {e}")))?;
                let kind = picture::read(&data)
                    .ok_or_else(|| {
                        Error::new(format!(
                            "{file} is not a PNG or a JPEG whose size can be read; a picture of another kind is converted in a Container"
                        ))
                    })?
                    .kind;
                let name = format!("image{}.{kind}", self.pictures.len() + 1);
                self.pictures.push((file.to_string(), name, data));
                self.pictures.len() - 1
            }
        };
        let read = picture::read(&self.pictures[at].2)
            .ok_or_else(|| Error::new(format!("{file} is not a picture")))?;
        Ok((at, read.width.max(1), read.height.max(1)))
    }

    /// Adds the chart that the words `spec` describe, of the figures
    /// `csv`, as the last of the charts.
    pub fn chart(&mut self, spec: &str, csv: &str) -> Result<Said, Error> {
        if self.charts.len() == CHARTS {
            return Err(Error::new(format!("more than {CHARTS} charts")));
        }
        // What is said of a chart in a document only; the rest is what
        // `csv2xlsx --chart` reads.
        let (mut size, mut caption, mut header) = (None, "", true);
        let mut rest: Vec<&str> = Vec::new();
        for part in spec.split(';') {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            match key.trim() {
                "size" => {
                    let read = value.split_once('x').and_then(|(wide, high)| {
                        Some((
                            wide.trim().parse::<f64>().ok()?,
                            high.trim().parse::<f64>().ok()?,
                        ))
                    });
                    size = Some(
                        read.filter(|(wide, high)| {
                            (2.0..=60.0).contains(wide) && (2.0..=60.0).contains(high)
                        })
                        .map(|(wide, high)| (wide * CM, high * CM))
                        .ok_or_else(|| {
                            Error::new(format!(
                                "size={} is not a width and a height in centimetres, as size=14x8 is",
                                value.trim()
                            ))
                        })?,
                    );
                }
                "caption" => caption = value.trim(),
                "noheader" if value.is_empty() => header = false,
                "at" | "rows" => {
                    return Err(Error::new(format!(
                        "{}= is said of a chart on a sheet; in a document it shows all its lines and stands where it is written",
                        key.trim()
                    )));
                }
                _ => rest.push(part),
            }
        }
        let chart = Chart::parse(&rest.join(";"))?;
        let mut table: Vec<Vec<String>> = Vec::new();
        let mut records = Records {
            data: csv.as_bytes(),
            at: 0,
            delimiter: b',',
        };
        let (mut text, mut fields) = (Vec::new(), Vec::new());
        while records.next(&mut text, &mut fields) {
            if table.len() > CHART_ROWS {
                return Err(Error::new(format!(
                    "a chart of more than {CHART_ROWS} lines"
                )));
            }
            table.push(
                fields
                    .iter()
                    .map(|&(from, to)| String::from_utf8_lossy(&text[from..to]).into_owned())
                    .collect(),
            );
        }
        while table
            .last()
            .is_some_and(|row| row.iter().all(String::is_empty))
        {
            table.pop();
        }
        let columns = table.first().map_or(0, Vec::len);
        if table.len() < 1 + usize::from(header) {
            return Err(Error::new(
                "a chart needs its figures under its first line, as lines of CSV",
            ));
        }
        if let Some(col) = chart.columns().find(|&col| col >= columns) {
            return Err(Error::new(format!(
                "the chart names column {} and its figures have {columns} columns",
                col + 1
            )));
        }
        let book = workbook(csv.as_bytes(), header)?;
        self.charts
            .push(chart.with_values("Sheet1", header, &table)?);
        self.books.push(book);
        Ok(Said {
            size,
            caption: caption.to_string(),
        })
    }
}
