//! The module file format (contract 03): layout, limits, structural
//! validation and identity.
//!
//! Validation has two phases that depend only on the bytes (contract 03 §5).
//! [`ModuleParts::decode`] is phase 1: it accepts a byte string only if it
//! is a well-formed module file, and reports exactly one error otherwise.
//! [`Module::decode`] adds phase 2, the code validation of contract 04, so
//! a [`Module`] value is always a module that may run.
//!
//! The encoding is unique: for every accepted input, re-encoding the decoded
//! parts gives the same bytes.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::rtf::{self, Context, DecodeOptions};
use crate::term::{Atom, HASH_BYTES, Term};
use crate::validate::{self, CodeFault};
use crate::wire::{self, ReadError, Reader};

/// The four bytes every module starts with: `RAVM`.
pub const MAGIC: [u8; 4] = *b"RAVM";
/// The format version this module reads and writes.
pub const FORMAT_VERSION: u8 = 0x01;
/// Default limit on the size of a module file (contract 03 §4, Proposed).
pub const DEFAULT_MAX_MODULE_BYTES: usize = 1 << 20;
/// Greatest number of entries in a table, of frame slots, of `max_stack` and
/// of handlers per function.
pub const MAX_COUNT: u32 = 65_535;

const SECTION_ATOMS: u8 = 0x01;
const SECTION_META: u8 = 0x02;
const SECTION_CONSTANTS: u8 = 0x03;
const SECTION_IMPORTS: u8 = 0x04;
const SECTION_HOST_CALLS: u8 = 0x05;
const SECTION_FUNCTIONS: u8 = 0x06;
const SECTION_CODE: u8 = 0x07;
const SECTION_DEBUG: u8 = 0x08;

const FLAG_EXPORTED: u8 = 0x01;

/// Why a module was rejected (contract 03 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ModuleError {
    /// File larger than the limit.
    #[error("too_large")]
    TooLarge,
    /// The first four bytes are not `RAVM`.
    #[error("bad_magic")]
    BadMagic,
    /// Unknown format version.
    #[error("bad_version")]
    BadVersion,
    /// The file ends early.
    #[error("truncated")]
    Truncated,
    /// Unknown section id, a section out of order or repeated, or a required
    /// section missing.
    #[error("bad_section")]
    BadSection,
    /// A section's content does not occupy exactly its declared length.
    #[error("bad_section_length")]
    BadSectionLength,
    /// A non-minimal `uleb`.
    #[error("non_canonical")]
    NonCanonical,
    /// A count or field above its limit, or a `code_length` of 0.
    #[error("out_of_range")]
    OutOfRange,
    /// An atom name of length 0 or not valid UTF-8.
    #[error("bad_atom")]
    BadAtom,
    /// A table that must be strictly ascending is not.
    #[error("not_sorted")]
    NotSorted,
    /// An index not less than its table's count.
    #[error("bad_index")]
    BadIndex,
    /// A reserved flag bit is set.
    #[error("bad_flags")]
    BadFlags,
    /// A constant rejected by the RTF decoder.
    #[error("bad_constant")]
    BadConstant,
    /// The Code count differs from the Functions count.
    #[error("bad_count")]
    BadCount,
    /// A handler breaks a rule of contract 03 §2.7.
    #[error("bad_handler")]
    BadHandler,
    /// A function body rejected by the code validation of contract 04. The
    /// fault says which function, where and why.
    #[error("bad_code")]
    BadCode(CodeFault),
}

/// One entry of the Imports table: a function of another module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Import {
    /// Atom index of the module's name.
    pub module: u32,
    /// Atom index of the function's name.
    pub function: u32,
    /// Number of parameters.
    pub arity: u8,
}

/// One entry of a function's handler table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handler {
    /// First code offset covered.
    pub start: u32,
    /// First code offset no longer covered.
    pub end: u32,
    /// Code offset control is transferred to.
    pub target: u32,
}

/// A function: its entry in the Functions table and its body in Code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Atom index of the function's name.
    pub name: u32,
    /// Number of parameters.
    pub arity: u8,
    /// Whether other modules may call it and actors may start in it.
    pub exported: bool,
    /// Local slots in addition to the parameters.
    pub locals: u32,
    /// Greatest operand-stack height the body can reach.
    pub max_stack: u32,
    /// The instructions (contract 04). Not examined here.
    pub code: Vec<u8>,
    /// Handlers, innermost first.
    pub handlers: Vec<Handler>,
}

/// The content of a module, table by table.
///
/// The fields are public so that tools can assemble one; nothing is promised
/// about a value until [`Module::from_parts`] has accepted it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModuleParts {
    /// Atom names, strictly ascending as unsigned bytes.
    pub atoms: Vec<Atom>,
    /// Atom index of the module's name.
    pub name: u32,
    /// Host ABI version the module was built for.
    pub abi_version: u32,
    /// Constant terms: plain data only.
    pub constants: Vec<Term>,
    /// Imports, strictly ascending.
    pub imports: Vec<Import>,
    /// Atom indices of the host functions used, strictly ascending.
    pub host_calls: Vec<u32>,
    /// Functions, strictly ascending by (`name`, `arity`).
    pub functions: Vec<Function>,
    /// Opaque data for tools. `Some` of an empty vector is a present, empty
    /// Debug section, which is a different module from `None`.
    pub debug: Option<Vec<u8>>,
}

impl ModuleParts {
    /// Decodes a module file of at most `max_bytes` bytes and validates its
    /// structure (phase 1). Function bodies are not examined, so the result
    /// is for inspection, not for execution; use [`Module::decode`] for a
    /// module that may run.
    pub fn decode(input: &[u8], max_bytes: usize) -> Result<Self, ModuleError> {
        // Decided from the length alone, before any byte is examined.
        if input.len() > max_bytes {
            return Err(ModuleError::TooLarge);
        }
        decode_parts(input)
    }
}

/// A fully validated module together with its bytes and identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    parts: ModuleParts,
    bytes: Vec<u8>,
    hash: [u8; HASH_BYTES],
}

impl Module {
    /// Decodes a module file of at most `max_bytes` bytes and validates
    /// both its structure and its code.
    pub fn decode(input: &[u8], max_bytes: usize) -> Result<Self, ModuleError> {
        let parts = ModuleParts::decode(input, max_bytes)?;
        validate::validate(&parts).map_err(ModuleError::BadCode)?;
        Ok(Self {
            parts,
            bytes: input.to_vec(),
            hash: hash(input),
        })
    }

    /// Builds a module from its parts. The parts are encoded and the result
    /// is validated exactly as [`Module::decode`] validates a file, so the
    /// same errors are reported.
    pub fn from_parts(parts: &ModuleParts, max_bytes: usize) -> Result<Self, ModuleError> {
        let bytes = encode_parts(parts, max_bytes)?;
        Self::decode(&bytes, max_bytes)
    }

    /// The module's tables.
    #[must_use]
    pub fn parts(&self) -> &ModuleParts {
        &self.parts
    }

    /// The module file.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The module's identity: the SHA-256 of its file (contract 03 §3).
    #[must_use]
    pub fn hash(&self) -> &[u8; HASH_BYTES] {
        &self.hash
    }

    /// The identity as 64 lowercase hexadecimal digits.
    #[must_use]
    pub fn hash_hex(&self) -> String {
        let mut text = String::with_capacity(2 * HASH_BYTES);
        for byte in self.hash {
            // Writing to a String cannot fail.
            let _ = write!(text, "{byte:02x}");
        }
        text
    }

    /// The module's name.
    #[must_use]
    pub fn name(&self) -> &str {
        usize::try_from(self.parts.name)
            .ok()
            .and_then(|index| self.parts.atoms.get(index))
            .map_or("", Atom::as_str)
    }
}

/// The SHA-256 of a module file.
#[must_use]
pub fn hash(bytes: &[u8]) -> [u8; HASH_BYTES] {
    Sha256::digest(bytes).into()
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

fn put_count(out: &mut Vec<u8>, count: usize) {
    wire::write_uleb(out, count as u64);
}

fn put_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    put_count(out, payload.len());
    out.extend_from_slice(payload);
}

/// Writes `parts` as a module file without judging them, except that
/// constants must be encodable and nothing may pass `max_bytes`.
fn encode_parts(parts: &ModuleParts, max_bytes: usize) -> Result<Vec<u8>, ModuleError> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.push(FORMAT_VERSION);
    let mut payload = Vec::new();

    put_count(&mut payload, parts.atoms.len());
    for atom in &parts.atoms {
        let name = atom.as_str().as_bytes();
        // An Atom is at most 255 bytes long by construction.
        payload.push(u8::try_from(name.len()).map_err(|_| ModuleError::BadAtom)?);
        payload.extend_from_slice(name);
    }
    put_section(&mut out, SECTION_ATOMS, &payload);

    payload.clear();
    wire::write_uleb(&mut payload, u64::from(parts.name));
    wire::write_uleb(&mut payload, u64::from(parts.abi_version));
    payload.push(0);
    put_section(&mut out, SECTION_META, &payload);

    payload.clear();
    put_count(&mut payload, parts.constants.len());
    let mut encoded = Vec::new();
    for constant in &parts.constants {
        encoded.clear();
        rtf::encode_term(constant, Context::Constant, max_bytes, &mut encoded).map_err(
            |error| match error {
                rtf::EncodeError::ForbiddenType => ModuleError::BadConstant,
                rtf::EncodeError::TooLarge => ModuleError::TooLarge,
            },
        )?;
        put_count(&mut payload, encoded.len());
        payload.extend_from_slice(&encoded);
        if payload.len() > max_bytes {
            return Err(ModuleError::TooLarge);
        }
    }
    put_section(&mut out, SECTION_CONSTANTS, &payload);

    payload.clear();
    put_count(&mut payload, parts.imports.len());
    for import in &parts.imports {
        wire::write_uleb(&mut payload, u64::from(import.module));
        wire::write_uleb(&mut payload, u64::from(import.function));
        payload.push(import.arity);
    }
    put_section(&mut out, SECTION_IMPORTS, &payload);

    payload.clear();
    put_count(&mut payload, parts.host_calls.len());
    for name in &parts.host_calls {
        wire::write_uleb(&mut payload, u64::from(*name));
    }
    put_section(&mut out, SECTION_HOST_CALLS, &payload);

    payload.clear();
    put_count(&mut payload, parts.functions.len());
    for function in &parts.functions {
        wire::write_uleb(&mut payload, u64::from(function.name));
        payload.push(function.arity);
        payload.push(if function.exported { FLAG_EXPORTED } else { 0 });
        wire::write_uleb(&mut payload, u64::from(function.locals));
        wire::write_uleb(&mut payload, u64::from(function.max_stack));
    }
    put_section(&mut out, SECTION_FUNCTIONS, &payload);

    payload.clear();
    put_count(&mut payload, parts.functions.len());
    for function in &parts.functions {
        put_count(&mut payload, function.code.len());
        payload.extend_from_slice(&function.code);
        put_count(&mut payload, function.handlers.len());
        for handler in &function.handlers {
            wire::write_uleb(&mut payload, u64::from(handler.start));
            wire::write_uleb(&mut payload, u64::from(handler.end));
            wire::write_uleb(&mut payload, u64::from(handler.target));
        }
    }
    put_section(&mut out, SECTION_CODE, &payload);

    if let Some(debug) = &parts.debug {
        put_section(&mut out, SECTION_DEBUG, debug);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// A reader confined to one section's payload. Running out of bytes here is
/// `bad_section_length`, never `truncated` (contract 03 §6 step 5).
struct Payload<'a>(Reader<'a>);

fn inside(error: ReadError) -> ModuleError {
    match error {
        ReadError::Truncated => ModuleError::BadSectionLength,
        ReadError::NonCanonical => ModuleError::NonCanonical,
        ReadError::OutOfRange => ModuleError::OutOfRange,
    }
}

impl<'a> Payload<'a> {
    fn u8(&mut self) -> Result<u8, ModuleError> {
        self.0.u8().map_err(inside)
    }

    fn uleb(&mut self) -> Result<u32, ModuleError> {
        self.0.uleb32().map_err(inside)
    }

    fn bytes(&mut self, len: u32) -> Result<&'a [u8], ModuleError> {
        let len = usize::try_from(len).map_err(|_| ModuleError::BadSectionLength)?;
        self.0.bytes(len).map_err(inside)
    }

    /// Reads a table count, limited to `limit` entries of at least
    /// `min_entry_bytes` each. The count is checked against the bytes that
    /// remain before anything is reserved for it.
    fn count(&mut self, limit: u32, min_entry_bytes: u64) -> Result<usize, ModuleError> {
        let count = self.uleb()?;
        if count > limit {
            return Err(ModuleError::OutOfRange);
        }
        if u64::from(count) * min_entry_bytes > self.0.remaining() as u64 {
            return Err(ModuleError::BadSectionLength);
        }
        usize::try_from(count).map_err(|_| ModuleError::BadSectionLength)
    }

    /// Reads an index into a table of `len` entries.
    fn index(&mut self, len: usize) -> Result<u32, ModuleError> {
        let index = self.uleb()?;
        match usize::try_from(index) {
            Ok(i) if i < len => Ok(index),
            _ => Err(ModuleError::BadIndex),
        }
    }

    fn finish(self) -> Result<(), ModuleError> {
        if self.0.remaining() == 0 {
            Ok(())
        } else {
            Err(ModuleError::BadSectionLength)
        }
    }
}

fn header(error: ReadError) -> ModuleError {
    match error {
        ReadError::Truncated => ModuleError::Truncated,
        ReadError::NonCanonical => ModuleError::NonCanonical,
        ReadError::OutOfRange => ModuleError::OutOfRange,
    }
}

fn decode_parts(input: &[u8]) -> Result<ModuleParts, ModuleError> {
    // First violation in file order: a wrong magic byte that is present is
    // reported before the file being too short to hold the rest.
    if input
        .iter()
        .zip(MAGIC)
        .any(|(byte, expected)| *byte != expected)
    {
        return Err(ModuleError::BadMagic);
    }
    let mut reader = Reader::new(input);
    reader.bytes(MAGIC.len()).map_err(header)?;
    if reader.u8().map_err(header)? != FORMAT_VERSION {
        return Err(ModuleError::BadVersion);
    }

    let mut parts = ModuleParts::default();
    // The id of the last section read. Ids 1–7 are required, in order.
    let mut previous = 0u8;
    loop {
        if reader.remaining() == 0 {
            if previous < SECTION_CODE {
                return Err(ModuleError::BadSection);
            }
            return Ok(parts);
        }
        // Judged from the id byte alone, before the length is read. Every
        // section must directly follow the one before it, which rules out
        // unknown ids, repeats, disorder and skipped required sections.
        let id = reader.u8().map_err(header)?;
        if id != previous + 1 || id > SECTION_DEBUG {
            return Err(ModuleError::BadSection);
        }
        previous = id;
        let length = reader.uleb32().map_err(header)?;
        let length = usize::try_from(length).map_err(|_| ModuleError::Truncated)?;
        let mut payload = Payload(Reader::new(reader.bytes(length).map_err(header)?));
        match id {
            SECTION_ATOMS => parts.atoms = atoms(&mut payload)?,
            SECTION_META => (parts.name, parts.abi_version) = meta(&mut payload, &parts)?,
            SECTION_CONSTANTS => parts.constants = constants(&mut payload)?,
            SECTION_IMPORTS => parts.imports = imports(&mut payload, &parts)?,
            SECTION_HOST_CALLS => parts.host_calls = host_calls(&mut payload, &parts)?,
            SECTION_FUNCTIONS => parts.functions = functions(&mut payload, &parts)?,
            SECTION_CODE => code(&mut payload, &mut parts.functions)?,
            _ => {
                let rest = payload.0.remaining();
                parts.debug = Some(payload.0.bytes(rest).map_err(inside)?.to_vec());
            }
        }
        payload.finish()?;
    }
}

fn atoms(payload: &mut Payload<'_>) -> Result<Vec<Atom>, ModuleError> {
    let count = payload.count(MAX_COUNT, 2)?;
    let mut atoms: Vec<Atom> = Vec::with_capacity(count);
    for _ in 0..count {
        let len = payload.u8()?;
        if len == 0 {
            return Err(ModuleError::BadAtom);
        }
        let bytes = payload.bytes(u32::from(len))?;
        let name = core::str::from_utf8(bytes).map_err(|_| ModuleError::BadAtom)?;
        if atoms
            .last()
            .is_some_and(|last| last.as_str().as_bytes() >= bytes)
        {
            return Err(ModuleError::NotSorted);
        }
        atoms.push(Atom::new(name).ok_or(ModuleError::BadAtom)?);
    }
    Ok(atoms)
}

fn meta(payload: &mut Payload<'_>, parts: &ModuleParts) -> Result<(u32, u32), ModuleError> {
    let name = payload.index(parts.atoms.len())?;
    let abi_version = payload.uleb()?;
    if payload.u8()? != 0 {
        return Err(ModuleError::BadFlags);
    }
    Ok((name, abi_version))
}

fn constants(payload: &mut Payload<'_>) -> Result<Vec<Term>, ModuleError> {
    let count = payload.count(MAX_COUNT, 2)?;
    let mut constants = Vec::with_capacity(count);
    for _ in 0..count {
        let length = payload.uleb()?;
        let bytes = payload.bytes(length)?;
        let options = DecodeOptions::new(Context::Constant, bytes.len());
        let term = rtf::decode_term(bytes, &options).map_err(|_| ModuleError::BadConstant)?;
        constants.push(term);
    }
    Ok(constants)
}

fn imports(payload: &mut Payload<'_>, parts: &ModuleParts) -> Result<Vec<Import>, ModuleError> {
    let count = payload.count(MAX_COUNT, 3)?;
    let mut imports: Vec<Import> = Vec::with_capacity(count);
    for _ in 0..count {
        let module = payload.index(parts.atoms.len())?;
        let function = payload.index(parts.atoms.len())?;
        let import = Import {
            module,
            function,
            arity: payload.u8()?,
        };
        if imports.last().is_some_and(|last| *last >= import) {
            return Err(ModuleError::NotSorted);
        }
        imports.push(import);
    }
    Ok(imports)
}

fn host_calls(payload: &mut Payload<'_>, parts: &ModuleParts) -> Result<Vec<u32>, ModuleError> {
    let count = payload.count(MAX_COUNT, 1)?;
    let mut names: Vec<u32> = Vec::with_capacity(count);
    for _ in 0..count {
        let name = payload.index(parts.atoms.len())?;
        if names.last().is_some_and(|last| *last >= name) {
            return Err(ModuleError::NotSorted);
        }
        names.push(name);
    }
    Ok(names)
}

fn functions(payload: &mut Payload<'_>, parts: &ModuleParts) -> Result<Vec<Function>, ModuleError> {
    let count = payload.count(MAX_COUNT, 5)?;
    let mut functions: Vec<Function> = Vec::with_capacity(count);
    for _ in 0..count {
        let name = payload.index(parts.atoms.len())?;
        let arity = payload.u8()?;
        let flags = payload.u8()?;
        if flags & !FLAG_EXPORTED != 0 {
            return Err(ModuleError::BadFlags);
        }
        let locals = payload.uleb()?;
        if u64::from(arity) + u64::from(locals) > u64::from(MAX_COUNT) {
            return Err(ModuleError::OutOfRange);
        }
        let max_stack = payload.uleb()?;
        if max_stack > MAX_COUNT {
            return Err(ModuleError::OutOfRange);
        }
        if functions
            .last()
            .is_some_and(|last| (last.name, last.arity) >= (name, arity))
        {
            return Err(ModuleError::NotSorted);
        }
        functions.push(Function {
            name,
            arity,
            exported: flags & FLAG_EXPORTED != 0,
            locals,
            max_stack,
            code: Vec::new(),
            handlers: Vec::new(),
        });
    }
    Ok(functions)
}

fn code(payload: &mut Payload<'_>, functions: &mut [Function]) -> Result<(), ModuleError> {
    let count = payload.uleb()?;
    if usize::try_from(count).ok() != Some(functions.len()) {
        return Err(ModuleError::BadCount);
    }
    for function in functions {
        let code_length = payload.uleb()?;
        if code_length == 0 {
            return Err(ModuleError::OutOfRange);
        }
        function.code = payload.bytes(code_length)?.to_vec();
        let handler_count = payload.count(MAX_COUNT, 3)?;
        function.handlers = handlers(payload, handler_count, code_length)?;
    }
    Ok(())
}

/// Reads a handler table and checks the rules of contract 03 §2.7.
///
/// Handlers arrive innermost first, so every earlier handler is either
/// disjoint from a new one or inside it. `roots` holds the earlier handlers
/// that no later handler contains yet; they are pairwise disjoint, so a new
/// handler only has to be compared with the roots it touches, and each root
/// is absorbed at most once.
fn handlers(
    payload: &mut Payload<'_>,
    count: usize,
    code_length: u32,
) -> Result<Vec<Handler>, ModuleError> {
    let mut handlers = Vec::with_capacity(count);
    let mut roots: BTreeMap<u32, u32> = BTreeMap::new();
    let mut absorbed = Vec::new();
    for _ in 0..count {
        let start = payload.uleb()?;
        let end = payload.uleb()?;
        let target = payload.uleb()?;
        if start >= end || end > code_length || target >= code_length {
            return Err(ModuleError::BadHandler);
        }
        absorbed.clear();
        for (&root_start, &root_end) in roots.range(..end).rev() {
            if root_end <= start {
                break;
            }
            // The ranges overlap, so the earlier one must lie inside the
            // new one and must not be the same range.
            let inside = start <= root_start && root_end <= end;
            let same = start == root_start && root_end == end;
            if !inside || same {
                return Err(ModuleError::BadHandler);
            }
            absorbed.push(root_start);
        }
        for root_start in &absorbed {
            roots.remove(root_start);
        }
        roots.insert(start, end);
        handlers.push(Handler { start, end, target });
    }
    Ok(handlers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = DEFAULT_MAX_MODULE_BYTES;

    /// The smallest module of contract 03 §7.
    const SMALLEST: [u8; 30] = [
        0x52, 0x41, 0x56, 0x4D, // magic
        0x01, // format version
        0x01, 0x03, 0x01, 0x01, 0x6D, // Atoms: "m"
        0x02, 0x03, 0x00, 0x01, 0x00, // Meta
        0x03, 0x01, 0x00, // Constants
        0x04, 0x01, 0x00, // Imports
        0x05, 0x01, 0x00, // Host calls
        0x06, 0x01, 0x00, // Functions
        0x07, 0x01, 0x00, // Code
    ];

    fn decode(bytes: &[u8]) -> Result<Module, ModuleError> {
        Module::decode(bytes, LIMIT)
    }

    fn atom(name: &str) -> Atom {
        Atom::new(name).expect("valid atom")
    }

    /// `SMALLEST` with the payload of one section replaced.
    fn with_section(id: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = SMALLEST[..5].to_vec();
        let mut reader = Reader::new(&SMALLEST[5..]);
        while reader.remaining() > 0 {
            let section = reader.u8().expect("id");
            let length = reader.uleb32().expect("length") as usize;
            let original = reader.bytes(length).expect("payload");
            put_section(
                &mut out,
                section,
                if section == id { payload } else { original },
            );
        }
        out
    }

    fn function(name: u32, arity: u8, code: &[u8], handlers: &[(u32, u32, u32)]) -> Function {
        Function {
            name,
            arity,
            exported: true,
            locals: 1,
            max_stack: 2,
            code: code.to_vec(),
            handlers: handlers
                .iter()
                .map(|&(start, end, target)| Handler { start, end, target })
                .collect(),
        }
    }

    fn sample() -> ModuleParts {
        ModuleParts {
            atoms: alloc::vec![atom("add"), atom("clock.now"), atom("lists"), atom("m")],
            name: 3,
            abi_version: 1,
            constants: alloc::vec![
                Term::Integer(-7),
                Term::list(alloc::vec![Term::atom("ok").expect("atom"), Term::Nil]),
            ],
            imports: alloc::vec![Import {
                module: 2,
                function: 0,
                arity: 2
            }],
            host_calls: alloc::vec![1],
            functions: alloc::vec![
                // NIL POP NIL RETURN, and a handler target: POP RETURN.
                function(
                    0,
                    1,
                    &[0x01, 0x06, 0x01, 0x69, 0x06, 0x69],
                    &[(0, 1, 4), (0, 2, 4)]
                ),
                function(0, 2, &[0x01, 0x69], &[]),
            ],
            debug: Some(alloc::vec![0xDE, 0xAD]),
        }
    }

    #[test]
    fn the_smallest_module_is_accepted() {
        let module = decode(&SMALLEST).expect("valid module");
        assert_eq!(module.name(), "m");
        assert_eq!(module.parts().abi_version, 1);
        assert!(module.parts().functions.is_empty());
        assert_eq!(module.as_bytes(), SMALLEST);
        assert_eq!(
            module.hash_hex(),
            "8c4fc354de0fa37e288263198cf9fcb9db9b76c460021a2c973e5a8c480c19a5"
        );
    }

    #[test]
    fn every_truncation_of_the_smallest_module_is_rejected() {
        for len in 0..SMALLEST.len() {
            let error = decode(&SMALLEST[..len]).expect_err("truncated module");
            // Lengths at which the file ends exactly between two sections:
            // a required section is missing. Anywhere else the file ends
            // inside the magic, the version, a section header or a payload.
            let between_sections = [5, 10, 15, 18, 21, 24, 27].contains(&len);
            let expected = if between_sections {
                ModuleError::BadSection
            } else {
                ModuleError::Truncated
            };
            assert_eq!(error, expected, "length {len}");
        }
    }

    #[test]
    fn parts_round_trip() {
        let module = Module::from_parts(&sample(), LIMIT).expect("valid parts");
        assert_eq!(module.parts(), &sample());
        let again = decode(module.as_bytes()).expect("own bytes");
        assert_eq!(again, module);
        assert_eq!(module.name(), "m");
    }

    #[test]
    fn identity_covers_every_byte() {
        let with_debug = Module::from_parts(&sample(), LIMIT).expect("module");
        let mut stripped = sample();
        stripped.debug = None;
        let without_debug = Module::from_parts(&stripped, LIMIT).expect("module");
        assert_ne!(with_debug.hash(), without_debug.hash());
        assert_eq!(with_debug.hash(), &hash(with_debug.as_bytes()));
    }

    #[test]
    fn header_errors() {
        assert_eq!(decode(b"RAVX\x01").err(), Some(ModuleError::BadMagic));
        // A wrong byte that is present wins over the file being short.
        assert_eq!(decode(b"X").err(), Some(ModuleError::BadMagic));
        assert_eq!(decode(b"RA").err(), Some(ModuleError::Truncated));
        assert_eq!(decode(b"RAVM\x02").err(), Some(ModuleError::BadVersion));
        assert_eq!(
            Module::decode(&SMALLEST, 29).err(),
            Some(ModuleError::TooLarge)
        );
        // Too large is decided before the magic is looked at.
        assert_eq!(
            Module::decode(b"XXXX", 3).err(),
            Some(ModuleError::TooLarge)
        );
    }

    #[test]
    fn section_order_is_fixed() {
        let append = |extra: &[u8]| {
            let mut bytes = SMALLEST.to_vec();
            bytes.extend_from_slice(extra);
            decode(&bytes).err()
        };
        // An empty Debug section is valid; anything after it is not.
        assert_eq!(append(&[0x08, 0x00]), None);
        assert_eq!(
            append(&[0x08, 0x00, 0x08, 0x00]),
            Some(ModuleError::BadSection)
        );
        // An invalid id is judged before its missing length.
        assert_eq!(append(&[0x09]), Some(ModuleError::BadSection));
        assert_eq!(append(&[0xFF, 0x00]), Some(ModuleError::BadSection));
        assert_eq!(append(&[0x07, 0x01, 0x00]), Some(ModuleError::BadSection));
        // A valid id with no length is a truncated file.
        assert_eq!(append(&[0x08]), Some(ModuleError::Truncated));
        assert_eq!(append(&[0x08, 0x05, 0x00]), Some(ModuleError::Truncated));
        assert_eq!(append(&[0x08, 0x80, 0x00]), Some(ModuleError::NonCanonical));
        // A lone `03` after Atoms skips Meta.
        assert_eq!(
            decode(&[&SMALLEST[..10], &[0x03]].concat()).err(),
            Some(ModuleError::BadSection)
        );
        // Starting with Meta skips Atoms.
        assert_eq!(
            decode(b"RAVM\x01\x02\x00").err(),
            Some(ModuleError::BadSection)
        );
    }

    #[test]
    fn a_payload_must_fill_its_length_exactly() {
        // The contract's example: Constants with no room for its count.
        assert_eq!(
            decode(&with_section(3, &[])).err(),
            Some(ModuleError::BadSectionLength)
        );
        // Bytes left over.
        assert_eq!(
            decode(&with_section(3, &[0, 0])).err(),
            Some(ModuleError::BadSectionLength)
        );
        // A count that cannot fit in the payload.
        assert_eq!(
            decode(&with_section(4, &[5])).err(),
            Some(ModuleError::BadSectionLength)
        );
        assert_eq!(
            decode(&with_section(1, &[1, 3, b'm'])).err(),
            Some(ModuleError::BadSectionLength)
        );
    }

    #[test]
    fn atoms_are_checked() {
        let atoms = |payload: &[u8]| decode(&with_section(1, payload)).err();
        assert_eq!(atoms(&[1, 0, 0]), Some(ModuleError::BadAtom));
        assert_eq!(atoms(&[1, 1, 0xFF]), Some(ModuleError::BadAtom));
        assert_eq!(atoms(&[2, 1, b'b', 1, b'a']), Some(ModuleError::NotSorted));
        assert_eq!(atoms(&[2, 1, b'a', 1, b'a']), Some(ModuleError::NotSorted));
        // A proper prefix comes first.
        assert_eq!(
            atoms(&[2, 2, b'a', b'b', 1, b'a']),
            Some(ModuleError::NotSorted)
        );
        assert_eq!(atoms(&[2, 1, b'a', 2, b'a', b'b']), None);
        assert_eq!(atoms(&[0x80, 0x80, 0x04]), Some(ModuleError::OutOfRange));
        assert_eq!(atoms(&[0x81, 0x00]), Some(ModuleError::NonCanonical));
        // A count that the payload cannot hold is refused before an entry is read.
        assert_eq!(
            atoms(&[3, 1, b'b', 1, b'a']),
            Some(ModuleError::BadSectionLength)
        );
        // 65,535 entries is the most a table has.
        let mut most = alloc::vec![0xFF, 0xFF, 0x03];
        for index in 0..MAX_COUNT {
            most.push(5);
            most.extend_from_slice(alloc::format!("{index:05}").as_bytes());
        }
        assert_eq!(atoms(&most), None);
    }

    #[test]
    fn meta_is_checked() {
        let meta = |payload: &[u8]| decode(&with_section(2, payload)).err();
        assert_eq!(meta(&[1, 1, 0]), Some(ModuleError::BadIndex));
        assert_eq!(meta(&[0, 1, 1]), Some(ModuleError::BadFlags));
        assert_eq!(meta(&[0, 7, 0]), None);
    }

    #[test]
    fn constants_are_plain_canonical_terms() {
        let constants = |payload: &[u8]| decode(&with_section(3, payload)).err();
        assert_eq!(constants(&[1, 2, 0x01, 0x02]), None);
        // A Pid is not plain data.
        assert_eq!(
            constants(&[1, 3, 0x05, 0x01, 0x01]),
            Some(ModuleError::BadConstant)
        );
        // The term is shorter than its declared length.
        assert_eq!(
            constants(&[1, 3, 0x01, 0x02, 0x09]),
            Some(ModuleError::BadConstant)
        );
        assert_eq!(constants(&[1, 1, 0x00]), Some(ModuleError::BadConstant));
        // The declared length runs past the payload.
        assert_eq!(
            constants(&[1, 9, 0x01, 0x02]),
            Some(ModuleError::BadSectionLength)
        );
    }

    #[test]
    fn tables_are_checked() {
        let mut parts = sample();
        parts.imports = alloc::vec![Import {
            module: 9,
            function: 0,
            arity: 0
        }];
        assert_eq!(
            Module::from_parts(&parts, LIMIT).err(),
            Some(ModuleError::BadIndex)
        );

        let mut parts = sample();
        let import = Import {
            module: 2,
            function: 0,
            arity: 2,
        };
        parts.imports = alloc::vec![import, import];
        assert_eq!(
            Module::from_parts(&parts, LIMIT).err(),
            Some(ModuleError::NotSorted)
        );

        let mut parts = sample();
        parts.host_calls = alloc::vec![1, 0];
        assert_eq!(
            Module::from_parts(&parts, LIMIT).err(),
            Some(ModuleError::NotSorted)
        );

        let mut parts = sample();
        parts.functions.swap(0, 1);
        assert_eq!(
            Module::from_parts(&parts, LIMIT).err(),
            Some(ModuleError::NotSorted)
        );

        let mut parts = sample();
        parts.functions[0].locals = 65_535;
        assert_eq!(
            Module::from_parts(&parts, LIMIT).err(),
            Some(ModuleError::OutOfRange)
        );
        parts.functions[0].locals = 65_534;
        assert!(Module::from_parts(&parts, LIMIT).is_ok());

        let mut parts = sample();
        parts.functions[0].max_stack = 65_536;
        assert_eq!(
            Module::from_parts(&parts, LIMIT).err(),
            Some(ModuleError::OutOfRange)
        );
        parts.functions[0].max_stack = 65_535;
        assert!(Module::from_parts(&parts, LIMIT).is_ok());

        let mut parts = sample();
        parts.functions[1].code.clear();
        assert_eq!(
            Module::from_parts(&parts, LIMIT).err(),
            Some(ModuleError::OutOfRange)
        );

        let mut parts = sample();
        parts
            .constants
            .push(Term::Pid(crate::term::Id::new(1, 1).expect("serial")));
        assert_eq!(
            Module::from_parts(&parts, LIMIT).err(),
            Some(ModuleError::BadConstant)
        );
    }

    #[test]
    fn function_flags_and_code_count_are_checked() {
        // One function: name atom 0, arity 0, flags 2 (reserved bit).
        let bad_flags = with_section(6, &[1, 0, 0, 2, 0, 0]);
        assert_eq!(decode(&bad_flags).err(), Some(ModuleError::BadFlags));
        // One function declared, no body.
        let no_body = with_section(6, &[1, 0, 0, 1, 0, 0]);
        assert_eq!(decode(&no_body).err(), Some(ModuleError::BadCount));
        // A body without a function.
        let no_function = with_section(7, &[1, 1, 0x69, 0]);
        assert_eq!(decode(&no_function).err(), Some(ModuleError::BadCount));
    }

    #[test]
    fn handler_rules() {
        // Structure only: these bodies are not valid code.
        let check = |handlers: &[(u32, u32, u32)]| {
            let mut parts = sample();
            parts.functions[0] = function(0, 1, &[0; 10], handlers);
            encode_parts(&parts, LIMIT)
                .and_then(|bytes| ModuleParts::decode(&bytes, LIMIT))
                .err()
        };
        let bad = Some(ModuleError::BadHandler);
        assert_eq!(check(&[(0, 10, 9)]), None);
        assert_eq!(check(&[(3, 3, 0)]), bad, "empty range");
        assert_eq!(check(&[(4, 3, 0)]), bad, "start after end");
        assert_eq!(check(&[(0, 11, 0)]), bad, "end past the code");
        assert_eq!(check(&[(0, 1, 10)]), bad, "target past the code");
        // Disjoint ranges in any order.
        assert_eq!(check(&[(5, 7, 0), (0, 5, 0), (7, 10, 0)]), None);
        // Inner before outer, at several depths.
        assert_eq!(
            check(&[(2, 3, 0), (5, 6, 0), (1, 7, 0), (8, 9, 0), (0, 10, 0)]),
            None
        );
        assert_eq!(
            check(&[(2, 3, 0), (2, 5, 0), (0, 5, 0)]),
            None,
            "shared edges"
        );
        assert_eq!(check(&[(0, 10, 0), (2, 3, 0)]), bad, "outer before inner");
        assert_eq!(
            check(&[(2, 3, 0), (0, 10, 0), (4, 5, 0)]),
            bad,
            "inner after its outer"
        );
        assert_eq!(check(&[(0, 5, 0), (3, 8, 0)]), bad, "partial overlap");
        assert_eq!(check(&[(3, 8, 0), (0, 5, 0)]), bad, "partial overlap");
        assert_eq!(check(&[(2, 4, 0), (2, 4, 1)]), bad, "same range");
        assert_eq!(
            check(&[(1, 2, 0), (3, 4, 0), (0, 3, 0)]),
            None,
            "touching is disjoint"
        );
        assert_eq!(
            check(&[(1, 2, 0), (3, 5, 0), (0, 4, 0)]),
            bad,
            "cuts a later sibling"
        );
    }

    #[test]
    fn code_is_validated_after_structure() {
        let mut parts = sample();
        // POP on an empty stack, in the second function.
        parts.functions[1].code = alloc::vec![0x06, 0x69];
        let bytes = encode_parts(&parts, LIMIT).expect("encodable");
        assert!(ModuleParts::decode(&bytes, LIMIT).is_ok());
        let fault = CodeFault {
            function: 1,
            offset: 0,
            reason: crate::instr::CodeError::StackUnderflow,
        };
        assert_eq!(decode(&bytes).err(), Some(ModuleError::BadCode(fault)));
        assert_eq!(
            alloc::format!("{}", ModuleError::BadCode(fault)),
            "bad_code"
        );
    }

    #[test]
    fn oversized_parts_are_too_large() {
        let mut parts = sample();
        parts.debug = Some(alloc::vec![0; 64]);
        assert_eq!(
            Module::from_parts(&parts, 64).err(),
            Some(ModuleError::TooLarge)
        );
    }

    #[test]
    fn constants_past_the_limit_end_the_encoding_where_they_pass_it() {
        // A large constant, then one that a module may not hold: which of
        // the two is reported says where the encoding ended.
        let large = Term::list(alloc::vec![Term::Nil; 100]);
        let mut encoded = Vec::new();
        rtf::encode_term(&large, Context::Constant, LIMIT, &mut encoded).expect("constant");
        // The count of two, the length of the first constant and its bytes.
        let payload = 1 + wire::uleb(encoded.len() as u64).1 + encoded.len();
        let mut parts = sample();
        parts.constants = alloc::vec![
            large,
            Term::Pid(crate::term::Id::new(1, 1).expect("serial"))
        ];
        // Exactly at the limit is not past it, so the second one is reached.
        assert_eq!(
            encode_parts(&parts, payload).err(),
            Some(ModuleError::BadConstant)
        );
        assert_eq!(
            encode_parts(&parts, payload - 1).err(),
            Some(ModuleError::TooLarge)
        );
    }
}
