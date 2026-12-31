//! The formulas of a sheet: reading the text of one into a tree.
//!
//! A formula is read as the file holds it: with the English names of
//! functions, a comma between arguments and a point in numbers, whatever
//! the language of the program that wrote the file. What is not understood
//! is an error with the reason, never a guess (specification §5.23).

use std::rc::Rc;

use crate::sheet::{COLUMNS, ROWS};

/// An error a cell can hold, as `#DIV/0!`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(missing_docs)]
pub enum Fault {
    Null,
    Div0,
    Value,
    Ref,
    Name,
    Num,
    Na,
}

const FAULTS: [(Fault, &str); 7] = [
    (Fault::Null, "#NULL!"),
    (Fault::Div0, "#DIV/0!"),
    (Fault::Value, "#VALUE!"),
    (Fault::Ref, "#REF!"),
    (Fault::Name, "#NAME?"),
    (Fault::Num, "#NUM!"),
    (Fault::Na, "#N/A"),
];

impl Fault {
    /// As a cell shows it.
    pub fn text(self) -> &'static str {
        FAULTS
            .iter()
            .find(|(fault, _)| *fault == self)
            .map_or("#VALUE!", |(_, text)| text)
    }

    /// The error that `text` is.
    pub fn read(text: &str) -> Option<Fault> {
        FAULTS
            .iter()
            .find(|(_, name)| name.eq_ignore_ascii_case(text))
            .map(|(fault, _)| *fault)
    }
}

/// A corner of a reference: a row and a column from 0, and whether each
/// stays when the formula is used in another cell (`$A$1`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Corner {
    /// The row, from 0.
    pub row: u32,
    /// The column, from 0.
    pub col: u32,
    /// Whether the row is fixed.
    pub row_fixed: bool,
    /// Whether the column is fixed.
    pub col_fixed: bool,
}

/// The cells a formula names: of a sheet, from a corner to a corner.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    /// The sheet by its number, if the formula names one.
    pub sheet: Option<u32>,
    /// The upper left corner.
    pub from: Corner,
    /// The lower right corner.
    pub to: Corner,
}

/// What stands between two values.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(missing_docs)]
pub enum Operator {
    Add,
    Subtract,
    /// An addition that is the last step of a formula: Excel takes its
    /// result for 0 where only the last of 15 digits is left of it.
    AddLast,
    /// A subtraction that is the last step of a formula.
    SubtractLast,
    Multiply,
    Divide,
    Power,
    Join,
    Equal,
    Unequal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

macro_rules! functions {
    ($($name:ident = $text:literal),* $(,)?) => {
        /// The functions this program computes.
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[allow(missing_docs)]
        pub enum Function { $($name),* }

        impl Function {
            /// The function with the name `name`, in capitals.
            pub fn named(name: &str) -> Option<Function> {
                match name {
                    $($text => Some(Function::$name),)*
                    _ => None,
                }
            }

            /// Its name.
            pub fn name(self) -> &'static str {
                match self { $(Function::$name => $text,)* }
            }
        }
    };
}

functions! {
    Sum = "SUM", Average = "AVERAGE", Min = "MIN", Max = "MAX", Count = "COUNT",
    CountA = "COUNTA", CountBlank = "COUNTBLANK", Product = "PRODUCT", SumSq = "SUMSQ",
    Median = "MEDIAN", Large = "LARGE", Small = "SMALL", StdevS = "STDEV.S", Stdev = "STDEV",
    StdevP = "STDEV.P", StdevPOld = "STDEVP", VarS = "VAR.S", Var = "VAR", VarP = "VAR.P",
    VarPOld = "VARP", Abs = "ABS", Round = "ROUND", RoundUp = "ROUNDUP", RoundDown = "ROUNDDOWN",
    Int = "INT", Trunc = "TRUNC", Mod = "MOD", Sqrt = "SQRT", Power = "POWER", Exp = "EXP",
    Ln = "LN", Log = "LOG", Log10 = "LOG10", Sign = "SIGN", Ceiling = "CEILING", Floor = "FLOOR",
    MRound = "MROUND", Pi = "PI", SumProduct = "SUMPRODUCT", SumIf = "SUMIF", SumIfs = "SUMIFS",
    CountIf = "COUNTIF", CountIfs = "COUNTIFS", AverageIf = "AVERAGEIF",
    AverageIfs = "AVERAGEIFS", MaxIfs = "MAXIFS", MinIfs = "MINIFS",
    If = "IF", Ifs = "IFS", And = "AND", Or = "OR", Xor = "XOR", Not = "NOT",
    IfError = "IFERROR", IfNa = "IFNA", True = "TRUE", False = "FALSE", Switch = "SWITCH",
    Choose = "CHOOSE", IsBlank = "ISBLANK", IsNumber = "ISNUMBER", IsText = "ISTEXT",
    IsNonText = "ISNONTEXT", IsLogical = "ISLOGICAL", IsError = "ISERROR", IsErr = "ISERR",
    IsNa = "ISNA", Na = "NA",
    VLookup = "VLOOKUP", HLookup = "HLOOKUP", Index = "INDEX", Match = "MATCH",
    XLookup = "XLOOKUP", Row = "ROW", Column = "COLUMN", Rows = "ROWS", Columns = "COLUMNS",
    Concatenate = "CONCATENATE", Concat = "CONCAT", TextJoin = "TEXTJOIN", Left = "LEFT",
    Right = "RIGHT", Mid = "MID", Len = "LEN", Upper = "UPPER", Lower = "LOWER",
    Proper = "PROPER", Trim = "TRIM", Substitute = "SUBSTITUTE", Replace = "REPLACE",
    Find = "FIND", Search = "SEARCH", Value = "VALUE", Text = "TEXT", Exact = "EXACT",
    Rept = "REPT", T = "T", N = "N",
    Date = "DATE", Year = "YEAR", Month = "MONTH", Day = "DAY", Today = "TODAY", Now = "NOW",
    EDate = "EDATE", EoMonth = "EOMONTH", Weekday = "WEEKDAY", DateDif = "DATEDIF",
    Days = "DAYS", Hour = "HOUR", Minute = "MINUTE", Second = "SECOND", Time = "TIME",
    NetworkDays = "NETWORKDAYS", Workday = "WORKDAY", WeekNum = "WEEKNUM",
    IsoWeekNum = "ISOWEEKNUM", YearFrac = "YEARFRAC", DateValue = "DATEVALUE",
}

/// A formula, or a part of one.
#[derive(Clone, PartialEq, Debug)]
pub enum Node {
    /// A number.
    Number(f64),
    /// A text.
    Text(Rc<str>),
    /// `TRUE` or `FALSE`.
    Truth(bool),
    /// An error, as `#N/A`.
    Fault(Fault),
    /// An argument that is left out: `IF(A1,,2)`.
    Missing,
    /// One cell.
    Cell(Place),
    /// A range of cells.
    Area(Place),
    /// A name the workbook defines.
    Name(Rc<str>),
    /// The value with the other sign.
    Negated(Box<Node>),
    /// A hundredth of the value.
    Percent(Box<Node>),
    /// Two values and what stands between them.
    Two(Operator, Box<Node>, Box<Node>),
    /// A function and its arguments.
    Call(Function, Vec<Node>),
}

/// The longest formula that is read.
/// The largest number a sheet holds.
pub const LARGEST: f64 = 9.999_999_999_999_99e307;
const LONGEST: usize = 8192;
/// How deep a formula may be nested.
const DEEPEST: usize = 64;

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    depth: usize,
    sheet: &'a dyn Fn(&str) -> Option<u32>,
}

/// The formula `text`, without the `=` before it. `sheet` gives the number
/// of the sheet with a name. The error says why it is not read.
pub fn read(text: &str, sheet: &dyn Fn(&str) -> Option<u32>) -> Result<Node, String> {
    let text = text.strip_prefix('=').unwrap_or(text);
    if text.len() > LONGEST {
        return Err(format!("a formula of more than {LONGEST} characters"));
    }
    let mut reader = Reader {
        text: text.as_bytes(),
        at: 0,
        depth: 0,
        sheet,
    };
    let node = reader.expression(0)?;
    reader.space();
    if reader.at < reader.text.len() {
        return Err(reader.lost());
    }
    // `=0.1+0.2-0.3` is 0 in Excel and `=(0.1+0.2-0.3)` is not: only the
    // last step of a formula, outside brackets, is corrected.
    Ok(match node {
        Node::Two(Operator::Add, left, right) if !bracketed(text) => {
            Node::Two(Operator::AddLast, left, right)
        }
        Node::Two(Operator::Subtract, left, right) if !bracketed(text) => {
            Node::Two(Operator::SubtractLast, left, right)
        }
        node => node,
    })
}

/// Whether the whole of a formula is in one pair of brackets.
fn bracketed(text: &str) -> bool {
    let text = text.trim().as_bytes();
    if text.first() != Some(&b'(') {
        return false;
    }
    // The quote that is open: of a text, or of a sheet's name (`'FY)26'!A1`).
    let (mut depth, mut quoted) = (0usize, None);
    for (at, byte) in text.iter().enumerate() {
        match byte {
            b'"' | b'\'' if quoted.is_none() => quoted = Some(byte),
            quote if quoted == Some(quote) => quoted = None,
            b'(' if quoted.is_none() => depth += 1,
            b')' if quoted.is_none() => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return at + 1 == text.len();
                }
            }
            _ => {}
        }
    }
    false
}

/// A number as Excel reads one: of more than 15 digits it keeps 15.
fn fifteen(text: &str) -> Option<f64> {
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(at) => text.split_at(at),
        None => (text, ""),
    };
    let mut kept = String::with_capacity(text.len());
    let (mut digits, mut started) = (0usize, false);
    for c in mantissa.chars() {
        if c.is_ascii_digit() {
            started |= c != '0';
            if started {
                digits += 1;
            }
            kept.push(if digits > 15 { '0' } else { c });
        } else {
            kept.push(c);
        }
    }
    if digits <= 15 || crate::calc::libre() {
        return text.parse().ok();
    }
    kept.push_str(exponent);
    kept.parse().ok()
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'$' | b'\\') || byte >= 0x80
}

/// The row a word names (`$12`), from 0.
fn row_of(word: &[u8]) -> Option<(u32, bool)> {
    let (digits, fixed) = match word.strip_prefix(b"$") {
        Some(rest) => (rest, true),
        None => (word, false),
    };
    if digits.is_empty()
        || digits.len() > 7
        || digits[0] == b'0'
        || !digits.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let row = digits
        .iter()
        .fold(0u32, |n, d| n * 10 + u32::from(d - b'0'));
    (row as usize <= ROWS).then_some((row - 1, fixed))
}

/// The column a word names (`$AB`), from 0.
fn column_of(word: &[u8]) -> Option<(u32, bool)> {
    let (letters, fixed) = match word.strip_prefix(b"$") {
        Some(rest) => (rest, true),
        None => (word, false),
    };
    if letters.is_empty() || letters.len() > 3 || !letters.iter().all(u8::is_ascii_alphabetic) {
        return None;
    }
    let col = letters.iter().fold(0u32, |n, b| {
        n * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1
    });
    (col as usize <= COLUMNS).then_some((col - 1, fixed))
}

/// The cell a word names (`$B$7`).
fn corner_of(word: &[u8]) -> Option<Corner> {
    let dollar = usize::from(word.first() == Some(&b'$'));
    let letters = word[dollar..]
        .iter()
        .take_while(|b| b.is_ascii_alphabetic())
        .count();
    let (col, col_fixed) = column_of(&word[..dollar + letters])?;
    let (row, row_fixed) = row_of(&word[dollar + letters..])?;
    Some(Corner {
        row,
        col,
        row_fixed,
        col_fixed,
    })
}

impl<'a> Reader<'a> {
    fn space(&mut self) {
        while matches!(self.text.get(self.at), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.at += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    /// The reason for a part that is not understood.
    fn lost(&self) -> String {
        let rest = String::from_utf8_lossy(&self.text[self.at.min(self.text.len())..]);
        let shown: String = rest.chars().take(24).collect();
        if shown.is_empty() {
            "the formula ends too early".to_string()
        } else {
            format!("the formula is not understood at `{shown}`")
        }
    }

    fn word(&mut self) -> &'a [u8] {
        let text = self.text;
        let from = self.at;
        while self.peek().is_some_and(is_word) {
            self.at += 1;
        }
        &text[from..self.at]
    }

    fn operator(&mut self) -> Option<(Operator, u8)> {
        self.space();
        let (operator, length) = match (self.peek()?, self.text.get(self.at + 1)) {
            (b'<', Some(b'>')) => (Operator::Unequal, 2),
            (b'<', Some(b'=')) => (Operator::LessOrEqual, 2),
            (b'>', Some(b'=')) => (Operator::GreaterOrEqual, 2),
            (b'<', _) => (Operator::Less, 1),
            (b'>', _) => (Operator::Greater, 1),
            (b'=', _) => (Operator::Equal, 1),
            (b'&', _) => (Operator::Join, 1),
            (b'+', _) => (Operator::Add, 1),
            (b'-', _) => (Operator::Subtract, 1),
            (b'*', _) => (Operator::Multiply, 1),
            (b'/', _) => (Operator::Divide, 1),
            (b'^', _) => (Operator::Power, 1),
            _ => return None,
        };
        Some((operator, length))
    }

    fn expression(&mut self, least: u8) -> Result<Node, String> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err(format!("a formula nested more than {DEEPEST} deep"));
        }
        let mut left = self.signed()?;
        while let Some((operator, length)) = self.operator() {
            let rank = match operator {
                Operator::Power => 5,
                Operator::Multiply | Operator::Divide => 4,
                Operator::Add | Operator::Subtract | Operator::AddLast | Operator::SubtractLast => {
                    3
                }
                Operator::Join => 2,
                _ => 1,
            };
            if rank < least {
                break;
            }
            self.at += usize::from(length);
            let right = self.expression(rank + 1)?;
            left = Node::Two(operator, Box::new(left), Box::new(right));
        }
        self.depth -= 1;
        Ok(left)
    }

    /// A value with the signs before it and the percent signs after it. A
    /// sign binds more than a power: `-2^2` is 4.
    fn signed(&mut self) -> Result<Node, String> {
        self.space();
        match self.peek() {
            Some(b'-') => {
                self.at += 1;
                self.depth += 1;
                if self.depth > DEEPEST {
                    return Err(format!("a formula nested more than {DEEPEST} deep"));
                }
                let inner = self.signed()?;
                self.depth -= 1;
                Ok(match inner {
                    Node::Number(n) => Node::Number(-n),
                    other => Node::Negated(Box::new(other)),
                })
            }
            Some(b'+') => {
                self.at += 1;
                self.signed()
            }
            _ => {
                let mut node = self.value()?;
                loop {
                    self.space();
                    if self.peek() != Some(b'%') {
                        return Ok(node);
                    }
                    self.at += 1;
                    node = Node::Percent(Box::new(node));
                }
            }
        }
    }

    fn value(&mut self) -> Result<Node, String> {
        let Some(first) = self.peek() else {
            return Err(self.lost());
        };
        match first {
            b'"' => {
                let mut text = Vec::new();
                self.at += 1;
                loop {
                    match (self.peek(), self.text.get(self.at + 1)) {
                        (Some(b'"'), Some(b'"')) => {
                            text.push(b'"');
                            self.at += 2;
                        }
                        (Some(b'"'), _) => {
                            self.at += 1;
                            break;
                        }
                        (Some(byte), _) => {
                            text.push(byte);
                            self.at += 1;
                        }
                        (None, _) => return Err("a text without its closing quote".to_string()),
                    }
                }
                Ok(Node::Text(String::from_utf8_lossy(&text).into()))
            }
            b'#' => {
                let rest = &self.text[self.at..];
                let found = FAULTS.iter().find(|(_, name)| {
                    rest.get(..name.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(name.as_bytes()))
                });
                match found {
                    Some((fault, name)) => {
                        self.at += name.len();
                        Ok(Node::Fault(*fault))
                    }
                    None => Err(self.lost()),
                }
            }
            b'(' => {
                self.at += 1;
                let inner = self.expression(0)?;
                self.space();
                if self.peek() != Some(b')') {
                    return Err(match self.peek() {
                        Some(b',') => "several ranges in brackets, taken as one".to_string(),
                        _ => self.lost(),
                    });
                }
                self.at += 1;
                Ok(inner)
            }
            b'{' => Err("a list of values in braces (an array)".to_string()),
            b'[' => Err("a reference to another workbook".to_string()),
            b'@' => Err("the sign @ before a range".to_string()),
            b'\'' => {
                let mut name = Vec::new();
                self.at += 1;
                loop {
                    match (self.peek(), self.text.get(self.at + 1)) {
                        (Some(b'\''), Some(b'\'')) => {
                            name.push(b'\'');
                            self.at += 2;
                        }
                        (Some(b'\''), _) => {
                            self.at += 1;
                            break;
                        }
                        (Some(byte), _) => {
                            name.push(byte);
                            self.at += 1;
                        }
                        (None, _) => return Err(self.lost()),
                    }
                }
                if self.peek() != Some(b'!') {
                    return Err(self.lost());
                }
                self.at += 1;
                let name = String::from_utf8_lossy(&name).into_owned();
                if name.contains('[') {
                    return Err("a reference to another workbook".to_string());
                }
                self.reference(Some(&name))
            }
            b'0'..=b'9' | b'.' => {
                // `1:5` is rows; anything else that begins so is a number.
                let from = self.at;
                let digits = self.text[from..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                if self.text.get(from + digits) == Some(&b':')
                    && self
                        .text
                        .get(from + digits + 1)
                        .is_some_and(|b| b.is_ascii_digit() || *b == b'$')
                {
                    return self.reference(None);
                }
                let mut to = from + digits;
                if self.text.get(to) == Some(&b'.') {
                    to += 1;
                    to += self.text[to..]
                        .iter()
                        .take_while(|b| b.is_ascii_digit())
                        .count();
                }
                if matches!(self.text.get(to), Some(b'e' | b'E')) {
                    let sign = usize::from(matches!(self.text.get(to + 1), Some(b'+' | b'-')));
                    let exponent = self.text[(to + 1 + sign).min(self.text.len())..]
                        .iter()
                        .take_while(|b| b.is_ascii_digit())
                        .count();
                    if exponent > 0 {
                        to += 1 + sign + exponent;
                    }
                }
                let number = std::str::from_utf8(&self.text[from..to])
                    .ok()
                    .and_then(fifteen)
                    .filter(|n| n.abs() <= LARGEST);
                match number {
                    Some(number) => {
                        self.at = to;
                        Ok(Node::Number(number))
                    }
                    None => Err(self.lost()),
                }
            }
            byte if is_word(byte) => {
                let from = self.at;
                let word = self.word();
                match self.peek() {
                    Some(b'!') => {
                        self.at += 1;
                        let name = String::from_utf8_lossy(word);
                        self.reference(Some(&name))
                    }
                    Some(b'(') => {
                        self.at += 1;
                        self.call(word)
                    }
                    _ => {
                        self.at = from;
                        self.reference(None)
                    }
                }
            }
            _ => Err(self.lost()),
        }
    }

    /// A cell, a range, `TRUE`, `FALSE` or a name, at the place of the
    /// reader; with `sheet`, cells of that sheet.
    fn reference(&mut self, sheet: Option<&str>) -> Result<Node, String> {
        let known = match sheet {
            Some(name) => (self.sheet)(name).map(Some),
            None => Some(None),
        };
        // What a spreadsheet program writes for cells of a sheet that were
        // taken out.
        if sheet.is_some() && self.text[self.at..].starts_with(b"#REF!") {
            self.at += 5;
            return Ok(Node::Fault(Fault::Ref));
        }
        let first = self.word();
        let whole = |from: Corner, to: Corner| {
            let (top, bottom) = if from.row <= to.row {
                ((from.row, from.row_fixed), (to.row, to.row_fixed))
            } else {
                ((to.row, to.row_fixed), (from.row, from.row_fixed))
            };
            let (left, right) = if from.col <= to.col {
                ((from.col, from.col_fixed), (to.col, to.col_fixed))
            } else {
                ((to.col, to.col_fixed), (from.col, from.col_fixed))
            };
            (
                Corner {
                    row: top.0,
                    row_fixed: top.1,
                    col: left.0,
                    col_fixed: left.1,
                },
                Corner {
                    row: bottom.0,
                    row_fixed: bottom.1,
                    col: right.0,
                    col_fixed: right.1,
                },
            )
        };
        let place = |from: Corner, to: Corner, one: bool| match known {
            // A sheet the workbook does not have.
            None if crate::calc::libre() => Node::Fault(Fault::Name),
            None => Node::Fault(Fault::Ref),
            Some(sheet) => {
                let (from, to) = whole(from, to);
                let place = Place { sheet, from, to };
                if one {
                    Node::Cell(place)
                } else {
                    Node::Area(place)
                }
            }
        };
        let second = |reader: &mut Self| -> Option<&'a [u8]> {
            (reader.peek() == Some(b':')).then(|| {
                reader.at += 1;
                reader.word()
            })
        };
        if let Some(from) = corner_of(first) {
            return match second(self) {
                None => Ok(place(from, from, true)),
                Some(word) => match corner_of(word) {
                    Some(to) => Ok(place(from, to, false)),
                    None => Err("a range that does not end in a cell".to_string()),
                },
            };
        }
        if self.peek() == Some(b':') {
            if let Some((col, fixed)) = column_of(first) {
                let to = second(self).and_then(column_of);
                let Some((last, last_fixed)) = to else {
                    return Err(self.lost());
                };
                let corner = |col, col_fixed, row| Corner {
                    row,
                    col,
                    row_fixed: true,
                    col_fixed,
                };
                return Ok(place(
                    corner(col, fixed, 0),
                    corner(last, last_fixed, ROWS as u32 - 1),
                    false,
                ));
            }
            if let Some((row, fixed)) = row_of(first) {
                let to = second(self).and_then(row_of);
                let Some((last, last_fixed)) = to else {
                    return Err(self.lost());
                };
                let corner = |row, row_fixed, col| Corner {
                    row,
                    col,
                    row_fixed,
                    col_fixed: true,
                };
                return Ok(place(
                    corner(row, fixed, 0),
                    corner(last, last_fixed, COLUMNS as u32 - 1),
                    false,
                ));
            }
        }
        let word = String::from_utf8_lossy(first);
        if word.is_empty() || first[0].is_ascii_digit() || first[0] == b'$' || first[0] == b'.' {
            return Err(self.lost());
        }
        if sheet.is_some() {
            return Err(format!("the name {word} of one sheet"));
        }
        if self.peek() == Some(b'[') {
            return Err(format!("a reference into the table {word}"));
        }
        Ok(match word.to_ascii_uppercase().as_str() {
            "TRUE" => Node::Truth(true),
            "FALSE" => Node::Truth(false),
            _ => Node::Name(word.to_lowercase().into()),
        })
    }

    /// The call of the function `word`, after its opening bracket.
    fn call(&mut self, word: &[u8]) -> Result<Node, String> {
        // Names are in capitals in a file; a newer function has a prefix.
        let mut bare = word;
        for prefix in [&b"_xlfn."[..], b"_xlws."] {
            bare = bare.strip_prefix(prefix).unwrap_or(bare);
        }
        let known = match std::str::from_utf8(bare) {
            Ok(name) if !bare.iter().any(u8::is_ascii_lowercase) => Function::named(name),
            _ => Function::named(&String::from_utf8_lossy(bare).to_ascii_uppercase()),
        };
        let name = String::from_utf8_lossy(bare);
        let Some(function) = known else {
            return Err(format!(
                "{} is not a function this program has",
                name.to_ascii_uppercase()
            ));
        };
        let mut arguments = Vec::with_capacity(4);
        self.space();
        if self.peek() == Some(b')') {
            self.at += 1;
            return Ok(Node::Call(function, arguments));
        }
        loop {
            self.space();
            if matches!(self.peek(), Some(b',' | b')')) {
                arguments.push(Node::Missing);
            } else {
                arguments.push(self.expression(0)?);
            }
            self.space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b')') => {
                    self.at += 1;
                    break;
                }
                _ => return Err(self.lost()),
            }
            if arguments.len() > 255 {
                return Err(format!("{name} with more than 255 arguments"));
            }
        }
        Ok(Node::Call(function, arguments))
    }
}

/// Whether `b` is `a` as it would be `down` rows lower and `right` columns
/// further right: the same formula, filled into another cell.
pub fn moved(a: &Node, b: &Node, down: i64, right: i64) -> bool {
    let corner = |a: &Corner, b: &Corner| {
        a.row_fixed == b.row_fixed
            && a.col_fixed == b.col_fixed
            && i64::from(b.row) - i64::from(a.row) == if a.row_fixed { 0 } else { down }
            && i64::from(b.col) - i64::from(a.col) == if a.col_fixed { 0 } else { right }
    };
    match (a, b) {
        (Node::Cell(a), Node::Cell(b)) | (Node::Area(a), Node::Area(b)) => {
            a.sheet == b.sheet && corner(&a.from, &b.from) && corner(&a.to, &b.to)
        }
        (Node::Negated(a), Node::Negated(b)) | (Node::Percent(a), Node::Percent(b)) => {
            moved(a, b, down, right)
        }
        (Node::Two(operator, a, c), Node::Two(other, b, d)) => {
            operator == other && moved(a, b, down, right) && moved(c, d, down, right)
        }
        (Node::Call(function, a), Node::Call(other, b)) => {
            function == other
                && a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| moved(a, b, down, right))
        }
        (Node::Number(a), Node::Number(b)) => a.to_bits() == b.to_bits(),
        (a, b) => a == b,
    }
}

/// Whether the formula `later` is surely the formula `earlier` as it would
/// be `down` rows lower and `right` columns further right, by their texts
/// alone: the same signs, names and numbers, and every cell moved so, but
/// for the rows and columns with `$`. `false` says nothing: the two are
/// then read and compared ([`moved`]).
pub fn filled(earlier: &[u8], later: &[u8], down: i64, right: i64) -> bool {
    let word_at = |text: &[u8], at: usize| {
        let length = text[at..].iter().take_while(|b| is_word(**b)).count();
        at + length
    };
    let (mut i, mut j) = (0, 0);
    loop {
        let (x, y) = match (earlier.get(i), later.get(j)) {
            (None, None) => return true,
            (Some(x), Some(y)) => (*x, *y),
            _ => return false,
        };
        if x == b'"' || x == b'\'' {
            // A text, or the name of a sheet: the same to its end.
            let mut end = i + 1;
            loop {
                match earlier.get(end) {
                    None => return false,
                    Some(byte) if *byte == x => {
                        end += 1;
                        if earlier.get(end) != Some(&x) {
                            break;
                        }
                        end += 1;
                    }
                    Some(_) => end += 1,
                }
            }
            if later.get(j..j + (end - i)) != Some(&earlier[i..end]) {
                return false;
            }
            j += end - i;
            i = end;
        } else if is_word(x) && is_word(y) {
            let (to, other_to) = (word_at(earlier, i), word_at(later, j));
            let (word, other) = (&earlier[i..to], &later[j..other_to]);
            // The name of a function or of a sheet may look like a cell.
            let named = |after: Option<&u8>| matches!(after, Some(b'(' | b'!'));
            let cells = if named(earlier.get(to)) || named(later.get(other_to)) {
                None
            } else {
                corner_of(word).zip(corner_of(other))
            };
            match cells {
                Some((a, b)) => {
                    let same = a.row_fixed == b.row_fixed
                        && a.col_fixed == b.col_fixed
                        && i64::from(b.row) - i64::from(a.row)
                            == if a.row_fixed { 0 } else { down }
                        && i64::from(b.col) - i64::from(a.col)
                            == if a.col_fixed { 0 } else { right };
                    if !same {
                        return false;
                    }
                }
                None => {
                    // A whole column or row (`A:B`) is not decided here.
                    let before = i.checked_sub(1).and_then(|at| earlier.get(at));
                    if word != other || earlier.get(to) == Some(&b':') || before == Some(&b':') {
                        return false;
                    }
                }
            }
            (i, j) = (to, other_to);
        } else {
            if x != y {
                return false;
            }
            i += 1;
            j += 1;
        }
    }
}

/// Functions newer than the file format: a file names them with a prefix,
/// and Excel shows `#NAME?` for one written without it.
const NEWER: [&str; 34] = [
    "CONCAT",
    "TEXTJOIN",
    "IFS",
    "SWITCH",
    "MAXIFS",
    "MINIFS",
    "XLOOKUP",
    "XMATCH",
    "IFNA",
    "XOR",
    "DAYS",
    "ISOWEEKNUM",
    "STDEV.S",
    "STDEV.P",
    "VAR.S",
    "VAR.P",
    "NUMBERVALUE",
    "RANK.EQ",
    "RANK.AVG",
    "PERCENTILE.INC",
    "PERCENTILE.EXC",
    "QUARTILE.INC",
    "QUARTILE.EXC",
    "MODE.SNGL",
    "NORM.DIST",
    "NORM.INV",
    "NORM.S.DIST",
    "NORM.S.INV",
    "CEILING.MATH",
    "FLOOR.MATH",
    "COVARIANCE.P",
    "COVARIANCE.S",
    "ISFORMULA",
    "FORMULATEXT",
];

/// A formula as a file holds it: the newer functions with their prefix
/// (`IFS(` becomes `_xlfn.IFS(`). Texts in quotes are left as they are.
pub fn prefixed(formula: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(formula.len() + 8);
    let mut at = 0;
    let mut quote: Option<u8> = None;
    while at < formula.len() {
        let byte = formula[at];
        if let Some(open) = quote {
            if byte == open {
                quote = None;
            }
            out.push(byte);
            at += 1;
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
            out.push(byte);
            at += 1;
        } else if is_word(byte) {
            let length = formula[at..].iter().take_while(|b| is_word(**b)).count();
            let word = &formula[at..at + length];
            let newer = formula.get(at + length) == Some(&b'(')
                && NEWER
                    .iter()
                    .any(|name| name.as_bytes().eq_ignore_ascii_case(word));
            if newer {
                out.extend_from_slice(b"_xlfn.");
            }
            out.extend_from_slice(word);
            at += length;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::bracketed;

    #[test]
    fn a_bracket_in_a_quoted_name_or_text_is_no_bracket() {
        assert!(bracketed("('FY)26'!A1+0.2-0.3)"));
        assert!(bracketed("('It''s (1)'!A1-\")\")"));
        assert!(bracketed("(\"it's)\"&A1)"));
        assert!(bracketed(" (A1+B1) "));
        assert!(!bracketed("(A1)+(B1)"));
        assert!(!bracketed("'FY(26'!A1-(B1)"));
        assert!(!bracketed("(A1+'FY)26'!B1"));
    }
}
