//! Conditional formats and charts for a sheet of a workbook that exists:
//! what `csv2xlsx` writes into a new one, added to the parts the workbook
//! has (specification §5.18).

use crate::book::{self, Book};
use crate::chart::{Chart, Place, anchor, drawing};
use crate::restyle::StyleSheet;
use crate::sheet::{COLUMNS, HEAD};
use crate::when::{When, extension_of, extensions};
use crate::xml::{attribute, next_tag, prefix_of};
use crate::{Error, find, resolved, text_of, zip};

/// The most a part is read to.
const LIMIT: usize = 24 << 20;
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";

/// What follows the conditional formats in a sheet, and what the drawing.
const AFTER_RULES: [&[u8]; 21] = [
    b"dataValidations",
    b"hyperlinks",
    b"printOptions",
    b"pageMargins",
    b"pageSetup",
    b"headerFooter",
    b"rowBreaks",
    b"colBreaks",
    b"customProperties",
    b"cellWatches",
    b"ignoredErrors",
    b"smartTags",
    b"drawing",
    b"legacyDrawing",
    b"legacyDrawingHF",
    b"picture",
    b"oleObjects",
    b"controls",
    b"webPublishItems",
    b"tableParts",
    b"extLst",
];
const AFTER_DRAWING: usize = 13;

/// What is read of the sheet before it is added to.
#[derive(Default)]
struct Seen {
    /// The last row with cells, from 1, and the number of columns.
    last: usize,
    columns: usize,
    /// The greatest priority a conditional format has.
    priority: usize,
    /// Whether the sheet has a drawing, and the relationship that leads to it.
    drawing: Option<Vec<u8>>,
    /// The prefix the sheet's elements have, with its colon; mostly none.
    prefix: Vec<u8>,
    /// Where conditional formats and a drawing are put.
    rules_at: Option<usize>,
    drawing_at: Option<usize>,
    /// Where the sheet ends, where its list of extensions ends, and where
    /// in that list the conditional formats of the newer kind end.
    end: usize,
    list_end: Option<usize>,
    newer_end: Option<usize>,
}

fn number(value: Option<&[u8]>) -> Option<usize> {
    std::str::from_utf8(value?).ok()?.trim().parse().ok()
}

fn seen(part: &[u8]) -> Result<Seen, Error> {
    let mut seen = Seen::default();
    let (mut at, mut depth) = (0, 0usize);
    let (mut row, mut cell) = (0usize, 0usize);
    let mut in_list = false;
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        if matches!(part.get(tag.from + 1), Some(b'?' | b'!')) {
            continue;
        }
        if tag.closing {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                seen.rules_at.get_or_insert(tag.from);
                seen.drawing_at.get_or_insert(tag.from);
                seen.end = tag.from;
                break;
            }
            if in_list && depth == 1 {
                seen.list_end = Some(tag.from);
                in_list = false;
            } else if in_list && depth == 3 && tag.name == b"conditionalFormattings" {
                seen.newer_end.get_or_insert(tag.from);
            }
            continue;
        }
        if depth == 0 {
            let name = &part[tag.from + 1..tag.to];
            let end = name
                .iter()
                .position(|&b| b <= b' ' || b == b'>' || b == b'/');
            let name = &name[..end.unwrap_or(name.len())];
            if let Some(colon) = name.iter().position(|&b| b == b':') {
                seen.prefix = name[..=colon].to_vec();
            }
        }
        if depth == 1 {
            if let Some(which) = AFTER_RULES.iter().position(|name| *name == tag.name) {
                seen.rules_at.get_or_insert(tag.from);
                if which >= AFTER_DRAWING {
                    seen.drawing_at.get_or_insert(tag.from);
                }
            }
            if tag.name == b"extLst" {
                if tag.empty {
                    return Err(Error::new(
                        "the sheet has an empty list of extensions, which is not understood",
                    ));
                }
                in_list = true;
            }
            if tag.name == b"drawing" {
                // The prefix of the relationship is the sheet's to choose.
                // The relationship's `id` under its usual prefix, before
                // another attribute that ends like it; then under any.
                let id = attribute(tag.attributes, b"r:id")
                    .or_else(|| attribute(tag.attributes, b"id"))
                    .ok_or_else(|| {
                        Error::new(
                            "the drawing of the sheet is named in a way that is not understood",
                        )
                    })?;
                seen.drawing = Some(id.to_vec());
            }
        }
        match tag.name {
            b"row" => {
                row = number(attribute(tag.attributes, b"r")).unwrap_or(row + 1);
                cell = 0;
            }
            b"c" => {
                let letters = attribute(tag.attributes, b"r").map(|r| {
                    r.iter()
                        .take_while(|b| b.is_ascii_alphabetic())
                        .fold(0usize, |n, b| {
                            n.saturating_mul(26) + usize::from(b.to_ascii_uppercase() - b'A') + 1
                        })
                });
                cell = letters.filter(|&n| n > 0).unwrap_or(cell + 1);
                seen.columns = seen.columns.max(cell.min(COLUMNS));
                seen.last = seen.last.max(row);
            }
            b"cfRule" => {
                let priority = number(attribute(tag.attributes, b"priority")).unwrap_or(0);
                seen.priority = seen.priority.max(priority);
            }
            _ => {}
        }
        if !tag.empty {
            depth += 1;
        }
    }
    Ok(seen)
}

/// The relationships of a part: the identifier, the kind, the target.
fn relationships(part: &[u8]) -> Vec<(String, String, String)> {
    let mut all = Vec::new();
    let mut at = 0;
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        if tag.name == b"Relationship" && !tag.closing {
            let text = |name: &[u8]| text_of(attribute(tag.attributes, name).unwrap_or_default());
            all.push((text(b"Id"), text(b"Type"), text(b"Target")));
        }
    }
    all
}

/// An identifier none of `had` has, and the next ones after it.
fn free(had: &[(String, String, String)]) -> usize {
    had.iter()
        .filter_map(|(id, _, _)| id.strip_prefix("rId")?.parse::<usize>().ok())
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

/// `part` with `added` before the tag that closes its root.
fn appended(part: &[u8], added: &str, name: &str) -> Result<Vec<u8>, Error> {
    let at = part
        .windows(2)
        .rposition(|w| w == b"</")
        .ok_or_else(|| Error::new(format!("{name} cannot be added to")))?;
    let mut out = Vec::with_capacity(part.len() + added.len());
    out.extend_from_slice(&part[..at]);
    out.extend_from_slice(added.as_bytes());
    out.extend_from_slice(&part[at..]);
    Ok(out)
}

/// A part of the package (relationships, or the content types) with the
/// elements `added` before the tag that closes its root, each under the
/// prefix the part writes its own with: without it, beside `<p:Override>`,
/// an element is of no namespace and the package is not read.
pub fn packaged(part: &[u8], added: &str, name: &str) -> Result<Vec<u8>, Error> {
    // The tag that closes the root: the last that closes anything, which
    // a comment after it is not.
    let (mut at, mut root) = (0, None);
    while let Some(tag) = next_tag(part, at) {
        at = tag.to;
        if tag.closing && !matches!(tag.name.first(), None | Some(b'?' | b'!')) {
            root = Some((tag.from, prefix_of(part, &tag)));
        }
    }
    let (from, prefix) = root.ok_or_else(|| Error::new(format!("{name} cannot be added to")))?;
    let prefix = String::from_utf8_lossy(prefix);
    let added = added.replace('<', &format!("<{prefix}"));
    let mut out = Vec::with_capacity(part.len() + added.len());
    out.extend_from_slice(&part[..from]);
    out.extend_from_slice(added.as_bytes());
    out.extend_from_slice(&part[from..]);
    Ok(out)
}

/// A part of relationships that holds `added`.
fn fresh(added: &str) -> Vec<u8> {
    format!("{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\">{added}</Relationships>")
        .into_bytes()
}

/// The first of `pattern` with a number in place of `{}` that no member has.
fn unused(members: &[zip::Member], pattern: &str, from: usize) -> (usize, String) {
    let mut n = from;
    loop {
        let name = pattern.replace("{}", &n.to_string());
        if find(members, &name).is_none() {
            return (n, name);
        }
        n += 1;
    }
}

/// The workbook `data` with conditional formats and charts added to the
/// sheet `wanted` (a name or a number from 1; the first without it), and
/// the name of that sheet. `header` says that the first row holds the names
/// of the series. Every other part is as it was.
pub fn adorn(
    data: &[u8],
    wanted: Option<&str>,
    header: bool,
    whens: &[When],
    charts: &[Chart],
) -> Result<(Vec<u8>, String), Error> {
    if whens.len() > 64 || charts.len() > 16 {
        return Err(Error::new("more than 64 --when or 16 --chart"));
    }
    let members = zip::members(data)?;
    let not = || Error::new("not a spreadsheet in the .xlsx format");
    let workbook = Book::read(&members)?.ok_or_else(not)?;
    let index = workbook.pick(wanted).ok_or_else(|| {
        Error::new(format!(
            "there is no sheet \"{}\"; see xlsx2csv --sheets",
            wanted.unwrap_or_default()
        ))
    })?;
    let (shown, path) = &workbook.sheets[index];
    let sheet = find(&members, path).ok_or_else(not)?.bytes(LIMIT)?;
    let seen = seen(&sheet)?;
    let (Some(rules_at), Some(drawing_at), true) = (seen.rules_at, seen.drawing_at, seen.end > 0)
    else {
        return Err(Error::new(format!(
            "the sheet \"{shown}\" is not understood; nothing was written"
        )));
    };
    // The parts that are written anew, and the new ones.
    let mut changed: Vec<(String, Vec<u8>)> = Vec::new();
    let mut new: Vec<(String, Vec<u8>)> = Vec::new();

    // The conditional formats, after those the sheet has: theirs are asked
    // first. Their looks go into the styles.
    let (mut rules, mut newer) = (String::new(), String::new());
    if !whens.is_empty() {
        // The rules are written without a prefix, and would be of no
        // namespace in such a sheet.
        if !seen.prefix.is_empty() {
            return Err(Error::new(format!(
                "the elements of the sheet \"{shown}\" have a prefix, which --when cannot add to; nothing was written"
            )));
        }
        let dates = book::date_styles(&members)?;
        let mut styles = find(&members, "xl/styles.xml")
            .map(|member| member.bytes(LIMIT))
            .transpose()?
            .and_then(|styles| StyleSheet::read(styles, dates))
            .ok_or_else(|| Error::new("the workbook has no styles that --when could add to"))?;
        for (n, when) in whens.iter().enumerate() {
            let look = when.look.as_ref().map(|look| styles.dxf(look));
            let priority = seen.priority + n + 1;
            rules.push_str(&when.xml(index + 1, priority, look));
            newer.push_str(&when.extension(index + 1, priority).unwrap_or_default());
        }
        if let Some(styles) = styles.finish() {
            changed.push(("xl/styles.xml".to_string(), styles));
        }
    }

    // The charts: a part each; the drawing of the sheet, which it has or
    // gets, places them; the sheet leads to the drawing, the drawing to
    // the charts.
    let mut link = String::new();
    if !charts.is_empty() {
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
        let own = format!("{folder}/_rels/{file}.rels");
        let own_part = find(&members, &own)
            .map(|member| member.bytes(LIMIT))
            .transpose()?;
        let had = own_part.as_deref().map(relationships).unwrap_or_default();
        let mut types = String::new();
        let place = match &seen.drawing {
            Some(id) => {
                let id = text_of(id);
                let (_, _, target) = had.iter().find(|(had, _, _)| *had == id).ok_or_else(|| {
                    Error::new(format!(
                        "the sheet \"{shown}\" names a drawing that is not there; nothing was written"
                    ))
                })?;
                resolved(path, target)
            }
            None => {
                let (_, place) = unused(&members, "xl/drawings/drawing{}.xml", 1);
                let id = format!("rId{}", free(&had));
                let prefix = String::from_utf8_lossy(&seen.prefix);
                // Not the sheet's own prefix for the relationship's.
                let r = if prefix == "r:" { "rel" } else { "r" };
                link = format!("<{prefix}drawing xmlns:{r}=\"{RELATIONSHIPS}\" {r}:id=\"{id}\"/>");
                let target = format!("/{place}");
                let added = format!(
                    "<Relationship Id=\"{id}\" Type=\"{RELATIONSHIPS}/drawing\" Target=\"{target}\"/>"
                );
                match &own_part {
                    Some(part) => changed.push((own.clone(), packaged(part, &added, &own)?)),
                    None => new.push((own.clone(), fresh(&added))),
                }
                types.push_str(&format!("<Override PartName=\"/{place}\" ContentType=\"application/vnd.openxmlformats-officedocument.drawing+xml\"/>"));
                place
            }
        };
        let (folder, file) = place.rsplit_once('/').unwrap_or(("", &place));
        let links = format!("{folder}/_rels/{file}.rels");
        let links_part = find(&members, &links)
            .map(|member| member.bytes(LIMIT))
            .transpose()?;
        let old = match seen.drawing {
            Some(_) => Some(
                find(&members, &place)
                    .ok_or_else(|| {
                        Error::new(format!(
                            "the sheet \"{shown}\" names a drawing that is not there; nothing was written"
                        ))
                    })?
                    .bytes(LIMIT)?,
            ),
            None => None,
        };
        let had = match (&old, &links_part) {
            (Some(_), Some(part)) => relationships(part),
            _ => Vec::new(),
        };
        // What lies on the sheet is numbered.
        let mut id = 1;
        if let Some(old) = &old {
            let mut at = 0;
            while let Some(tag) = next_tag(old, at) {
                at = tag.to;
                if tag.name == b"cNvPr" {
                    id = id.max(number(attribute(tag.attributes, b"id")).unwrap_or(0));
                }
            }
        }
        let (mut anchors, mut added) = (String::new(), String::new());
        let mut places: Vec<Place> = Vec::new();
        let (mut next, mut unplaced, mut number) = (free(&had), 0, 1);
        for chart in charts {
            let (n, name) = unused(&members, "xl/charts/chart{}.xml", number);
            number = n + 1;
            let part = chart.xml(shown, header, seen.last)?;
            new.push((name.clone(), part.into_bytes()));
            let (at, asked) = chart.place(unplaced, seen.columns);
            unplaced += usize::from(!asked);
            id += 1;
            let relationship = format!("rId{next}");
            next += 1;
            places.push((at, chart.size()));
            anchors.push_str(&anchor((at, chart.size()), id, &relationship, true));
            added.push_str(&format!(
                "<Relationship Id=\"{relationship}\" Type=\"{RELATIONSHIPS}/chart\" Target=\"/{name}\"/>"
            ));
            types.push_str(&format!("<Override PartName=\"/{name}\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/>"));
        }
        // A new drawing is written as `csv2xlsx` writes one: its charts
        // are the relationships `rId1` and on, as they were numbered here.
        let (drawn, led) = match (&old, &links_part) {
            (Some(old), Some(part)) => (
                appended(old, &anchors, &place)?,
                packaged(part, &added, &links)?,
            ),
            (Some(old), None) => (appended(old, &anchors, &place)?, fresh(&added)),
            (None, _) => (drawing(&places).into_bytes(), fresh(&added)),
        };
        for (name, part) in [(place, drawn), (links, led)] {
            if find(&members, &name).is_some() {
                changed.push((name, part));
            } else {
                new.push((name, part));
            }
        }
        let name = "[Content_Types].xml";
        let part = find(&members, name).ok_or_else(not)?.bytes(LIMIT)?;
        changed.push((name.to_string(), packaged(&part, &types, name)?));
    }

    let mut out = Vec::with_capacity(sheet.len() + rules.len() + link.len());
    out.extend_from_slice(&sheet[..rules_at]);
    out.extend_from_slice(rules.as_bytes());
    out.extend_from_slice(&sheet[rules_at..drawing_at.max(rules_at)]);
    out.extend_from_slice(link.as_bytes());
    // The parts of the newer kind go where the sheet keeps such, in the
    // list at its end, which is made if it has none.
    let drawing_at = drawing_at.max(rules_at);
    let (newer_at, newer) = match (newer.is_empty(), seen.newer_end, seen.list_end) {
        (true, _, _) => (seen.end, String::new()),
        (_, Some(at), _) => (at, newer),
        (_, None, Some(at)) => (at, extension_of(&newer)),
        (_, None, None) => (seen.end, extensions(&newer)),
    };
    let newer_at = newer_at.max(drawing_at);
    out.extend_from_slice(&sheet[drawing_at..newer_at]);
    out.extend_from_slice(newer.as_bytes());
    out.extend_from_slice(&sheet[newer_at..]);
    changed.push((path.clone(), out));

    let mut archive = zip::Writer::default();
    for member in &members {
        let name = String::from_utf8_lossy(member.name);
        match changed.iter().find(|(changed, _)| *changed == name) {
            Some((_, part)) => archive.put(member, part)?,
            None => archive.copy(member)?,
        }
    }
    for (name, part) in &new {
        archive.add(name, part)?;
    }
    Ok((archive.finish()?, shown.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::MAIN;

    const TYPES: &str =
        "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"></Types>";

    /// A workbook of one sheet, with the parts `more` beside it.
    fn workbook(sheet: &str, more: &[(&str, &str)]) -> Vec<u8> {
        let book = format!(
            "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\"><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
        );
        let links = fresh("<Relationship Id=\"rId1\" Target=\"worksheets/sheet1.xml\"/>");
        let mut archive = zip::Writer::default();
        let parts = [
            ("[Content_Types].xml", TYPES.as_bytes()),
            ("xl/workbook.xml", book.as_bytes()),
            ("xl/_rels/workbook.xml.rels", &links[..]),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ];
        for (name, part) in parts {
            archive.add(name, part).expect("added");
        }
        for (name, part) in more {
            archive.add(name, part.as_bytes()).expect("added");
        }
        archive.finish().expect("archive")
    }

    fn part(data: &[u8], name: &str) -> String {
        let members = zip::members(data).expect("members");
        let part = find(&members, name)
            .expect(name)
            .bytes(LIMIT)
            .expect("part");
        String::from_utf8(part).expect("text")
    }

    const CELLS: &str =
        "sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\"><v>2</v></c></row></sheetData>";

    #[test]
    fn what_is_added_to_a_part_of_the_package_has_its_prefix() {
        let added = "<Override PartName=\"/a\" ContentType=\"b\"/><Override PartName=\"/c\" ContentType=\"d\"/>";
        let plain = b"<Types xmlns=\"t\"><Default Extension=\"xml\"/></Types>";
        let text = |part: Vec<u8>| String::from_utf8(part).expect("text");
        assert_eq!(
            text(packaged(plain, added, "types").expect("added")),
            format!("<Types xmlns=\"t\"><Default Extension=\"xml\"/>{added}</Types>")
        );
        let prefixed = b"<p:Types xmlns:p=\"t\"><p:Default Extension=\"xml\"/></p:Types >\n";
        assert_eq!(
            text(packaged(prefixed, added, "types").expect("added")),
            "<p:Types xmlns:p=\"t\"><p:Default Extension=\"xml\"/><p:Override PartName=\"/a\" ContentType=\"b\"/><p:Override PartName=\"/c\" ContentType=\"d\"/></p:Types >\n"
        );
        assert!(packaged(b"no element", added, "types").is_err());
        // A tag that closes nothing is no root.
        assert!(packaged(b"<Types xmlns=\"t\"></>", added, "types").is_err());
        // A comment after the root, whatever it holds, is not the root.
        let trailed = b"<Types xmlns=\"t\"></Types><!-- by </x:tool> -->";
        assert_eq!(
            text(packaged(trailed, added, "types").expect("added")),
            format!("<Types xmlns=\"t\">{added}</Types><!-- by </x:tool> -->")
        );
    }

    #[test]
    fn a_drawing_is_found_by_a_relationship_of_any_prefix() {
        let sheet = format!(
            "<worksheet xmlns=\"{MAIN}\" xmlns:rel=\"{RELATIONSHIPS}\"><{CELLS}<drawing rel:id=\"rId7\"/></worksheet>"
        );
        let more = [
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                "<Relationships><Relationship Id=\"rId7\" Target=\"../drawings/drawing4.xml\"/></Relationships>",
            ),
            ("xl/drawings/drawing4.xml", "<xdr:wsDr></xdr:wsDr>"),
        ];
        let charts = [Chart::parse("line;y=B").expect("chart")];
        let (written, _) =
            adorn(&workbook(&sheet, &more), None, false, &[], &charts).expect("adorned");
        assert_eq!(part(&written, "xl/worksheets/sheet1.xml"), sheet);
        let drawing = part(&written, "xl/drawings/drawing4.xml");
        assert!(
            drawing.contains("<c:chart") && drawing.ends_with("</xdr:wsDr>"),
            "{drawing}"
        );
    }

    #[test]
    fn a_new_drawing_has_the_prefix_of_the_sheet() {
        let sheet = format!(
            "<s:worksheet xmlns:s=\"{MAIN}\"><s:sheetData><s:row r=\"1\"><s:c r=\"A1\"><s:v>1</s:v></s:c><s:c r=\"B1\"><s:v>2</s:v></s:c></s:row></s:sheetData></s:worksheet>"
        );
        let data = workbook(&sheet, &[]);
        let charts = [Chart::parse("line;y=B").expect("chart")];
        let (written, _) = adorn(&data, None, false, &[], &charts).expect("adorned");
        let wanted = |p: &str| {
            format!(
                "</{p}sheetData><{p}drawing xmlns:r=\"{RELATIONSHIPS}\" r:id=\"rId1\"/></{p}worksheet>"
            )
        };
        let sheet = part(&written, "xl/worksheets/sheet1.xml");
        assert!(sheet.ends_with(&wanted("s:")), "{sheet}");
        // A sheet without a prefix gets what it got.
        let plain = format!("<worksheet xmlns=\"{MAIN}\"><{CELLS}</worksheet>");
        let (written, _) =
            adorn(&workbook(&plain, &[]), None, false, &[], &charts).expect("adorned");
        let sheet = part(&written, "xl/worksheets/sheet1.xml");
        assert!(sheet.ends_with(&wanted("")), "{sheet}");
        // A rule would be written without the prefix.
        let whens = [When::parse("A1:B1", ">1", "fill=FFFF00").expect("rule")];
        let refused = adorn(&data, None, false, &whens, &[]);
        assert!(refused.is_err_and(|e| e.message().contains("have a prefix")));
    }
}
