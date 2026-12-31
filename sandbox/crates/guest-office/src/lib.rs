//! What the guest programs for office files share: reading and writing
//! `.zip` archives, which `.xlsx` and `.docx` files are, and scanning the
//! XML in them. No dependencies: the programs are built for RISC-V 64 and
//! put into a sandbox as files (specification §5.15 and §5.16).

pub mod adorn;
pub mod book;
pub mod calc;
pub mod chart;
pub mod deflate;
pub mod docx;
pub mod figure;
pub mod formula;
pub mod functions;
pub mod inflate;
pub mod look;
pub mod markdown;
pub mod picture;
pub mod restyle;
pub mod revisions;
pub mod rows;
pub mod sheet;
pub mod sorted;
pub mod when;
pub mod xml;
pub mod zip;

use std::process::ExitCode;

/// What went wrong, as the line the user is shown.
#[derive(Debug)]
pub struct Error(String);

impl Error {
    /// An error with the message `message`.
    pub fn new(message: impl Into<String>) -> Self {
        Error(message.into())
    }

    /// The message.
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl From<inflate::Corrupt> for Error {
    fn from(_: inflate::Corrupt) -> Self {
        Error::new("the compressed data in the file is damaged")
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::new(e.to_string())
    }
}

/// The member `name` among `members`.
pub fn find<'a>(members: &'a [zip::Member<'a>], name: &str) -> Option<&'a zip::Member<'a>> {
    members.iter().find(|m| m.name == name.as_bytes())
}

/// The member `target` names, seen from the member `from`.
pub fn resolved(from: &str, target: &str) -> String {
    if let Some(absolute) = target.strip_prefix('/') {
        return absolute.to_string();
    }
    let mut path: Vec<&str> = from.split('/').collect();
    path.pop();
    for piece in target.split('/') {
        match piece {
            ".." => {
                path.pop();
            }
            "." | "" => {}
            piece => path.push(piece),
        }
    }
    path.join("/")
}

/// Scans the XML of `member` for `handler`, in pieces.
pub fn scan(member: &zip::Member, handler: &mut dyn xml::Handler) -> Result<(), Error> {
    let mut scanner = xml::Scanner::default();
    member.read(&mut |piece| scanner.feed(piece, handler))?;
    scanner.end()
}

/// `raw` as text, with its character references resolved.
pub fn text_of(raw: &[u8]) -> String {
    let mut out = Vec::with_capacity(raw.len());
    xml::unescape(raw, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// Ends the program `name` with what `result` says: 0; 2 and the usage line
/// when the error is `usage`; 0 when the reader of the output went away, as
/// in `… | head -3`; 1 and the message otherwise.
pub fn finish(name: &str, usage: &str, result: Result<(), Error>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Error(message)) if message == usage => {
            eprintln!("{usage}");
            ExitCode::from(2)
        }
        Err(Error(message)) if message.contains("Broken pipe") => ExitCode::SUCCESS,
        Err(Error(message)) => {
            eprintln!("{name}: {message}");
            ExitCode::FAILURE
        }
    }
}
