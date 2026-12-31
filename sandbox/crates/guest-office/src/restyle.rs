//! The styles of a workbook that exists (`xl/styles.xml`), and styles added
//! to them: one that is an old one with some properties changed.

use std::collections::BTreeMap;

use crate::look::{Look, Range, is_date_format};
use crate::xml::{Element, attribute, attributes, element_at, next_tag};

/// The first element named `name` in `xml`.
fn element(xml: &[u8], name: &[u8]) -> Option<Element> {
    let mut at = 0;
    loop {
        let tag = next_tag(xml, at)?;
        if tag.name == name && !tag.closing {
            return element_at(xml, tag.from);
        }
        at = tag.to;
    }
}

/// The children of the first element `name` of `xml`, each with its name.
fn children<'a>(xml: &'a [u8], name: &[u8]) -> Vec<(&'a [u8], &'a [u8])> {
    let found = element(xml, name).map(|e| e.children).unwrap_or_default();
    found
        .into_iter()
        .filter_map(|(from, to)| Some((next_tag(xml, from)?.name, xml.get(from..to)?)))
        .collect()
}

/// One of the lists of the styles: where it is, what it had, what is added.
#[derive(Default)]
struct List {
    name: &'static str,
    place: Option<(usize, usize)>,
    /// The opening tag without its end, as `<fonts count="3"`.
    open: Vec<u8>,
    items: Vec<Vec<u8>>,
    had: usize,
}

impl List {
    fn read(xml: &[u8], name: &'static str) -> List {
        let Some(found) = element(xml, name.as_bytes()) else {
            return List {
                name,
                ..List::default()
            };
        };
        let tag = &xml[found.open.0..found.open.1];
        let cut = if tag.ends_with(b"/>") { 2 } else { 1 };
        let items: Vec<Vec<u8>> = found
            .children
            .iter()
            .map(|&(from, to)| xml[from..to].to_vec())
            .collect();
        List {
            name,
            place: Some((found.open.0, found.close.1)),
            open: tag[..tag.len() - cut].to_vec(),
            had: items.len(),
            items,
        }
    }

    /// The place of `item` in the list, which gets it if it is not there.
    fn intern(&mut self, item: Vec<u8>) -> usize {
        match self.items.iter().position(|i| *i == item) {
            Some(at) => at,
            None => {
                self.items.push(item);
                self.items.len() - 1
            }
        }
    }

    /// The list as it is now.
    fn written(&self) -> Vec<u8> {
        // The tag says how many there are.
        let mut out = Vec::new();
        let open = String::from_utf8_lossy(&self.open).into_owned();
        let count = self.items.len();
        match open.find("count=\"") {
            Some(at) => {
                let end = open[at + 7..].find('"').map_or(open.len(), |e| at + 7 + e);
                out.extend_from_slice(
                    format!("{}{count}{}", &open[..at + 7], &open[end..]).as_bytes(),
                );
            }
            None if open.is_empty() => {
                out.extend_from_slice(format!("<{} count=\"{count}\"", self.name).as_bytes());
            }
            None => out.extend_from_slice(open.as_bytes()),
        }
        out.push(b'>');
        for item in &self.items {
            out.extend_from_slice(item);
        }
        out.extend_from_slice(format!("</{}>", self.name).as_bytes());
        out
    }
}

/// The styles of a workbook.
pub struct StyleSheet {
    xml: Vec<u8>,
    formats: List,
    fonts: List,
    fills: List,
    borders: List,
    xfs: List,
    /// The looks of conditional formats.
    dxfs: List,
    /// Where that list may be put, if there is none.
    dxfs_at: usize,
    /// Where the first list may be put, if there is none.
    after_root: usize,
    /// For each style a cell may name, whether it shows a date.
    dates: Vec<bool>,
}

const PLAIN: &[u8] = b"<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>";

fn number(value: Option<&[u8]>) -> usize {
    value
        .and_then(|v| std::str::from_utf8(v).ok()?.parse().ok())
        .unwrap_or(0)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}

impl StyleSheet {
    /// Reads `xl/styles.xml`; `dates` says for each of its styles whether it
    /// shows a date. `None` if it has no list of styles to add to, or
    /// writes its elements with a prefix (`<x:cellXfs>`).
    pub fn read(xml: Vec<u8>, dates: Vec<bool>) -> Option<StyleSheet> {
        let xfs = List::read(&xml, "cellXfs");
        xfs.place?;
        let root = element(&xml, b"styleSheet")?;
        // What is added has no prefix: beside `<x:xf>` and before
        // `</x:cellXfs>` it would not be XML.
        if !xml[root.open.0..].starts_with(b"<styleSheet") || !xfs.open.starts_with(b"<cellXfs") {
            return None;
        }
        let after_root = root.open.1;
        // After the names of the styles, before what may follow the looks.
        let dxfs_at = root
            .children
            .iter()
            .find(|&&(from, _)| {
                next_tag(&xml, from)
                    .is_some_and(|tag| matches!(tag.name, b"tableStyles" | b"colors" | b"extLst"))
            })
            .map_or(root.close.0, |&(from, _)| from);
        Some(StyleSheet {
            dxfs: List::read(&xml, "dxfs"),
            dxfs_at,
            formats: List::read(&xml, "numFmts"),
            fonts: List::read(&xml, "fonts"),
            fills: List::read(&xml, "fills"),
            borders: List::read(&xml, "borders"),
            xfs,
            after_root,
            dates,
            xml,
        })
    }

    /// The number of a look for a conditional format, which the styles
    /// get if they do not have it.
    pub fn dxf(&mut self, look: &Look) -> usize {
        self.dxfs.intern(crate::look::dxf(look).into_bytes())
    }

    /// Adds a style as it is written, and gives its number.
    pub fn add(&mut self, xf: &str, is_date: bool) -> Option<u32> {
        let at = self.xfs.intern(xf.as_bytes().to_vec());
        self.note(at, is_date);
        u32::try_from(at).ok()
    }

    fn note(&mut self, at: usize, is_date: bool) {
        if self.dates.len() <= at {
            self.dates.resize(at + 1, false);
            self.dates[at] = is_date;
        }
    }

    /// Whether the style shows a date.
    pub fn is_date(&self, style: u32) -> bool {
        self.dates.get(style as usize).copied().unwrap_or(false)
    }

    /// The style that is `base` with the properties of `look`.
    pub fn derive(&mut self, base: u32, look: &Look) -> u32 {
        let was_date = self.is_date(base);
        let old = self
            .xfs
            .items
            .get(base as usize)
            .map_or(PLAIN, Vec::as_slice)
            .to_vec();
        let Some(tag) = next_tag(&old, 0) else {
            return base;
        };
        let mut set: Vec<(Vec<u8>, Vec<u8>)> = attributes(tag.attributes)
            .map(|(key, value)| (key.to_vec(), value.to_vec()))
            .collect();
        let mut put =
            |key: &str, value: String| match set.iter_mut().find(|(k, _)| k == key.as_bytes()) {
                Some(found) => found.1 = value.into_bytes(),
                None => set.push((key.as_bytes().to_vec(), value.into_bytes())),
            };
        let mut is_date = was_date;

        // A number format for a range is not one for the dates in it.
        let format = look
            .format
            .as_deref()
            .filter(|f| !was_date || is_date_format(f));
        if let Some(format) = format {
            let code = escape(format);
            let known = self.formats.items.iter().find_map(|item| {
                let tag = next_tag(item, 0)?;
                (attribute(tag.attributes, b"formatCode") == Some(code.as_bytes()))
                    .then(|| number(attribute(tag.attributes, b"numFmtId")))
            });
            let id = known.unwrap_or_else(|| {
                let ids = self.formats.items.iter().filter_map(|item| {
                    Some(number(attribute(
                        next_tag(item, 0)?.attributes,
                        b"numFmtId",
                    )))
                });
                let id = ids.max().unwrap_or(0).max(163) + 1;
                self.formats.items.push(
                    format!("<numFmt numFmtId=\"{id}\" formatCode=\"{code}\"/>").into_bytes(),
                );
                id
            });
            put("numFmtId", id.to_string());
            put("applyNumberFormat", "1".to_string());
            is_date = is_date_format(format);
        }

        if look.bold.is_some() || look.italic.is_some() || look.color.is_some() {
            let at = number(attribute(tag.attributes, b"fontId"));
            let font = self
                .fonts
                .items
                .get(at)
                .map_or(&b"<font/>"[..], Vec::as_slice);
            let mut parts: Vec<(&[u8], Vec<u8>)> = children(font, b"font")
                .into_iter()
                .map(|(name, text)| (name, text.to_vec()))
                .collect();
            if look.bold == Some(true) {
                parts.retain(|(name, _)| *name != b"b");
                parts.insert(0, (b"b", b"<b/>".to_vec()));
            }
            if look.italic == Some(true) {
                parts.retain(|(name, _)| *name != b"i");
                let after_bold = usize::from(parts.first().is_some_and(|(name, _)| *name == b"b"));
                parts.insert(after_bold, (b"i", b"<i/>".to_vec()));
            }
            if let Some(color) = &look.color {
                let color = format!("<color rgb=\"FF{color}\"/>").into_bytes();
                let place = |name: &[u8]| parts.iter().position(|(n, _)| *n == name);
                if let Some(at) = place(b"color") {
                    parts[at].1 = color;
                } else {
                    // Its place is after the size and before the name.
                    let at = place(b"sz")
                        .map(|at| at + 1)
                        .or_else(|| place(b"name"))
                        .unwrap_or(parts.len());
                    parts.insert(at, (b"color", color));
                }
            }
            let mut font = b"<font>".to_vec();
            for (_, text) in &parts {
                font.extend_from_slice(text);
            }
            font.extend_from_slice(b"</font>");
            put("fontId", self.fonts.intern(font).to_string());
            put("applyFont", "1".to_string());
        }
        if let Some(fill) = &look.fill {
            let fill = format!(
                "<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{fill}\"/><bgColor indexed=\"64\"/></patternFill></fill>"
            );
            put("fillId", self.fills.intern(fill.into_bytes()).to_string());
            put("applyFill", "1".to_string());
        }
        if look.border == Some(true) {
            let side = |name: &str| format!("<{name} style=\"thin\"><color auto=\"1\"/></{name}>");
            let border = format!(
                "<border>{}{}{}{}<diagonal/></border>",
                side("left"),
                side("right"),
                side("top"),
                side("bottom")
            );
            put(
                "borderId",
                self.borders.intern(border.into_bytes()).to_string(),
            );
            put("applyBorder", "1".to_string());
        }

        // What the style holds: how the cell is aligned, among other things.
        let mut inner: Vec<Vec<u8>> = children(&old, b"xf")
            .into_iter()
            .map(|(_, text)| text.to_vec())
            .collect();
        if look.align.is_some() || look.wrap == Some(true) {
            let had = inner
                .iter()
                .position(|text| next_tag(text, 0).is_some_and(|t| t.name == b"alignment"));
            let mut how: Vec<(Vec<u8>, Vec<u8>)> = had
                .and_then(|at| next_tag(&inner[at], 0))
                .map(|tag| {
                    attributes(tag.attributes)
                        .map(|(key, value)| (key.to_vec(), value.to_vec()))
                        .collect()
                })
                .unwrap_or_default();
            let mut say = |key: &[u8], value: &str| match how.iter_mut().find(|(k, _)| k == key) {
                Some(found) => found.1 = value.as_bytes().to_vec(),
                None => how.push((key.to_vec(), value.as_bytes().to_vec())),
            };
            if let Some(align) = look.align {
                say(b"horizontal", align);
            }
            if look.wrap == Some(true) {
                say(b"wrapText", "1");
            }
            let mut alignment = b"<alignment".to_vec();
            written(&how, &mut alignment);
            alignment.extend_from_slice(b"/>");
            match had {
                Some(at) => inner[at] = alignment,
                None => inner.insert(0, alignment),
            }
            put("applyAlignment", "1".to_string());
        }

        let mut xf = b"<xf".to_vec();
        written(&set, &mut xf);
        if inner.is_empty() {
            xf.extend_from_slice(b"/>");
        } else {
            xf.push(b'>');
            for text in &inner {
                xf.extend_from_slice(text);
            }
            xf.extend_from_slice(b"</xf>");
        }
        let at = self.xfs.intern(xf);
        self.note(at, is_date);
        u32::try_from(at).unwrap_or(base)
    }

    /// `xl/styles.xml` with what was added; `None` if nothing was.
    pub fn finish(&self) -> Option<Vec<u8>> {
        let lists = [
            &self.formats,
            &self.fonts,
            &self.fills,
            &self.borders,
            &self.xfs,
            &self.dxfs,
        ];
        // In the order of the file.
        let mut changes: Vec<(usize, usize, Vec<u8>)> = lists
            .iter()
            .filter(|list| list.items.len() > list.had)
            .map(|list| {
                let free = if list.name == "dxfs" {
                    self.dxfs_at
                } else {
                    self.after_root
                };
                let (from, to) = list.place.unwrap_or((free, free));
                (from, to, list.written())
            })
            .collect();
        if changes.is_empty() {
            return None;
        }
        changes.sort_by_key(|&(from, _, _)| from);
        let mut out = Vec::with_capacity(self.xml.len() + 1024);
        let mut done = 0;
        for (from, to, text) in &changes {
            out.extend_from_slice(self.xml.get(done..*from)?);
            out.extend_from_slice(text);
            done = *to;
        }
        out.extend_from_slice(self.xml.get(done..)?);
        Some(out)
    }
}

/// Appends attributes to a tag. A value is as it was in its file, where
/// another quote may have enclosed it.
fn written(attributes: &[(Vec<u8>, Vec<u8>)], out: &mut Vec<u8>) {
    for (key, value) in attributes {
        out.push(b' ');
        out.extend_from_slice(key);
        out.extend_from_slice(b"=\"");
        for &b in value {
            if b == b'"' {
                out.extend_from_slice(b"&quot;");
            } else {
                out.push(b);
            }
        }
        out.push(b'"');
    }
}

/// The looks asked for ranges of one sheet, and the styles that give them.
pub struct Restyle {
    /// In the caller's order: of two that say the same property, the later counts.
    rules: Vec<(Range, Look)>,
    /// The styles of the workbook, if it has some that can be added to.
    pub sheet: Option<StyleSheet>,
    /// For a style and the rules a cell is under, the style it gets.
    known: BTreeMap<(u32, u64), u32>,
    /// How many cells got another style.
    pub styled: usize,
    /// For each style of the workbook, whether it shows a date: asked
    /// when the styles cannot be added to.
    dates: Vec<bool>,
    /// Whether the workbook counts its dates from 1904: no date is then
    /// written as a number, which would be one of the other count.
    from_1904: bool,
}

impl Restyle {
    /// At most 64 rules.
    pub fn new(
        rules: Vec<(Range, Look)>,
        sheet: Option<StyleSheet>,
        dates: Vec<bool>,
        from_1904: bool,
    ) -> Restyle {
        Restyle {
            rules,
            sheet,
            known: BTreeMap::new(),
            styled: 0,
            dates,
            from_1904,
        }
    }

    /// Whether a rule is for the cell at `row` and `column`, from 0.
    pub fn covers(&self, row: usize, column: usize) -> bool {
        self.rules.iter().any(|(range, _)| range.has(row, column))
    }

    /// The style of the cell at `row` and `column`, from 0, whose style is
    /// `base`; `None` if no rule is for it.
    pub fn of(&mut self, base: u32, row: usize, column: usize) -> Option<u32> {
        if self.rules.is_empty() {
            return None;
        }
        let mut under = 0u64;
        for (i, (range, _)) in self.rules.iter().enumerate().take(64) {
            if range.has(row, column) {
                under |= 1 << i;
            }
        }
        if under == 0 {
            return None;
        }
        self.styled += 1;
        if let Some(&style) = self.known.get(&(base, under)) {
            return Some(style);
        }
        let mut look = Look::default();
        for (i, (_, rule)) in self.rules.iter().enumerate().take(64) {
            if under & (1 << i) != 0 {
                look.take(rule);
            }
        }
        let style = self.sheet.as_mut()?.derive(base, &look);
        self.known.insert((base, under), style);
        Some(style)
    }

    /// Whether a date set in a cell of the style is written as a number.
    pub fn is_date(&self, style: u32) -> bool {
        if self.from_1904 {
            return false;
        }
        match &self.sheet {
            Some(sheet) => sheet.is_date(style),
            // A style the workbook has is what it is, whoever may add to them.
            None => self.dates.get(style as usize).copied().unwrap_or(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_with_a_prefix_are_not_added_to() {
        let plain = br#"<styleSheet xmlns="m"><cellXfs count="1"><xf numFmtId="0"/></cellXfs></styleSheet>"#;
        let mut styles = StyleSheet::read(plain.to_vec(), vec![false]).expect("styles");
        assert_eq!(styles.add("<xf numFmtId=\"14\"/>", true), Some(1));
        let written = String::from_utf8(styles.finish().expect("changed")).expect("text");
        assert_eq!(
            written,
            r#"<styleSheet xmlns="m"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#
        );
        let prefixed = br#"<x:styleSheet xmlns:x="m"><x:cellXfs count="1"><x:xf numFmtId="0"/></x:cellXfs></x:styleSheet>"#;
        assert!(StyleSheet::read(prefixed.to_vec(), vec![false]).is_none());
    }
}
