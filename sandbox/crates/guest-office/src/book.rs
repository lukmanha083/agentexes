//! What a workbook (`.xlsx`) says of itself: its sheets and where they
//! are in the archive, and which cell styles are dates.

use crate::look::is_date_format;
use crate::xml::{Handler, attribute, attributes, next_tag, prefix_of};
use crate::{Error, find, resolved, scan, text_of, zip};

/// The sheets of the workbook, in its order: name and relationship id; and
/// whether its dates count from 1904.
#[derive(Default)]
struct Workbook {
    sheets: Vec<(String, String)>,
    from_1904: bool,
}

impl Handler for Workbook {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        if name == b"sheet" {
            let sheet = text_of(attribute(attributes, b"name").unwrap_or_default());
            let id = text_of(attribute(attributes, b"id").unwrap_or_default());
            self.sheets.push((sheet, id));
        } else if name == b"workbookPr" {
            self.from_1904 = matches!(attribute(attributes, b"date1904"), Some(b"1" | b"true"));
        }
        Ok(())
    }
    fn close(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }
    fn text(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }
}

/// Relationship ids to the files they name.
#[derive(Default)]
struct Relationships(Vec<(String, String)>);

impl Handler for Relationships {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        if name == b"Relationship" {
            let id = text_of(attribute(attributes, b"Id").unwrap_or_default());
            let target = text_of(attribute(attributes, b"Target").unwrap_or_default());
            self.0.push((id, target));
        }
        Ok(())
    }
    fn close(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }
    fn text(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }
}

/// Which cell styles show a number as a date or a time.
#[derive(Default)]
struct Styles {
    custom: Vec<(u32, bool)>,
    in_cell_formats: bool,
    /// For each style a cell may name (`s="3"`), whether it is a date.
    dates: Vec<bool>,
}

impl Handler for Styles {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        let number = |key: &[u8]| -> Option<u32> {
            std::str::from_utf8(attribute(attributes, key)?)
                .ok()?
                .parse()
                .ok()
        };
        match name {
            b"numFmt" => {
                if let Some(id) = number(b"numFmtId") {
                    let code = text_of(attribute(attributes, b"formatCode").unwrap_or_default());
                    self.custom.push((id, is_date_format(&code)));
                }
            }
            b"cellXfs" => self.in_cell_formats = true,
            b"xf" if self.in_cell_formats => {
                let id = number(b"numFmtId").unwrap_or(0);
                let built_in = matches!(id, 14..=22 | 27..=36 | 45..=47 | 50..=58);
                let custom = self.custom.iter().any(|&(c, date)| c == id && date);
                self.dates.push(built_in || custom);
            }
            _ => {}
        }
        Ok(())
    }
    fn close(&mut self, name: &[u8]) -> Result<(), Error> {
        if name == b"cellXfs" {
            self.in_cell_formats = false;
        }
        Ok(())
    }
    fn text(&mut self, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }
}

/// A workbook's sheets.
pub struct Book {
    /// The sheets in the workbook's order: the name, and the member of the
    /// archive that holds the sheet.
    pub sheets: Vec<(String, String)>,
    /// Whether the workbook's dates count from 1904.
    pub from_1904: bool,
}

impl Book {
    /// Reads the workbook among `members`; `None` if there is none.
    pub fn read(members: &[zip::Member]) -> Result<Option<Book>, Error> {
        let Some(member) = find(members, "xl/workbook.xml") else {
            return Ok(None);
        };
        let mut workbook = Workbook::default();
        scan(member, &mut workbook)?;
        let mut relationships = Relationships::default();
        if let Some(member) = find(members, "xl/_rels/workbook.xml.rels") {
            scan(member, &mut relationships)?;
        }
        let sheets = workbook
            .sheets
            .into_iter()
            .enumerate()
            .map(|(index, (name, id))| {
                let target = relationships
                    .0
                    .iter()
                    .find(|(rid, _)| *rid == id)
                    .map(|(_, target)| resolved("xl/workbook.xml", target))
                    .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", index + 1));
                (name, target)
            })
            .collect();
        Ok(Some(Book {
            sheets,
            from_1904: workbook.from_1904,
        }))
    }

    /// The place of the sheet `wanted`, a name or a number from 1; of the
    /// first sheet if none is asked for.
    pub fn pick(&self, wanted: Option<&str>) -> Option<usize> {
        match wanted {
            None => (!self.sheets.is_empty()).then_some(0),
            Some(w) => self
                .sheets
                .iter()
                .position(|(name, _)| name == w)
                .or_else(|| w.parse::<usize>().ok()?.checked_sub(1))
                .filter(|&i| i < self.sheets.len()),
        }
    }
}

/// For each style a cell may name (`s="3"`), whether it shows a number as
/// a date or a time.
pub fn date_styles(members: &[zip::Member]) -> Result<Vec<bool>, Error> {
    let mut styles = Styles::default();
    if let Some(member) = find(members, "xl/styles.xml") {
        scan(member, &mut styles)?;
    }
    Ok(styles.dates)
}

/// The workbook's part with the order to compute every formula when the
/// file is opened: said in the workbook's own `calcPr`, which is made if
/// there is none, where the format wants it and under the prefix of the
/// workbook's root, which is declared for all that is in it.
pub fn computed_on_load(mut part: Vec<u8>) -> Vec<u8> {
    // What may follow `calcPr` in a workbook, in the order of the format.
    const AFTER: [&[u8]; 9] = [
        b"oleSize",
        b"customWorkbookViews",
        b"pivotCaches",
        b"smartTagPr",
        b"smartTagTypes",
        b"webPublishing",
        b"fileRecoveryPr",
        b"webPublishObjects",
        b"extLst",
    ];
    let (mut at, mut depth) = (0, 0usize);
    // Where a new one goes, and the prefix of the root.
    let (mut place, mut prefix) = (None, Vec::new());
    while let Some(tag) = next_tag(&part, at) {
        at = tag.to;
        if matches!(tag.name.first(), Some(b'?' | b'!')) {
            continue;
        }
        if tag.closing {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                // The end of the workbook.
                place = Some(tag.from);
                break;
            }
            continue;
        }
        if depth == 0 {
            prefix = prefix_of(&part, &tag).to_vec();
        }
        let of_workbook = depth == 1;
        depth += usize::from(!tag.empty);
        if !of_workbook {
            continue;
        }
        // The workbook's own children only: the extensions of a view are
        // not the workbook's, and a `calcPr` in an extension is another
        // program's.
        if AFTER.contains(&tag.name) {
            place = Some(tag.from);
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
                // The value is a piece of the tag, after its name.
                let from = tag.to - tag.attributes.len() - usize::from(tag.empty) - 1
                    + (value.as_ptr() as usize).saturating_sub(tag.attributes.as_ptr() as usize);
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
    let Some(at) = place else {
        return part;
    };
    let mut order = b"<".to_vec();
    order.extend_from_slice(&prefix);
    order.extend_from_slice(b"calcPr fullCalcOnLoad=\"1\"/>");
    part.splice(at..at, order);
    part
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_is_seen_from_the_workbook() {
        let mut archive = zip::Writer::default();
        let sheets = r#"<workbook><sheets><sheet name="a" r:id="r1"/><sheet name="b" r:id="r2"/><sheet name="c" r:id="r3"/><sheet name="d" r:id="r4"/><sheet name="e" r:id="r9"/></sheets></workbook>"#;
        let targets = r#"<Relationships><Relationship Id="r1" Target="worksheets/sheet1.xml"/><Relationship Id="r2" Target="./worksheets/sheet2.xml"/><Relationship Id="r3" Target="/xl/worksheets/sheet3.xml"/><Relationship Id="r4" Target="../other/sheet4.xml"/></Relationships>"#;
        archive
            .add("xl/workbook.xml", sheets.as_bytes())
            .expect("added");
        archive
            .add("xl/_rels/workbook.xml.rels", targets.as_bytes())
            .expect("added");
        let data = archive.finish().expect("archive");
        let members = zip::members(&data).expect("members");
        let book = Book::read(&members).expect("read").expect("workbook");
        let places: Vec<&str> = book.sheets.iter().map(|(_, place)| &place[..]).collect();
        assert_eq!(
            places,
            [
                "xl/worksheets/sheet1.xml",
                "xl/worksheets/sheet2.xml",
                "xl/worksheets/sheet3.xml",
                "other/sheet4.xml",
                "xl/worksheets/sheet5.xml",
            ]
        );
    }
}
