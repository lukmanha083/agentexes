//! A scanner for the XML of spreadsheets: tags and the text between them,
//! from input that arrives in pieces. It does not check that the document is
//! well formed, and knows no document types or character sets but UTF-8.

use crate::Error;

/// What a scanner tells its user.
pub trait Handler {
    /// An opening tag: its name without a prefix, and what follows the name.
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error>;
    /// A closing tag, or the end of a tag that closes itself.
    fn close(&mut self, name: &[u8]) -> Result<(), Error>;
    /// Text between two tags, as it is in the file (see [`unescape`]). A
    /// comment in it is left out, and a CDATA section is given as the text
    /// it holds, with `&`, `<` and `>` as references.
    fn text(&mut self, raw: &[u8]) -> Result<(), Error>;
}

/// Feeds pieces of a document to a [`Handler`].
#[derive(Default)]
pub struct Scanner {
    pending: Vec<u8>,
}

impl Scanner {
    /// Takes the next piece of the document.
    pub fn feed(&mut self, mut piece: &[u8], handler: &mut dyn Handler) -> Result<(), Error> {
        // What the last piece left over is completed up to the end of its
        // tag and scanned; the rest of the piece is scanned where it is, so
        // that the document is copied only at the seams.
        if !self.pending.is_empty() {
            let Some(end) = piece.iter().position(|&b| b == b'>') else {
                self.pending.extend_from_slice(piece);
                return self.bounded();
            };
            self.pending.extend_from_slice(&piece[..=end]);
            piece = &piece[end + 1..];
            let pending = std::mem::take(&mut self.pending);
            let used = scan(&pending, handler)?;
            // A text after a tag, cut by the end of the piece.
            self.pending.extend_from_slice(&pending[used..]);
            // Or that `>` was no end: one of a text, of a quoted value, of
            // a comment.
            if !self.pending.is_empty() {
                self.pending.extend_from_slice(piece);
                let pending = std::mem::take(&mut self.pending);
                let used = scan(&pending, handler)?;
                self.pending.extend_from_slice(&pending[used..]);
                return self.bounded();
            }
        }
        let used = scan(piece, handler)?;
        self.pending.extend_from_slice(&piece[used..]);
        Ok(())
    }

    /// The document is at its end: what is left over is text after the last
    /// tag, or the document was cut short or has a comment, a section or a
    /// quoted value without an end, and what followed it was not read.
    pub fn end(&self) -> Result<(), Error> {
        // A comment after the last tag is left over whole, and is none of those.
        let mut rest = &self.pending[..];
        while let Some(open) = rest.iter().position(|&b| b == b'<') {
            let ended = section(&rest[open..]).and_then(|(held, mark)| {
                Some(open + held + position_of(&rest[open + held..], mark)? + 3)
            });
            let Some(ended) = ended else { break };
            rest = &rest[ended..];
        }
        if rest.contains(&b'<') {
            return Err(Error::new(
                "the XML of the file ends inside a tag, a comment or a quoted value",
            ));
        }
        Ok(())
    }

    fn bounded(&self) -> Result<(), Error> {
        if self.pending.len() > 64 << 20 {
            return Err(Error::new("a tag or a text of more than 64 MiB"));
        }
        Ok(())
    }
}

/// What ends the comment or the CDATA section that `rest` begins with, and
/// where what it holds begins: neither ends at the first `>`.
fn section(rest: &[u8]) -> Option<(usize, &'static [u8; 3])> {
    if rest.starts_with(b"<!--") {
        Some((4, b"-->"))
    } else if rest.starts_with(b"<![CDATA[") {
        Some((9, b"]]>"))
    } else {
        None
    }
}

fn position_of(data: &[u8], mark: &[u8; 3]) -> Option<usize> {
    data.windows(3).position(|w| w == mark)
}

/// Appends what a CDATA section holds to `out`, as text between tags is
/// written.
fn literal(held: &[u8], out: &mut Vec<u8>) {
    for &b in held {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            b => out.push(b),
        }
    }
}

// Scans whole tags and the texts before them; returns how much was used.
// One loop over the bytes of a tag finds its end, the end of its name and
// the end of a prefix: this runs for every tag of a sheet, several a cell.
fn scan(data: &[u8], handler: &mut dyn Handler) -> Result<usize, Error> {
    let n = data.len();
    // What was handed on ends at `used`. A text with comments or CDATA
    // sections in it is handed on in one piece: its parts up to `at` are
    // in `joined`.
    let (mut used, mut at) = (0, 0);
    let mut joined: Vec<u8> = Vec::new();
    loop {
        let mut open = at;
        while open < n && data[open] != b'<' {
            open += 1;
        }
        if open == n {
            return Ok(used);
        }
        if data.get(open + 1) == Some(&b'!')
            && let Some((held, mark)) = section(&data[open..])
        {
            let Some(len) = position_of(&data[open + held..], mark) else {
                return Ok(used);
            };
            joined.extend_from_slice(&data[at..open]);
            if mark == b"]]>" {
                literal(&data[open + held..open + held + len], &mut joined);
            }
            at = open + held + len + 3;
            continue;
        }
        let closing = data.get(open + 1) == Some(&b'/');
        let mut name_start = open + 1 + usize::from(closing);
        let mut name_end = 0;
        let mut end = name_start;
        while end < n {
            let b = data[end];
            if b == b'>' {
                break;
            }
            if name_end == 0 {
                if b == b':' {
                    name_start = end + 1;
                } else if b <= b' ' {
                    name_end = end;
                }
            } else if b == b'"' || b == b'\'' {
                // A quoted value may hold `>`.
                end += 1;
                while end < n && data[end] != b {
                    end += 1;
                }
                if end == n {
                    break;
                }
            }
            end += 1;
        }
        if end == n {
            return Ok(used);
        }
        if !joined.is_empty() {
            joined.extend_from_slice(&data[at..open]);
            handler.text(&joined)?;
            joined.clear();
        } else if open > at {
            handler.text(&data[at..open])?;
        }
        at = end + 1;
        used = at;
        let first = data[open + 1];
        // Declarations, comments and processing instructions; and `<>`.
        if first == b'?' || first == b'!' || first == b'>' {
            continue;
        }
        let closes = data[end - 1] == b'/' && end > name_start;
        let tag_end = end - usize::from(closes);
        if name_end == 0 || name_end > tag_end {
            name_end = tag_end;
        }
        let name = data.get(name_start..name_end).unwrap_or_default();
        if closing {
            handler.close(name)?;
        } else {
            handler.open(name, &data[name_end..tag_end])?;
            if closes {
                handler.close(name)?;
            }
        }
    }
}

fn local(name: &[u8]) -> &[u8] {
    match name.iter().position(|&b| b == b':') {
        Some(at) => &name[at + 1..],
        None => name,
    }
}

/// The attributes of a tag, as (name, value) with the value as it is in the
/// file. A name keeps its prefix.
pub fn attributes(attributes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut rest = attributes;
    std::iter::from_fn(move || {
        let equals = rest.iter().position(|&b| b == b'=')?;
        let key = rest[..equals].trim_ascii();
        let after = rest[equals + 1..].trim_ascii_start();
        let quote = *after.first()?;
        let close = after[1..].iter().position(|&b| b == quote)?;
        rest = &after[close + 2..];
        Some((key, &after[1..1 + close]))
    })
}

/// The value of the attribute `name` among `attributes`, with or without a
/// prefix (`r:id` for `id`), as it is in the file.
pub fn attribute<'a>(all: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    // The attribute of that very name before one that only ends like it
    // (`id` before `custom:id`).
    let mut like = None;
    for (key, value) in attributes(all) {
        if key == name {
            return Some(value);
        }
        if like.is_none() && local(key) == name && !key.starts_with(b"xmlns") {
            like = Some(value);
        }
    }
    like
}

/// Appends `raw` to `out` with its character references resolved.
pub fn unescape(raw: &[u8], out: &mut Vec<u8>) {
    let mut rest = raw;
    while let Some(amp) = rest.iter().position(|&b| b == b'&') {
        out.extend_from_slice(&rest[..amp]);
        rest = &rest[amp..];
        let end = rest.iter().take(12).position(|&b| b == b';');
        let known: Option<char> = end.and_then(|end| match &rest[1..end] {
            b"amp" => Some('&'),
            b"lt" => Some('<'),
            b"gt" => Some('>'),
            b"quot" => Some('"'),
            b"apos" => Some('\''),
            [b'#', b'x' | b'X', hex @ ..] => std::str::from_utf8(hex)
                .ok()
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .and_then(char::from_u32),
            [b'#', digits @ ..] => std::str::from_utf8(digits)
                .ok()
                .and_then(|d| d.parse().ok())
                .and_then(char::from_u32),
            _ => None,
        });
        match (known, end) {
            (Some(c), Some(end)) => {
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                rest = &rest[end + 1..];
            }
            _ => {
                out.push(b'&');
                rest = &rest[1..];
            }
        }
    }
    out.extend_from_slice(rest);
}

/// A tag of `part` from `at` on: where it begins and ends, its name without
/// a prefix, what follows the name, whether it closes an element, and
/// whether it is an element without content.
pub struct Tag<'a> {
    /// Where it begins.
    pub from: usize,
    /// Where it ends.
    pub to: usize,
    /// Its name without a prefix.
    pub name: &'a [u8],
    /// What follows the name.
    pub attributes: &'a [u8],
    /// Whether it closes an element.
    pub closing: bool,
    /// Whether it is an element without content.
    pub empty: bool,
}

/// The prefix a tag of `part` writes before its name, with the colon, or
/// nothing: read from the part, so that an element put beside the tag can
/// be written as it is.
pub fn prefix_of<'a>(part: &'a [u8], tag: &Tag) -> &'a [u8] {
    let raw = part
        .get(tag.from + 1 + usize::from(tag.closing)..tag.to)
        .unwrap_or_default();
    let end = raw
        .iter()
        .position(|&b| b <= b' ' || b == b'>' || b == b'/')
        .unwrap_or(raw.len());
    match raw[..end].iter().position(|&b| b == b':') {
        Some(colon) if !matches!(raw.first(), Some(b'!' | b'?')) => &raw[..=colon],
        _ => &[],
    }
}

/// The first tag of `part` at or after `at`.
pub fn next_tag(part: &[u8], at: usize) -> Option<Tag<'_>> {
    let from = at + part.get(at..)?.iter().position(|&b| b == b'<')?;
    let rest = &part[from..];
    let to = match section(rest) {
        Some((held, mark)) => held + position_of(&rest[held..], mark)? + 3,
        None => {
            // A quoted value, which only follows the name, may hold `>`.
            let (mut named, mut quote) = (false, 0);
            let end = rest.iter().position(|&b| {
                if quote != 0 {
                    if b == quote {
                        quote = 0;
                    }
                    return false;
                }
                if named && (b == b'"' || b == b'\'') {
                    quote = b;
                }
                named |= b <= b' ';
                b == b'>'
            })?;
            end + 1
        }
    };
    let to = from + to;
    let tag = &part[from..to];
    let closing = tag.get(1) == Some(&b'/');
    let empty = tag[tag.len() - 2] == b'/';
    let inner = tag
        .get(1 + usize::from(closing)..tag.len() - 1 - usize::from(empty))
        .unwrap_or_default();
    let name_end = inner.iter().position(|&b| b <= b' ').unwrap_or(inner.len());
    let name = &inner[..name_end];
    // A declaration or a comment has no prefix: its `!` or `?` is kept.
    let name = match name.iter().position(|&b| b == b':') {
        Some(c) if !matches!(name.first(), Some(b'!' | b'?')) => &name[c + 1..],
        _ => name,
    };
    Some(Tag {
        from,
        to,
        name,
        attributes: &inner[name_end..],
        closing,
        empty,
    })
}

/// An element of some XML: its opening tag, the tag that closes it (of no
/// length for an element without content), and its children.
pub struct Element {
    /// The opening tag: from, to.
    pub open: (usize, usize),
    /// The closing tag: from, to.
    pub close: (usize, usize),
    /// The elements in it, each from its first byte to after its last.
    pub children: Vec<(usize, usize)>,
}

/// The element whose opening tag is the first tag of `xml` at or after `at`.
pub fn element_at(xml: &[u8], at: usize) -> Option<Element> {
    let tag = next_tag(xml, at)?;
    if tag.closing {
        return None;
    }
    let open = (tag.from, tag.to);
    if tag.empty {
        return Some(Element {
            open,
            close: (tag.to, tag.to),
            children: Vec::new(),
        });
    }
    let (mut at, mut depth, mut child, mut children) = (tag.to, 1usize, 0, Vec::new());
    loop {
        let tag = next_tag(xml, at)?;
        at = tag.to;
        // A declaration or a comment is no element.
        if tag.name.first().is_some_and(|&b| b == b'?' || b == b'!') {
            continue;
        }
        if tag.closing {
            depth -= 1;
            if depth == 0 {
                return Some(Element {
                    open,
                    close: (tag.from, tag.to),
                    children,
                });
            }
            if depth == 1 {
                children.push((child, tag.to));
            }
        } else if tag.empty {
            if depth == 1 {
                children.push((tag.from, tag.to));
            }
        } else {
            if depth == 1 {
                child = tag.from;
            }
            depth += 1;
        }
    }
}

/// The children of the element at `at`, each with its name without a prefix.
pub fn children_at(xml: &[u8], at: usize) -> Vec<(&[u8], (usize, usize))> {
    let found = element_at(xml, at).map(|e| e.children).unwrap_or_default();
    found
        .into_iter()
        .filter_map(|(from, to)| Some((next_tag(xml, from)?.name, (from, to))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_that_ends_inside_a_tag_is_no_document() {
        for (document, whole) in [
            ("<a><b/></a>\n", true),
            ("<a><b/></a>\n<!-- by a tool > -->\n<!---->", true),
            ("<a><b/></a><!-- by a tool -->\n<!-- cut", false),
            ("<a><!-- no end > <b/></a>", false),
            ("<a><b x='></b></a>", false),
            ("<a><b", false),
        ] {
            let mut scanner = Scanner::default();
            assert!(
                scanner
                    .feed(document.as_bytes(), &mut Said::default())
                    .is_ok()
            );
            assert_eq!(scanner.end().is_ok(), whole, "{document}");
        }
    }

    /// What a scanner said, as one line of text.
    #[derive(Default)]
    struct Said(String);

    impl Handler for Said {
        fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
            self.0.push_str(&format!(
                "<{}|{}>",
                String::from_utf8_lossy(name),
                String::from_utf8_lossy(attributes)
            ));
            Ok(())
        }
        fn close(&mut self, name: &[u8]) -> Result<(), Error> {
            self.0
                .push_str(&format!("</{}>", String::from_utf8_lossy(name)));
            Ok(())
        }
        fn text(&mut self, raw: &[u8]) -> Result<(), Error> {
            let mut text = Vec::new();
            unescape(raw, &mut text);
            self.0
                .push_str(&format!("[{}]", String::from_utf8_lossy(&text)));
            Ok(())
        }
    }

    fn said(pieces: &[&[u8]]) -> String {
        let (mut scanner, mut said) = (Scanner::default(), Said::default());
        for piece in pieces {
            scanner.feed(piece, &mut said).expect("scanned");
        }
        said.0
    }

    /// `xml` whole, cut in two at every place, and byte by byte.
    fn says(xml: &[u8], wanted: &str) {
        assert_eq!(said(&[xml]), wanted);
        for cut in 0..=xml.len() {
            assert_eq!(said(&[&xml[..cut], &xml[cut..]]), wanted, "cut at {cut}");
        }
        let bytes: Vec<&[u8]> = xml.chunks(1).collect();
        assert_eq!(said(&bytes), wanted);
    }

    #[test]
    fn a_comment_ends_at_its_mark() {
        says(b"<t>A<!-- > <x/> it's -->B</t>", "<t|>[AB]</t>");
        says(b"<a><!--x:y--><b/><!----></a>", "<a|><b|></b></a>");
        says(b"<a><!-- no end > <b/></a>", "<a|>");
    }

    #[test]
    fn a_cdata_section_is_text() {
        says(
            b"<si><t>1 <![CDATA[A&amp;B <x> ]]]]> &amp; 2</t></si>",
            "<si|><t|>[1 A&amp;B <x> ]] & 2]</t></si>",
        );
        says(b"<t><![CDATA[ACME]]></t>", "<t|>[ACME]</t>");
        says(b"<t><![CDATA[]]></t>", "<t|></t>");
    }

    #[test]
    fn a_quoted_value_holds_what_ends_a_tag() {
        says(
            b"<x:a b=\"1>2\" c='3>\"4'/><t d=\"/>\">z</t>",
            "<a| b=\"1>2\" c='3>\"4'></a><t| d=\"/>\">[z]</t>",
        );
        says(
            b"<?xml version=\"1.0\"?>\n<a>it's > \"so\"</a>",
            "[\n]<a|>[it's > \"so\"]</a>",
        );
    }

    #[test]
    fn the_next_tag_is_found_as_the_scanner_finds_it() {
        let xml = b"<a b=\"1>2\"><!-- <c> --><![CDATA[<d>]]><e:f g='>'/></a>";
        let mut tags = Vec::new();
        let mut at = 0;
        while let Some(tag) = next_tag(xml, at) {
            at = tag.to;
            tags.push((tag.name, tag.attributes, tag.empty));
        }
        assert_eq!(
            tags,
            [
                (&b"a"[..], &b" b=\"1>2\""[..], false),
                (b"!--", b" <c> --", false),
                (b"![CDATA[<d>]]", b"", false),
                (b"f", b" g='>'", true),
                (b"a", b"", false),
            ]
        );
        assert!(next_tag(b"<a b=\"1>", 0).is_none());
        assert!(next_tag(b"<!-- > ", 0).is_none());
        // A comment with a colon is no element.
        let element = element_at(b"<a><!--x:y--><b/></a>", 0).expect("element");
        assert_eq!(element.children, [(13, 17)]);
    }
}
