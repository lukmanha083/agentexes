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
    /// Text between two tags, as it is in the file (see [`unescape`]).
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
                if self.pending.len() > 64 << 20 {
                    return Err(Error::new("a tag or a text of more than 64 MiB"));
                }
                return Ok(());
            };
            self.pending.extend_from_slice(&piece[..=end]);
            piece = &piece[end + 1..];
            let pending = std::mem::take(&mut self.pending);
            let used = scan(&pending, handler)?;
            // A text after a tag, cut by the end of the piece.
            self.pending.extend_from_slice(&pending[used..]);
            if !self.pending.is_empty() {
                self.pending.extend_from_slice(piece);
                let pending = std::mem::take(&mut self.pending);
                let used = scan(&pending, handler)?;
                self.pending.extend_from_slice(&pending[used..]);
                return Ok(());
            }
        }
        let used = scan(piece, handler)?;
        self.pending.extend_from_slice(&piece[used..]);
        Ok(())
    }
}

// Scans whole tags and the texts before them; returns how much was used.
// One loop over the bytes of a tag finds its end, the end of its name and
// the end of a prefix: this runs for every tag of a sheet, several a cell.
fn scan(data: &[u8], handler: &mut dyn Handler) -> Result<usize, Error> {
    let n = data.len();
    let mut at = 0;
    loop {
        let mut open = at;
        while open < n && data[open] != b'<' {
            open += 1;
        }
        if open == n {
            return Ok(at);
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
            }
            end += 1;
        }
        if end == n {
            return Ok(at);
        }
        if open > at {
            handler.text(&data[at..open])?;
        }
        at = end + 1;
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
    attributes(all)
        .find(|(key, _)| *key == name || (local(key) == name && !key.starts_with(b"xmlns")))
        .map(|(_, value)| value)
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

/// The first tag of `part` at or after `at`.
pub fn next_tag(part: &[u8], at: usize) -> Option<Tag<'_>> {
    let from = at + part.get(at..)?.iter().position(|&b| b == b'<')?;
    let to = from + part[from..].iter().position(|&b| b == b'>')? + 1;
    let tag = &part[from..to];
    let closing = tag.get(1) == Some(&b'/');
    let empty = tag[tag.len() - 2] == b'/';
    let inner = tag
        .get(1 + usize::from(closing)..tag.len() - 1 - usize::from(empty))
        .unwrap_or_default();
    let name_end = inner.iter().position(|&b| b <= b' ').unwrap_or(inner.len());
    let name = &inner[..name_end];
    let name = name
        .iter()
        .position(|&b| b == b':')
        .map_or(name, |c| &name[c + 1..]);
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
