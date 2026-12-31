//! `pptx2txt`: prints the text of a PowerPoint presentation (`.pptx`).
//!
//! A guest program of the sandbox, built for RISC-V 64 and put into a
//! sandbox as a file (specification §5.20).
//!
//! ```text
//! pptx2txt [--notes] FILE
//! ```
//!
//! For every slide, in the order of the presentation, a line `# Slide 3`
//! and then its text, one paragraph a line: the title after `## `, a
//! paragraph of a lower level of a list two spaces further in for each
//! level, a row of a table as `| cell | cell |`. With `--notes` the
//! speaker's notes of a slide follow it, each line after `Note: `.
//! Pictures, charts and the layout are not text and are not printed.

use std::io::Write;
use std::process::ExitCode;

use guest_office::xml::{Handler, attribute, attributes, unescape};
use guest_office::{Error, find, finish, scan, text_of, zip};

/// No slide is read beyond this.
const LIMIT: usize = 64 << 20;

/// Relationships of a part: id, type, target.
#[derive(Default)]
struct Relationships(Vec<(String, String, String)>);

impl Handler for Relationships {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        if name == b"Relationship" {
            let get = |key: &[u8]| attribute(attributes, key).map(text_of).unwrap_or_default();
            self.0.push((get(b"Id"), get(b"Type"), get(b"Target")));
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

/// The relationship ids of the slides, in the order of the presentation.
#[derive(Default)]
struct Order(Vec<String>);

impl Handler for Order {
    fn open(&mut self, name: &[u8], all: &[u8]) -> Result<(), Error> {
        if name == b"sldId" {
            // The slide has a number of its own (`id`) beside the id of its
            // relationship (`r:id`), which is the one with a prefix.
            let id = attributes(all).find(|(key, _)| key.ends_with(b":id"));
            self.0
                .push(id.map(|(_, value)| text_of(value)).unwrap_or_default());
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

/// The member that `target` names, seen from the member `from`.
fn resolve(from: &str, target: &str) -> String {
    if let Some(absolute) = target.strip_prefix('/') {
        return absolute.to_string();
    }
    let mut path: Vec<&str> = from.split('/').collect();
    path.pop();
    for step in target.split('/') {
        match step {
            ".." => {
                path.pop();
            }
            "." | "" => {}
            step => path.push(step),
        }
    }
    path.join("/")
}

/// The relationships of the member `name`.
fn relationships(members: &[zip::Member], name: &str) -> Result<Relationships, Error> {
    // A part that is in no folder has its relationships in `_rels`.
    let place = match name.rsplit_once('/') {
        Some((folder, file)) => format!("{folder}/_rels/{file}.rels"),
        None => format!("_rels/{name}.rels"),
    };
    let mut found = Relationships::default();
    if let Some(member) = find(members, &place) {
        scan(member, &mut found)?;
    }
    Ok(found)
}

/// Reads the text of a slide, or of its notes, into lines.
#[derive(Default)]
struct Slide {
    lines: Vec<Vec<u8>>,
    /// What the shape that is open is for (`title`, `body`, `sldNum`).
    role: Vec<u8>,
    paragraph: Vec<u8>,
    level: usize,
    in_paragraph: bool,
    in_text: bool,
    /// The cells of the row of a table that is open, and whether one is.
    cells: Vec<Vec<u8>>,
    in_cell: bool,
    skipped: usize,
}

impl Handler for Slide {
    fn open(&mut self, name: &[u8], attributes: &[u8]) -> Result<(), Error> {
        // The same content a second time, for readers of an older format.
        if name == b"Fallback" || self.skipped > 0 {
            self.skipped += 1;
            return Ok(());
        }
        match name {
            b"sp" | b"graphicFrame" => self.role.clear(),
            b"ph" => self.role = attribute(attributes, b"type").unwrap_or(b"body").to_vec(),
            b"p" => {
                self.in_paragraph = true;
                self.paragraph.clear();
                self.level = 0;
            }
            b"pPr" if self.in_paragraph => {
                self.level = attribute(attributes, b"lvl")
                    .and_then(|l| std::str::from_utf8(l).ok()?.parse().ok())
                    .filter(|&l| l < 9)
                    .unwrap_or(0);
            }
            b"t" => self.in_text = true,
            b"br" if self.in_paragraph => self.paragraph.push(b' '),
            b"tab" if self.in_paragraph => self.paragraph.push(b'\t'),
            b"tr" => self.cells.clear(),
            b"tc" => {
                self.cells.push(Vec::new());
                self.in_cell = true;
            }
            _ => {}
        }
        Ok(())
    }

    fn close(&mut self, name: &[u8]) -> Result<(), Error> {
        if self.skipped > 0 {
            self.skipped -= 1;
            return Ok(());
        }
        match name {
            b"t" => self.in_text = false,
            b"p" => {
                self.in_paragraph = false;
                let text = std::mem::take(&mut self.paragraph);
                // The number of the slide, the date and the footer are on every slide.
                let furniture = matches!(
                    self.role.as_slice(),
                    b"sldNum" | b"dt" | b"ftr" | b"hdr" | b"sldImg"
                );
                if text.trim_ascii().is_empty() || furniture {
                    return Ok(());
                }
                if self.in_cell {
                    if let Some(cell) = self.cells.last_mut() {
                        if !cell.is_empty() {
                            cell.extend_from_slice(b" / ");
                        }
                        cell.extend_from_slice(&text);
                    }
                    return Ok(());
                }
                let mut line = Vec::with_capacity(text.len() + 8);
                if matches!(self.role.as_slice(), b"title" | b"ctrTitle") {
                    line.extend_from_slice(b"## ");
                } else {
                    line.extend(std::iter::repeat_n(b' ', 2 * self.level));
                }
                line.extend_from_slice(&text);
                self.lines.push(line);
            }
            b"tc" => self.in_cell = false,
            b"tr" => {
                let mut row = b"|".to_vec();
                for cell in self.cells.drain(..) {
                    row.push(b' ');
                    row.extend_from_slice(&cell);
                    row.extend_from_slice(b" |");
                }
                self.lines.push(row);
            }
            _ => {}
        }
        Ok(())
    }

    fn text(&mut self, raw: &[u8]) -> Result<(), Error> {
        if self.in_text && self.in_paragraph && self.skipped == 0 {
            unescape(raw, &mut self.paragraph);
        }
        Ok(())
    }
}

fn lines_of(members: &[zip::Member], name: &str) -> Result<Vec<Vec<u8>>, Error> {
    let mut slide = Slide::default();
    if let Some(member) = find(members, name) {
        if member.size() > LIMIT {
            return Err(Error::new(format!("{name}: more than {} MiB", LIMIT >> 20)));
        }
        scan(member, &mut slide)?;
    }
    Ok(slide.lines)
}

const USAGE: &str = "usage: pptx2txt [--notes] FILE";

fn run(args: &[String]) -> Result<(), Error> {
    let (notes, file) = match args {
        [flag, file] if flag == "--notes" && !file.starts_with("--") => (true, file),
        [file] if !file.starts_with("--") => (false, file),
        _ => return Err(Error::new(USAGE)),
    };
    let data = std::fs::read(file).map_err(|e| Error::new(format!("{file}: {e}")))?;
    let members = zip::members(&data)?;
    let not = || Error::new(format!("{file}: not a presentation in the .pptx format"));

    // The package says where the presentation is; it names its slides in order.
    let mut package = Relationships::default();
    if let Some(member) = find(&members, "_rels/.rels") {
        scan(member, &mut package)?;
    }
    let main = package
        .0
        .iter()
        .find(|(_, kind, _)| kind.ends_with("/officeDocument"))
        .map_or("ppt/presentation.xml", |(_, _, target)| {
            target.trim_start_matches('/')
        });
    let mut order = Order::default();
    scan(find(&members, main).ok_or_else(not)?, &mut order)?;
    let links = relationships(&members, main)?;
    let slides: Vec<String> = order
        .0
        .iter()
        .filter_map(|id| {
            links
                .0
                .iter()
                .find(|(rid, kind, _)| rid == id && kind.ends_with("/slide"))
        })
        .map(|(_, _, target)| resolve(main, target))
        .collect();
    if slides.is_empty() {
        return Err(not());
    }

    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::with_capacity(1 << 16, stdout.lock());
    for (i, slide) in slides.iter().enumerate() {
        if i > 0 {
            out.write_all(b"\n")?;
        }
        writeln!(out, "# Slide {}", i + 1)?;
        for line in lines_of(&members, slide)? {
            out.write_all(&line)?;
            out.write_all(b"\n")?;
        }
        if notes {
            let of_slide = relationships(&members, slide)?;
            let target = of_slide
                .0
                .iter()
                .find(|(_, kind, _)| kind.ends_with("/notesSlide"));
            if let Some((_, _, target)) = target {
                for line in lines_of(&members, &resolve(slide, target))? {
                    out.write_all(b"Note: ")?;
                    out.write_all(line.trim_ascii_start())?;
                    out.write_all(b"\n")?;
                }
            }
        }
    }
    Ok(out.flush()?)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    finish("pptx2txt", USAGE, run(&args))
}
