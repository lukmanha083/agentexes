//! RASM: the text form of a module (`docs/ravm/rasm.md`).
//!
//! [`assemble`] turns text into a validated [`Module`]; [`disassemble`]
//! turns a module back into text. Assembling the disassembly of a module
//! gives the same bytes, so the text form loses nothing.
//!
//! Names stand in for every index: atoms, functions, imports and host calls
//! are written by name and code offsets as labels. The assembler sorts the
//! tables as the module format requires and works out the indices.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use crate::instr::{Args, CodeError, Instr, Layout, Opcode};
use crate::module::{Function, Handler, Import, Module, ModuleError, ModuleParts};
use crate::term::{Atom, Term, is_plain_atom_char, write_atom};
use crate::wire::Reader;

/// Why text could not be assembled.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {kind}")]
pub struct AsmError {
    /// The line the error was found on, counted from 1. Line 0 means the
    /// module as a whole.
    pub line: usize,
    /// What is wrong.
    pub kind: AsmErrorKind,
}

/// What is wrong with a line or with the module.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AsmErrorKind {
    /// The text does not follow the grammar.
    #[error("{0}")]
    Syntax(&'static str),
    /// Something is named that is not defined.
    #[error("undefined {0}")]
    Undefined(&'static str),
    /// Something is defined twice.
    #[error("duplicate {0}")]
    Duplicate(&'static str),
    /// An instruction's operands break a rule of contract 04.
    #[error("{0}")]
    Code(CodeError),
    /// The assembled module was rejected by validation.
    #[error("{0}")]
    Module(ModuleError),
}

use AsmErrorKind::{Duplicate, Syntax, Undefined};

// ---------------------------------------------------------------------------
// Scanning one line
// ---------------------------------------------------------------------------

struct Scanner<'a> {
    rest: &'a str,
}

impl<'a> Scanner<'a> {
    fn skip_space(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\r']);
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_space();
        self.rest.chars().next()
    }

    /// Whether nothing but a comment is left.
    fn at_end(&mut self) -> bool {
        matches!(self.peek(), None | Some(';'))
    }

    fn end(&mut self) -> Result<(), AsmErrorKind> {
        if self.at_end() {
            Ok(())
        } else {
            Err(Syntax("unexpected text at the end of the line"))
        }
    }

    fn eat(&mut self, token: &str) -> bool {
        self.skip_space();
        match self.rest.strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, token: &str, message: &'static str) -> Result<(), AsmErrorKind> {
        if self.eat(token) {
            Ok(())
        } else {
            Err(Syntax(message))
        }
    }

    /// Takes the longest run of characters accepted by `accept`.
    fn run(&mut self, accept: impl Fn(char) -> bool) -> &'a str {
        self.skip_space();
        let end = self.rest.find(|c| !accept(c)).unwrap_or(self.rest.len());
        let (run, rest) = self.rest.split_at(end);
        self.rest = rest;
        run
    }

    /// A keyword, instruction name or label name.
    fn word(&mut self) -> &'a str {
        self.run(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// Takes `keyword` if it is the next whole word.
    fn keyword(&mut self, keyword: &str) -> bool {
        let before = self.rest;
        if self.word() == keyword {
            true
        } else {
            self.rest = before;
            false
        }
    }

    fn unsigned<T: core::str::FromStr>(&mut self) -> Result<T, AsmErrorKind> {
        self.run(|c| c.is_ascii_digit())
            .parse()
            .map_err(|_| Syntax("expected a number in range"))
    }

    fn integer(&mut self) -> Result<i64, AsmErrorKind> {
        self.skip_space();
        let end = self
            .rest
            .char_indices()
            .find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && c == '-')))
            .map_or(self.rest.len(), |(i, _)| i);
        let (digits, rest) = self.rest.split_at(end);
        self.rest = rest;
        digits
            .parse()
            .map_err(|_| Syntax("expected an integer in range"))
    }

    fn label(&mut self) -> Result<String, AsmErrorKind> {
        self.expect("@", "expected a label, written @name")?;
        let name = self.word();
        if name.is_empty() {
            Err(Syntax("expected a label name"))
        } else {
            Ok(name.into())
        }
    }

    /// An atom name: bare or in single quotes.
    fn atom(&mut self) -> Result<String, AsmErrorKind> {
        const BAD: AsmErrorKind = Syntax("expected an atom of 1 to 255 bytes");
        let name = if self.eat("'") {
            self.quoted()?
        } else {
            if !self.peek().is_some_and(|c| c.is_ascii_lowercase()) {
                return Err(BAD);
            }
            String::from(self.run(is_plain_atom_char))
        };
        if Atom::new(&name).is_some() {
            Ok(name)
        } else {
            Err(BAD)
        }
    }

    /// The rest of a quoted atom, after the opening quote.
    fn quoted(&mut self) -> Result<String, AsmErrorKind> {
        const OPEN: AsmErrorKind = Syntax("unterminated quoted atom");
        const ESCAPE: AsmErrorKind = Syntax("unknown escape in a quoted atom");
        let mut name = String::new();
        let mut chars = self.rest.chars();
        loop {
            match chars.next().ok_or(OPEN)? {
                '\'' => break,
                '\\' => match chars.next().ok_or(OPEN)? {
                    'n' => name.push('\n'),
                    c @ ('\'' | '\\') => name.push(c),
                    'u' => {
                        if chars.next() != Some('{') {
                            return Err(ESCAPE);
                        }
                        let digits: String = chars.by_ref().take_while(|c| *c != '}').collect();
                        let code = u32::from_str_radix(&digits, 16).map_err(|_| ESCAPE)?;
                        name.push(char::from_u32(code).ok_or(ESCAPE)?);
                    }
                    _ => return Err(ESCAPE),
                },
                c => name.push(c),
            }
        }
        self.rest = chars.as_str();
        Ok(name)
    }

    /// `name/arity`
    fn function(&mut self) -> Result<(String, u8), AsmErrorKind> {
        let name = self.atom()?;
        self.expect("/", "expected /arity after the function name")?;
        Ok((name, self.unsigned()?))
    }

    /// `module:name/arity`
    fn import(&mut self) -> Result<(String, String, u8), AsmErrorKind> {
        let module = self.atom()?;
        self.expect(":", "expected module:function/arity")?;
        let (function, arity) = self.function()?;
        Ok((module, function, arity))
    }

    /// A constant term in Erlang-like notation. Uses an explicit stack, so
    /// nesting depth is limited only by the length of the line.
    fn term(&mut self) -> Result<Term, AsmErrorKind> {
        enum Open {
            Tuple(Vec<Term>),
            List(Vec<Term>),
            Map(Vec<(Term, Term)>, Option<Term>),
        }
        const SEPARATOR: AsmErrorKind = Syntax("expected , or the end of the collection");
        let mut open: Vec<Open> = Vec::new();
        loop {
            // A value starts here, unless a collection closes at once.
            let mut value = if self.eat("{") {
                open.push(Open::Tuple(Vec::new()));
                if !self.eat("}") {
                    continue;
                }
                None
            } else if self.eat("[") {
                open.push(Open::List(Vec::new()));
                if !self.eat("]") {
                    continue;
                }
                None
            } else if self.eat("#{") {
                open.push(Open::Map(Vec::new(), None));
                if !self.eat("}") {
                    continue;
                }
                None
            } else if self.eat("<<") {
                Some(self.binary()?)
            } else if self.peek().is_some_and(|c| c.is_ascii_digit() || c == '-') {
                Some(self.number()?)
            } else {
                let name = self.atom().map_err(|_| Syntax("expected a term"))?;
                Some(Term::atom(&name).ok_or(Syntax("expected a term"))?)
            };
            // Attach the value to what is open; closing a collection gives
            // a new value to attach in turn.
            loop {
                let term = match value.take() {
                    Some(term) => term,
                    None => match open.pop() {
                        Some(Open::Tuple(items)) => {
                            Term::tuple(items).ok_or(Syntax("tuple too large"))?
                        }
                        Some(Open::List(items)) => Term::list(items),
                        Some(Open::Map(pairs, None)) => {
                            Term::map(pairs).ok_or(Syntax("duplicate map key"))?
                        }
                        Some(Open::Map(_, Some(_))) | None => return Err(SEPARATOR),
                    },
                };
                match open.last_mut() {
                    None => return Ok(term),
                    Some(Open::Tuple(items)) => {
                        items.push(term);
                        if self.eat("}") {
                            continue;
                        }
                    }
                    Some(Open::List(items)) => {
                        items.push(term);
                        if self.eat("]") {
                            continue;
                        }
                    }
                    Some(Open::Map(pairs, key)) => match key.take() {
                        None => {
                            *key = Some(term);
                            self.expect("=>", "expected => after a map key")?;
                            break;
                        }
                        Some(key) => {
                            pairs.push((key, term));
                            if self.eat("}") {
                                continue;
                            }
                        }
                    },
                }
                self.expect(",", "expected , or the end of the collection")?;
                break;
            }
        }
    }

    /// The rest of a binary, after `<<`.
    fn binary(&mut self) -> Result<Term, AsmErrorKind> {
        let mut bytes = Vec::new();
        if !self.eat(">>") {
            loop {
                bytes.push(self.unsigned::<u8>()?);
                if self.eat(">>") {
                    break;
                }
                self.expect(",", "expected , or >> in a binary")?;
            }
        }
        Term::binary(bytes).ok_or(Syntax("binary too large"))
    }

    fn number(&mut self) -> Result<Term, AsmErrorKind> {
        const BAD: AsmErrorKind = Syntax("expected a number in range");
        let text = self.run(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'));
        if text.contains(['.', 'e', 'E']) {
            Term::float(text.parse().map_err(|_| BAD)?).ok_or(BAD)
        } else {
            text.parse().map(Term::Integer).map_err(|_| BAD)
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// The operands of an instruction, as written.
enum Operands {
    None,
    Number(u32),
    Int(i64),
    Atom(String),
    Function(String, u8),
    Import(String, String, u8),
    Label(String),
    Class(u8),
    NumberLabel(u32, String),
    FunctionNumber(String, u8, u32),
    HostNumber(String, u32),
    SwitchAtom(Vec<(String, String)>, String),
    SwitchInt(Vec<(i64, String)>, String),
}

enum Item {
    /// A label and, optionally, the offset the layout should start it at.
    Label(String, Option<u32>),
    Handler(String, String, String),
    Instr(Opcode, Operands),
}

struct FunctionSource {
    line: usize,
    exported: bool,
    locals: u32,
    max_stack: u32,
    items: Vec<(usize, Item)>,
}

#[derive(Default)]
struct Source {
    module: Option<(String, u32)>,
    atoms: BTreeSet<String>,
    constants: Vec<Term>,
    imports: BTreeSet<(String, String, u8)>,
    host_calls: BTreeSet<String>,
    functions: BTreeMap<(String, u8), FunctionSource>,
    debug: Option<Vec<u8>>,
}

fn operands(
    opcode: Opcode,
    scanner: &mut Scanner<'_>,
    slots: &BTreeMap<String, u32>,
) -> Result<Operands, AsmErrorKind> {
    Ok(match opcode.layout() {
        Layout::None => Operands::None,
        // A slot is a number, or a name the function has given it.
        Layout::Slot if scanner.peek().is_some_and(|c| !c.is_ascii_digit()) => {
            let name = scanner.word();
            Operands::Number(*slots.get(name).ok_or(Undefined("slot"))?)
        }
        Layout::Slot | Layout::Count | Layout::Const => Operands::Number(scanner.unsigned()?),
        Layout::Int => Operands::Int(scanner.integer()?),
        Layout::Atom => Operands::Atom(scanner.atom()?),
        Layout::Func => {
            let (name, arity) = scanner.function()?;
            Operands::Function(name, arity)
        }
        Layout::Import => {
            let (module, function, arity) = scanner.import()?;
            Operands::Import(module, function, arity)
        }
        Layout::Label => Operands::Label(scanner.label()?),
        Layout::Class => {
            let class = match scanner.word() {
                "error" => 0,
                "exit" => 1,
                "throw" => 2,
                _ => return Err(Syntax("expected error, exit or throw")),
            };
            Operands::Class(class)
        }
        Layout::CountLabel => {
            let count = scanner.unsigned()?;
            Operands::NumberLabel(count, scanner.label()?)
        }
        Layout::FuncCount => {
            let (name, arity) = scanner.function()?;
            Operands::FunctionNumber(name, arity, scanner.unsigned()?)
        }
        Layout::HostCount => {
            let name = scanner.atom()?;
            Operands::HostNumber(name, scanner.unsigned()?)
        }
        Layout::SwitchAtom => {
            let mut cases = Vec::new();
            while !scanner.eat("_") {
                let atom = scanner.atom()?;
                cases.push((atom, scanner.label()?));
                scanner.expect(",", "expected , between switch entries")?;
            }
            Operands::SwitchAtom(cases, scanner.label()?)
        }
        Layout::SwitchInt => {
            let mut cases = Vec::new();
            while !scanner.eat("_") {
                let value = scanner.integer()?;
                cases.push((value, scanner.label()?));
                scanner.expect(",", "expected , between switch entries")?;
            }
            Operands::SwitchInt(cases, scanner.label()?)
        }
    })
}

/// A line inside a function. Returns `None` for `end`. A `slots` line
/// adds its names to `slots` and is no item of the function.
fn function_line(
    scanner: &mut Scanner<'_>,
    slots: &mut BTreeMap<String, u32>,
) -> Result<Option<Option<Item>>, AsmErrorKind> {
    let word = scanner.word();
    if word.is_empty() {
        return Err(Syntax("expected an instruction, a label, handler or end"));
    }
    if scanner.eat(":") {
        let hint = if scanner.keyword("at") {
            Some(scanner.unsigned()?)
        } else {
            None
        };
        return Ok(Some(Some(Item::Label(word.into(), hint))));
    }
    Ok(Some(Some(match word {
        "end" => return Ok(None),
        "slots" => {
            while !scanner.at_end() {
                let name = scanner.word();
                if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
                    return Err(Syntax("expected the name of a slot"));
                }
                let slot = u32::try_from(slots.len()).map_err(|_| Syntax("too many slots"))?;
                if slots.insert(name.into(), slot).is_some() {
                    return Err(Duplicate("slot"));
                }
            }
            return Ok(Some(None));
        }
        "handler" => {
            let start = scanner.label()?;
            let end = scanner.label()?;
            Item::Handler(start, end, scanner.label()?)
        }
        name => {
            let opcode = Opcode::from_name(name).ok_or(Undefined("instruction"))?;
            Item::Instr(opcode, operands(opcode, scanner, slots)?)
        }
    })))
}

fn hex_bytes(text: &str) -> Result<Vec<u8>, AsmErrorKind> {
    const BAD: AsmErrorKind = Syntax("expected an even number of hexadecimal digits");
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return Err(BAD);
    }
    (0..text.len() / 2)
        .map(|i| {
            let pair = text.get(2 * i..2 * i + 2).ok_or(BAD)?;
            u8::from_str_radix(pair, 16).map_err(|_| BAD)
        })
        .collect()
}

fn parse(text: &str) -> Result<Source, AsmError> {
    let mut source = Source::default();
    // The function whose lines are being read.
    let mut current: Option<((String, u8), FunctionSource)> = None;
    // The names that function has given its slots.
    let mut slots: BTreeMap<String, u32> = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        let fail = |kind| AsmError {
            line: line_number,
            kind,
        };
        let mut scanner = Scanner { rest: line };
        if scanner.at_end() {
            continue;
        }
        if let Some((_, function)) = &mut current {
            match function_line(&mut scanner, &mut slots).map_err(fail)? {
                Some(Some(item)) => function.items.push((line_number, item)),
                Some(None) => {}
                None => {
                    slots.clear();
                    if let Some((key, function)) = current.take()
                        && source.functions.insert(key, function).is_some()
                    {
                        return Err(fail(Duplicate("function")));
                    }
                }
            }
            scanner.end().map_err(fail)?;
            continue;
        }
        (|| {
            match scanner.word() {
                "module" => {
                    let name = scanner.atom()?;
                    if !scanner.keyword("abi") {
                        return Err(Syntax("expected abi and the host ABI version"));
                    }
                    if source.module.replace((name, scanner.unsigned()?)).is_some() {
                        return Err(Duplicate("module line"));
                    }
                }
                "atom" => {
                    let name = scanner.atom()?;
                    source.atoms.insert(name);
                }
                "const" => source.constants.push(scanner.term()?),
                "import" => {
                    if !source.imports.insert(scanner.import()?) {
                        return Err(Duplicate("import"));
                    }
                }
                "host" => {
                    if !source.host_calls.insert(scanner.atom()?) {
                        return Err(Duplicate("host call"));
                    }
                }
                "debug" => {
                    let bytes = hex_bytes(scanner.run(|c| c.is_ascii_hexdigit()))?;
                    if source.debug.replace(bytes).is_some() {
                        return Err(Duplicate("debug line"));
                    }
                }
                "func" => {
                    let key = scanner.function()?;
                    let exported = scanner.keyword("export");
                    if !scanner.keyword("locals") {
                        return Err(Syntax("expected locals and the number of local slots"));
                    }
                    let locals = scanner.unsigned()?;
                    if !scanner.keyword("stack") {
                        return Err(Syntax("expected stack and the greatest stack height"));
                    }
                    let max_stack = scanner.unsigned()?;
                    let function = FunctionSource {
                        line: line_number,
                        exported,
                        locals,
                        max_stack,
                        items: Vec::new(),
                    };
                    current = Some((key, function));
                }
                _ => {
                    return Err(Syntax(
                        "expected module, atom, const, import, host, debug or func",
                    ));
                }
            }
            scanner.end()
        })()
        .map_err(fail)?;
    }
    if let Some((_, function)) = current {
        return Err(AsmError {
            line: function.line,
            kind: Syntax("function without end"),
        });
    }
    Ok(source)
}

// ---------------------------------------------------------------------------
// Assembling
// ---------------------------------------------------------------------------

/// The sorted tables of a module, as maps from name to index.
struct Tables {
    atoms: BTreeMap<String, u32>,
    imports: BTreeMap<(String, String, u8), u32>,
    host_calls: BTreeMap<String, u32>,
    functions: BTreeMap<(String, u8), u32>,
}

fn index_all<K: Ord + Clone>(keys: impl Iterator<Item = K>) -> BTreeMap<K, u32> {
    // More than u32::MAX entries cannot occur: the source would not fit in
    // memory. Validation rejects more than 65,535 anyway.
    keys.zip(0u32..).collect()
}

impl Tables {
    fn atom(&self, name: &str) -> u32 {
        // Every atom the source mentions was collected before the tables
        // were built.
        self.atoms.get(name).copied().unwrap_or(u32::MAX)
    }
}

/// Collects every name the source mentions, so that the tables are complete
/// before any index is handed out.
fn collect_names(source: &mut Source, module: &str) {
    let mut atoms = core::mem::take(&mut source.atoms);
    atoms.insert(module.into());
    for (key, function) in &source.functions {
        atoms.insert(key.0.clone());
        for (_, item) in &function.items {
            let Item::Instr(_, operands) = item else {
                continue;
            };
            match operands {
                Operands::Atom(name) => {
                    atoms.insert(name.clone());
                }
                Operands::SwitchAtom(cases, _) => {
                    atoms.extend(cases.iter().map(|(name, _)| name.clone()));
                }
                Operands::Import(module, function, arity) => {
                    source
                        .imports
                        .insert((module.clone(), function.clone(), *arity));
                }
                Operands::HostNumber(name, _) => {
                    source.host_calls.insert(name.clone());
                }
                _ => {}
            }
        }
    }
    for (module, function, _) in &source.imports {
        atoms.insert(module.clone());
        atoms.insert(function.clone());
    }
    atoms.extend(source.host_calls.iter().cloned());
    source.atoms = atoms;
}

/// Builds the instruction for `operands`, with `offset_of` giving the code
/// offset of a label.
fn build(
    opcode: Opcode,
    operands: &Operands,
    tables: &Tables,
    offset_of: &impl Fn(&str) -> Result<u32, AsmErrorKind>,
) -> Result<Instr, AsmErrorKind> {
    let function = |name: &str, arity: u8| {
        tables
            .functions
            .get(&(name.into(), arity))
            .copied()
            .ok_or(Undefined("function"))
    };
    let args = match operands {
        Operands::None => Args::None,
        Operands::Number(n) => Args::One(*n),
        Operands::Int(n) => Args::Int(*n),
        Operands::Atom(name) => Args::One(tables.atom(name)),
        Operands::Function(name, arity) => Args::One(function(name, *arity)?),
        Operands::Import(module, name, arity) => {
            let key = (module.clone(), name.clone(), *arity);
            Args::One(tables.imports.get(&key).copied().unwrap_or(u32::MAX))
        }
        Operands::Label(label) => Args::One(offset_of(label)?),
        Operands::Class(class) => Args::Class(*class),
        Operands::NumberLabel(n, label) => Args::Two(*n, offset_of(label)?),
        Operands::FunctionNumber(name, arity, n) => Args::Two(function(name, *arity)?, *n),
        Operands::HostNumber(name, n) => {
            Args::Two(tables.host_calls.get(name).copied().unwrap_or(u32::MAX), *n)
        }
        Operands::SwitchAtom(cases, default) => {
            let mut entries = Vec::with_capacity(cases.len());
            for (name, label) in cases {
                entries.push((tables.atom(name), offset_of(label)?));
            }
            entries.sort_by_key(|entry| entry.0);
            Args::SwitchAtom(entries, offset_of(default)?)
        }
        Operands::SwitchInt(cases, default) => {
            let mut entries = Vec::with_capacity(cases.len());
            for (value, label) in cases {
                entries.push((*value, offset_of(label)?));
            }
            entries.sort_by_key(|entry| entry.0);
            Args::SwitchInt(entries, offset_of(default)?)
        }
    };
    Instr::new(opcode, args).map_err(AsmErrorKind::Code)
}

/// A function body as it is encoded.
struct Body {
    code: Vec<u8>,
    handlers: Vec<Handler>,
    /// The offset and the line of each instruction.
    lines: Vec<(usize, usize)>,
}

/// How many times a body is laid out before the assembler gives up. A
/// layout that starts from 0 settles within a few rounds; only misleading
/// `at` hints can keep it moving.
const MAX_LAYOUT_ROUNDS: usize = 64;

/// Encodes a function body. A label's offset decides how many bytes an
/// operand that names it takes, which moves later labels, so the body is
/// laid out repeatedly until no label moves.
///
/// Without hints every label starts at 0 and offsets only grow from one
/// round to the next, which gives the smallest layout. A body can have other
/// consistent layouts, in which an operand is wider because its label is
/// further away because the operand is wider. An `at` hint starts a label at
/// a given offset, so that such a layout can be reproduced: a layout that is
/// consistent stays as it is.
///
/// Also gives the line of each instruction, in the order of their offsets.
fn layout(function: &FunctionSource, tables: &Tables) -> Result<Body, AsmError> {
    let mut labels: BTreeMap<&str, u32> = BTreeMap::new();
    for (line, item) in &function.items {
        if let Item::Label(name, hint) = item
            && labels.insert(name, hint.unwrap_or(0)).is_some()
        {
            return Err(AsmError {
                line: *line,
                kind: Duplicate("label"),
            });
        }
    }
    let mut code = Vec::new();
    let mut lines = Vec::new();
    let mut settled = false;
    for _ in 0..MAX_LAYOUT_ROUNDS {
        code.clear();
        lines.clear();
        let mut moved = false;
        for (line, item) in &function.items {
            let fail = |kind| AsmError { line: *line, kind };
            match item {
                Item::Label(name, _) => {
                    let offset = u32::try_from(code.len())
                        .map_err(|_| fail(Syntax("function too large")))?;
                    if let Some(known) = labels.get_mut(name.as_str())
                        && *known != offset
                    {
                        *known = offset;
                        moved = true;
                    }
                }
                Item::Instr(opcode, operands) => {
                    let offset_of =
                        |label: &str| labels.get(label).copied().ok_or(Undefined("label"));
                    lines.push((code.len(), *line));
                    build(*opcode, operands, tables, &offset_of)
                        .map_err(fail)?
                        .encode(&mut code);
                }
                Item::Handler(..) => {}
            }
        }
        if !moved {
            settled = true;
            break;
        }
    }
    if !settled {
        return Err(AsmError {
            line: function.line,
            kind: Syntax("label layout does not settle"),
        });
    }
    let mut handlers = Vec::new();
    for (line, item) in &function.items {
        if let Item::Handler(start, end, target) = item {
            let offset_of = |label: &String| {
                labels.get(label.as_str()).copied().ok_or(AsmError {
                    line: *line,
                    kind: Undefined("label"),
                })
            };
            handlers.push(Handler {
                start: offset_of(start)?,
                end: offset_of(end)?,
                target: offset_of(target)?,
            });
        }
    }
    Ok(Body {
        code,
        handlers,
        lines,
    })
}

/// Assembles RASM text into a module of at most `max_bytes` bytes. The
/// result has passed the same validation as a decoded module file.
pub fn assemble(text: &str, max_bytes: usize) -> Result<Module, AsmError> {
    let mut source = parse(text)?;
    let (module, abi_version) = source.module.take().ok_or(AsmError {
        line: 0,
        kind: Undefined("module line"),
    })?;
    collect_names(&mut source, &module);
    let tables = Tables {
        atoms: index_all(source.atoms.iter().cloned()),
        imports: index_all(source.imports.iter().cloned()),
        host_calls: index_all(source.host_calls.iter().cloned()),
        functions: index_all(source.functions.keys().cloned()),
    };

    let mut functions = Vec::with_capacity(source.functions.len());
    // Where the instructions of each function are in the text.
    let mut lines = Vec::with_capacity(source.functions.len());
    for ((name, arity), function) in &source.functions {
        let Body {
            code,
            handlers,
            lines: body,
        } = layout(function, &tables)?;
        lines.push((function.line, body));
        functions.push(Function {
            name: tables.atom(name),
            arity: *arity,
            exported: function.exported,
            locals: function.locals,
            max_stack: function.max_stack,
            code,
            handlers,
        });
    }
    let parts = ModuleParts {
        atoms: source
            .atoms
            .iter()
            .filter_map(|name| Atom::new(name))
            .collect(),
        name: tables.atom(&module),
        abi_version,
        constants: source.constants,
        imports: source
            .imports
            .iter()
            .map(|(module, function, arity)| Import {
                module: tables.atom(module),
                function: tables.atom(function),
                arity: *arity,
            })
            .collect(),
        host_calls: source
            .host_calls
            .iter()
            .map(|name| tables.atom(name))
            .collect(),
        functions,
        debug: source.debug,
    };
    Module::from_parts(&parts, max_bytes).map_err(|error| {
        // A fault in the code is at an instruction, or else in its
        // function; anything else is of the module as a whole.
        let line = match &error {
            ModuleError::BadCode(fault) => usize::try_from(fault.function)
                .ok()
                .and_then(|function| lines.get(function))
                .map_or(0, |(function, body)| {
                    body.iter()
                        .rev()
                        .find(|(offset, _)| {
                            u32::try_from(*offset).is_ok_and(|offset| offset <= fault.offset)
                        })
                        .map_or(*function, |(_, line)| *line)
                }),
            _ => 0,
        };
        AsmError {
            line,
            kind: AsmErrorKind::Module(error),
        }
    })
}

// ---------------------------------------------------------------------------
// Disassembling
// ---------------------------------------------------------------------------

struct Names<'a> {
    parts: &'a ModuleParts,
}

impl Names<'_> {
    fn atom(&self, index: u32) -> &str {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.parts.atoms.get(i))
            .map_or("?", Atom::as_str)
    }

    fn write_atom(&self, index: u32, out: &mut String) {
        // Writing to a String cannot fail.
        let _ = write_atom(self.atom(index), out);
    }

    fn write_function(&self, index: u32, out: &mut String) {
        match usize::try_from(index)
            .ok()
            .and_then(|i| self.parts.functions.get(i))
        {
            Some(function) => {
                self.write_atom(function.name, out);
                let _ = write!(out, "/{}", function.arity);
            }
            None => out.push('?'),
        }
    }

    fn write_import(&self, import: &Import, out: &mut String) {
        self.write_atom(import.module, out);
        out.push(':');
        self.write_atom(import.function, out);
        let _ = write!(out, "/{}", import.arity);
    }
}

fn write_instr(instr: &Instr, names: &Names<'_>, out: &mut String) {
    out.push_str("    ");
    out.push_str(instr.opcode().name());
    match (instr.opcode().layout(), instr.args()) {
        (Layout::Slot | Layout::Count | Layout::Const, Args::One(n)) => {
            let _ = write!(out, " {n}");
        }
        (Layout::Atom, Args::One(index)) => {
            out.push(' ');
            names.write_atom(*index, out);
        }
        (Layout::Func, Args::One(index)) => {
            out.push(' ');
            names.write_function(*index, out);
        }
        (Layout::Import, Args::One(index)) => {
            out.push(' ');
            match usize::try_from(*index)
                .ok()
                .and_then(|i| names.parts.imports.get(i))
            {
                Some(import) => names.write_import(import, out),
                None => out.push('?'),
            }
        }
        (Layout::Label, Args::One(label)) => {
            let _ = write!(out, " @L{label}");
        }
        (Layout::CountLabel, Args::Two(count, label)) => {
            let _ = write!(out, " {count} @L{label}");
        }
        (Layout::FuncCount, Args::Two(index, count)) => {
            out.push(' ');
            names.write_function(*index, out);
            let _ = write!(out, " {count}");
        }
        (Layout::HostCount, Args::Two(index, count)) => {
            out.push(' ');
            let name = usize::try_from(*index)
                .ok()
                .and_then(|i| names.parts.host_calls.get(i));
            names.write_atom(name.copied().unwrap_or(u32::MAX), out);
            let _ = write!(out, " {count}");
        }
        (_, Args::Int(n)) => {
            let _ = write!(out, " {n}");
        }
        (_, Args::Class(class)) => {
            out.push_str(match class {
                0 => " error",
                1 => " exit",
                _ => " throw",
            });
        }
        (_, Args::SwitchAtom(cases, default)) => {
            for (atom, label) in cases {
                out.push(' ');
                names.write_atom(*atom, out);
                let _ = write!(out, " @L{label},");
            }
            let _ = write!(out, " _ @L{default}");
        }
        (_, Args::SwitchInt(cases, default)) => {
            for (value, label) in cases {
                let _ = write!(out, " {value} @L{label},");
            }
            let _ = write!(out, " _ @L{default}");
        }
        _ => {}
    }
    out.push('\n');
}

fn write_function(function: &Function, names: &Names<'_>, hints: bool, out: &mut String) {
    out.push_str("\nfunc ");
    names.write_atom(function.name, out);
    let _ = write!(out, "/{}", function.arity);
    if function.exported {
        out.push_str(" export");
    }
    let _ = writeln!(
        out,
        " locals {} stack {}",
        function.locals, function.max_stack
    );

    // A validated body decodes completely; the loop also ends on an error.
    let mut instrs = Vec::new();
    let mut reader = Reader::new(&function.code);
    while reader.remaining() > 0 {
        let offset = reader.position();
        match Instr::decode(&mut reader) {
            Ok(instr) => instrs.push((offset, instr)),
            Err(_) => break,
        }
    }
    // Every offset that something refers to gets a label.
    let mut labels: BTreeSet<u32> = BTreeSet::new();
    for (_, instr) in &instrs {
        instr.for_each_label(|label| {
            labels.insert(label);
        });
    }
    for handler in &function.handlers {
        labels.extend([handler.start, handler.end, handler.target]);
    }
    let is_label = |offset: usize| u32::try_from(offset).is_ok_and(|o| labels.contains(&o));
    let write_label = |offset: usize, out: &mut String| {
        if is_label(offset) {
            let _ = if hints {
                writeln!(out, "L{offset}: at {offset}")
            } else {
                writeln!(out, "L{offset}:")
            };
        }
    };
    for (offset, instr) in &instrs {
        write_label(*offset, out);
        write_instr(instr, names, out);
    }
    write_label(function.code.len(), out);
    for handler in &function.handlers {
        let _ = writeln!(
            out,
            "    handler @L{} @L{} @L{}",
            handler.start, handler.end, handler.target
        );
    }
    out.push_str("end\n");
}

/// Writes a module as RASM text. Assembling the result gives a module with
/// the same bytes.
///
/// Labels are written without offsets when the assembler's smallest layout
/// reproduces the module, which is the usual case. Otherwise every label
/// carries an `at` hint with its offset.
#[must_use]
pub fn disassemble(module: &Module) -> String {
    let text = render(module, false);
    let limit = module.as_bytes().len();
    match assemble(&text, limit) {
        Ok(again) if again.as_bytes() == module.as_bytes() => text,
        _ => render(module, true),
    }
}

fn render(module: &Module, hints: bool) -> String {
    let parts = module.parts();
    let names = Names { parts };
    let mut out = String::from("module ");
    names.write_atom(parts.name, &mut out);
    let _ = writeln!(out, " abi {}", parts.abi_version);

    // Atoms that nothing else in the text will mention have to be declared,
    // or the atom table would come back smaller.
    let mut mentioned: BTreeSet<u32> = BTreeSet::new();
    mentioned.insert(parts.name);
    for import in &parts.imports {
        mentioned.extend([import.module, import.function]);
    }
    mentioned.extend(&parts.host_calls);
    for function in &parts.functions {
        mentioned.insert(function.name);
        let mut reader = Reader::new(&function.code);
        while reader.remaining() > 0 {
            let Ok(instr) = Instr::decode(&mut reader) else {
                break;
            };
            match (instr.opcode().layout(), instr.args()) {
                (Layout::Atom, Args::One(index)) => {
                    mentioned.insert(*index);
                }
                (_, Args::SwitchAtom(cases, _)) => {
                    mentioned.extend(cases.iter().map(|(atom, _)| *atom));
                }
                _ => {}
            }
        }
    }
    for index in (0u32..)
        .take(parts.atoms.len())
        .filter(|index| !mentioned.contains(index))
    {
        out.push_str("atom ");
        names.write_atom(index, &mut out);
        out.push('\n');
    }
    for constant in &parts.constants {
        let _ = writeln!(out, "const {constant:?}");
    }
    for import in &parts.imports {
        out.push_str("import ");
        names.write_import(import, &mut out);
        out.push('\n');
    }
    for host_call in &parts.host_calls {
        out.push_str("host ");
        names.write_atom(*host_call, &mut out);
        out.push('\n');
    }
    if let Some(debug) = &parts.debug {
        out.push_str("debug ");
        for byte in debug {
            let _ = write!(out, "{byte:02x}");
        }
        out.push('\n');
    }
    for function in &parts.functions {
        write_function(function, &names, hints, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::DEFAULT_MAX_MODULE_BYTES as LIMIT;

    const EXAMPLE: &str = "\
; A module that uses most of the syntax.
module demo abi 1
atom unused
const {ok, [1, -2, 1.5], #{a => <<1,2>>, 'B c' => []}}
const []
import lists:reverse/1
host clock.now
debug dead00

func add1/1 export locals 0 stack 2
    LOAD_LOCAL 0
    INT 1
    ADD
    RETURN
end

func classify/1 locals 1 stack 3   ; not exported
    LOAD_LOCAL 0
    SWITCH_ATOM ok @yes, error @no, _ @other
yes:
    CONST 0
    RETURN
no:
    ATOM 'not ok'
    RETURN
other:
    LOAD_LOCAL 0
    IS_INT @fail
    LOAD_LOCAL 0
    CALL add1/1
    CALL_EXT lists:reverse/1
    HOST_CALL clock.now 1
    MAKE_CLOSURE add1/1 1
    RETURN
fail:
    ATOM badarg
    RAISE error
end

func guarded/0 export locals 0 stack 2
try:
    NIL
    POP
done:
    NIL
    RETURN
caught:
    RERAISE
    handler @try @done @caught
end
";

    fn assemble_ok(text: &str) -> Module {
        match assemble(text, LIMIT) {
            Ok(module) => module,
            Err(error) => panic!("{error} ({:?})", error.kind),
        }
    }

    fn error(text: &str) -> (usize, AsmErrorKind) {
        let error = assemble(text, LIMIT).expect_err("invalid source");
        (error.line, error.kind)
    }

    #[test]
    fn the_example_assembles() {
        let module = assemble_ok(EXAMPLE);
        let parts = module.parts();
        assert_eq!(module.name(), "demo");
        let atoms: Vec<&str> = parts.atoms.iter().map(Atom::as_str).collect();
        assert_eq!(
            atoms,
            [
                "add1",
                "badarg",
                "classify",
                "clock.now",
                "demo",
                "error",
                "guarded",
                "lists",
                "not ok",
                "ok",
                "reverse",
                "unused"
            ]
        );
        assert_eq!(parts.constants.len(), 2);
        assert_eq!(
            parts.imports,
            [Import {
                module: 7,
                function: 10,
                arity: 1
            }]
        );
        assert_eq!(parts.host_calls, [3]);
        assert_eq!(parts.debug.as_deref(), Some(&[0xDE, 0xAD, 0x00][..]));
        let exported: Vec<bool> = parts.functions.iter().map(|f| f.exported).collect();
        assert_eq!(exported, [true, false, true]);
        // add1/1 is the body of contract 04 §4.
        assert_eq!(
            parts.functions[0].code,
            [0x08, 0x00, 0x02, 0x02, 0x10, 0x69]
        );
        assert_eq!(
            parts.functions[2].handlers,
            [Handler {
                start: 0,
                end: 2,
                target: 4
            }]
        );
    }

    #[test]
    fn disassembly_assembles_to_the_same_bytes() {
        let module = assemble_ok(EXAMPLE);
        let text = disassemble(&module);
        let again = assemble_ok(&text);
        assert_eq!(again.as_bytes(), module.as_bytes(), "{text}");
        assert_eq!(disassemble(&again), text);
    }

    /// The example of `docs/ravm/rasm.md`, taken from the document itself.
    #[test]
    fn the_documented_example_assembles() {
        let document = include_str!("../../../docs/ravm/rasm.md");
        let example = document
            .split("## Example")
            .nth(1)
            .and_then(|rest| rest.split("```").nth(1))
            .expect("the document has an example");
        let module = assemble_ok(example);
        assert_eq!(module.name(), "demo");
        assert_eq!(
            module.parts().functions[0].code,
            [0x08, 0x00, 0x02, 0x02, 0x10, 0x69]
        );
        assert_eq!(module.parts().functions[1].handlers.len(), 1);
    }

    #[test]
    fn the_smallest_module_is_one_line() {
        let module = assemble_ok("module m abi 1");
        assert_eq!(module.as_bytes().len(), 30);
        assert_eq!(disassemble(&module), "module m abi 1\n");
        // A present but empty Debug section is kept.
        let with_debug = assemble_ok("module m abi 1\ndebug");
        assert_eq!(with_debug.parts().debug.as_deref(), Some(&[][..]));
        assert_eq!(
            assemble_ok(&disassemble(&with_debug)).as_bytes(),
            with_debug.as_bytes()
        );
    }

    #[test]
    fn long_jumps_get_wider_operands() {
        // 200 instructions between the jump and its target push the label
        // past offset 127, so its operand needs two bytes; the backward
        // jump at the end then sits past offset 127 as well.
        let mut text = String::from("module m abi 1\nfunc f/0 locals 0 stack 1\n    JUMP @far\n");
        text.push_str("back:\n    NIL\n    RETURN\nfar:\n");
        for _ in 0..200 {
            text.push_str("    YIELD\n");
        }
        text.push_str("    JUMP @back\nend\n");
        let module = assemble_ok(&text);
        let code = &module.parts().functions[0].code;
        assert_eq!(code[..2], [0x60, 0x04]);
        assert_eq!(code[code.len() - 2..], [0x60, 0x02]);

        // The target itself moves when the operand that names it grows:
        // with a one-byte operand the label would sit at offset 128, which
        // needs two bytes, which moves the label to 129.
        let mut text =
            String::from("module m abi 1\nfunc f/0 locals 0 stack 1\n    NIL\n    IS_NIL @far\n");
        for _ in 0..125 {
            text.push_str("    YIELD\n");
        }
        text.push_str("far:\n    NIL\n    RETURN\nend\n");
        let module = assemble_ok(&text);
        let code = &module.parts().functions[0].code;
        assert_eq!(code[..4], [0x01, 0x53, 0x81, 0x01]);
        assert_eq!(code.len(), 131);
        assert_eq!(
            assemble_ok(&disassemble(&module)).as_bytes(),
            module.as_bytes()
        );
    }

    #[test]
    fn a_wider_layout_than_the_smallest_is_preserved() {
        // NIL; IS_NIL @far; 124 x YIELD; far: NIL; RETURN. With a two-byte
        // operand the label sits at 128, which needs two bytes: a valid
        // module. The smallest layout puts it at 127 with one byte.
        let mut code = alloc::vec![0x01, 0x53, 0x80, 0x01];
        code.extend([0x81; 124]);
        code.extend([0x01, 0x69]);
        let parts = ModuleParts {
            atoms: alloc::vec![Atom::new("f").expect("atom"), Atom::new("m").expect("atom")],
            name: 1,
            abi_version: 1,
            functions: alloc::vec![Function {
                name: 0,
                arity: 0,
                exported: false,
                locals: 0,
                max_stack: 1,
                code,
                handlers: Vec::new(),
            }],
            ..ModuleParts::default()
        };
        let wide = Module::from_parts(&parts, LIMIT).expect("valid module");
        let text = disassemble(&wide);
        assert!(text.contains("L128: at 128"), "{text}");
        assert_eq!(assemble_ok(&text).as_bytes(), wide.as_bytes());

        // Without the hint the same text settles on the smallest layout,
        // which the disassembler writes without hints.
        let small = assemble_ok(&text.replace(" at 128", ""));
        assert_eq!(small.as_bytes().len() + 1, wide.as_bytes().len());
        assert!(!disassemble(&small).contains(" at "));
    }

    #[test]
    fn a_wrong_hint_is_corrected_by_the_layout() {
        let body = |hint: &str| {
            alloc::format!(
                "module m abi 1\nfunc f/0 locals 0 stack 1\n    JUMP @l\nl:{hint}\n    NIL\n    RETURN\nend"
            )
        };
        let plain = assemble_ok(&body(""));
        // A wrong hint is corrected by the layout.
        assert_eq!(assemble_ok(&body(" at 2")).as_bytes(), plain.as_bytes());
        assert_eq!(assemble_ok(&body(" at 77")).as_bytes(), plain.as_bytes());
    }

    #[test]
    fn terms_are_read_back_exactly() {
        let term = |text: &str| Scanner { rest: text }.term();
        let round_trip = |text: &str| {
            let parsed = term(text).expect("valid term");
            assert_eq!(alloc::format!("{parsed:?}"), text);
        };
        for text in [
            "0",
            "-9223372036854775808",
            "1.5",
            "-2.5e-7",
            "1e300",
            "ok",
            "'hello world'",
            "'it\\'s'",
            "'a\\\\b'",
            "'line\\nbreak'",
            "'\\u{7}'",
            "[]",
            "{}",
            "#{}",
            "<<>>",
            "<<0,255>>",
            "{a, [1, {b, []}], #{1 => 2, k => [x]}}",
        ] {
            round_trip(text);
        }
        assert_eq!(
            term("[1, 2").err(),
            Some(Syntax("expected , or the end of the collection"))
        );
        assert_eq!(
            term("#{a => 1, a => 2}").err(),
            Some(Syntax("duplicate map key"))
        );
        assert_eq!(
            term("#{a}").err(),
            Some(Syntax("expected => after a map key"))
        );
        assert_eq!(
            term("1e999").err(),
            Some(Syntax("expected a number in range"))
        );
        assert_eq!(
            term("<<256>>").err(),
            Some(Syntax("expected a number in range"))
        );
        assert_eq!(term("Upper").err(), Some(Syntax("expected a term")));
        // Deep nesting does not use the native stack.
        let deep = alloc::format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert!(term(&deep).is_ok());
    }

    #[test]
    fn a_slot_has_the_name_its_function_gives_it() {
        let named = assemble_ok(
            "module m abi 1
func swap/2 export locals 1 stack 2
    slots left right kept     ; the parameters, then the locals
    LOAD_LOCAL left
    STORE_LOCAL kept
    LOAD_LOCAL right
    LOAD_LOCAL 2
    MAKE_TUPLE 2
    RETURN
end
func other/1 export locals 0 stack 1
    slots right
    LOAD_LOCAL right
    RETURN
end
",
        );
        let numbered = assemble_ok(
            "module m abi 1
func swap/2 export locals 1 stack 2
    LOAD_LOCAL 0
    STORE_LOCAL 2
    LOAD_LOCAL 1
    LOAD_LOCAL 2
    MAKE_TUPLE 2
    RETURN
end
func other/1 export locals 0 stack 1
    LOAD_LOCAL 0
    RETURN
end
",
        );
        // Names are of the text only: the module is the same.
        assert_eq!(named.as_bytes(), numbered.as_bytes());
        let function = |body: &str| {
            format!("module m abi 1\nfunc f/1 export locals 0 stack 1\n{body}\n    RETURN\nend\n")
        };
        assert_eq!(error(&function("    LOAD_LOCAL x")), (3, Undefined("slot")));
        assert_eq!(
            error(&function("    slots x x\n    LOAD_LOCAL x")),
            (3, Duplicate("slot"))
        );
        assert_eq!(
            error(&function("    slots 1x\n    LOAD_LOCAL 0")),
            (3, Syntax("expected the name of a slot"))
        );
    }

    #[test]
    fn errors_name_the_line() {
        assert_eq!(error("const 1"), (0, Undefined("module line")));
        assert_eq!(
            error("module m abi 1\nmodule n abi 1"),
            (2, Duplicate("module line"))
        );
        assert_eq!(
            error("module m abi 1\nbogus"),
            (
                2,
                Syntax("expected module, atom, const, import, host, debug or func")
            )
        );
        assert_eq!(
            error("module m abi 1 extra"),
            (1, Syntax("unexpected text at the end of the line"))
        );
        let body =
            |lines: &str| alloc::format!("module m abi 1\nfunc f/0 locals 0 stack 2\n{lines}");
        assert_eq!(error(&body("    FROB\nend")), (3, Undefined("instruction")));
        assert_eq!(
            error(&body("    JUMP @nowhere\nend")),
            (3, Undefined("label"))
        );
        assert_eq!(
            error(&body("a:\na:\n    NIL\n    RETURN\nend")),
            (4, Duplicate("label"))
        );
        assert_eq!(
            error(&body("    CALL g/0\nend")),
            (3, Undefined("function"))
        );
        assert_eq!(
            error(&body("    RAISE oops\nend")),
            (3, Syntax("expected error, exit or throw"))
        );
        assert_eq!(
            error(&body("    MAKE_TUPLE 70000\nend")),
            (3, AsmErrorKind::Code(CodeError::BadCount))
        );
        assert_eq!(
            error(&body("    NIL\n    RETURN")),
            (2, Syntax("function without end"))
        );
        assert_eq!(
            error(&body(
                "    NIL\n    RETURN\nend\nfunc f/0 locals 0 stack 1\n    NIL\n    RETURN\nend"
            )),
            (9, Duplicate("function"))
        );
    }

    #[test]
    fn the_assembled_module_is_validated() {
        // POP on an empty stack: the fault is at that instruction's line.
        let (line, kind) =
            error("module m abi 1\nfunc f/0 locals 0 stack 1\n    POP\n    NIL\n    RETURN\nend");
        assert_eq!(line, 3);
        assert!(
            matches!(kind, AsmErrorKind::Module(ModuleError::BadCode(_))),
            "{kind:?}"
        );
        assert_eq!(
            alloc::format!(
                "{}",
                AsmError {
                    line: 3,
                    kind: Undefined("label")
                }
            ),
            "line 3: undefined label"
        );
    }
}
