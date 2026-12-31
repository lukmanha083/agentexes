//! Computing the formulas of a workbook: the cells, the order in which
//! they are computed, and what the signs between values do. The functions
//! are in [`crate::functions`].
//!
//! The rule of this module: no value rather than a wrong one. Where Excel
//! is not known to give the same result (a function this program lacks, a
//! text Excel may read as a date, a lookup in a column that is not in
//! order), the cell is left without a value, with the reason, and so is
//! every cell that uses it (specification §5.23).

use std::cell::{Cell as Slot, RefCell};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering as Order};

use crate::Error;
use crate::formula::{self, Corner, Fault, Node, Operator, Place};
use crate::sheet::{COLUMNS, ROWS, date};
use crate::sorted::Strings;

/// What a cell holds, or a formula gives.
#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    /// Nothing.
    Empty,
    /// A number; a date is one.
    Number(f64),
    /// A text.
    Text(Rc<str>),
    /// `TRUE` or `FALSE`.
    Truth(bool),
    /// An error, as `#N/A`.
    Fault(Fault),
}

/// Why a formula has no value.
#[derive(Debug)]
pub enum Stop {
    /// It uses a cell that has none.
    Depends,
    /// The reason, for the user.
    Why(String),
    /// The workbook needs more computing than a command has.
    Over,
}

/// What ends the computing of a formula early: an error as a cell holds
/// one, or no value at all.
#[derive(Debug)]
pub(crate) enum Halt {
    Fault(Fault),
    Stop(Stop),
}

impl From<Fault> for Halt {
    fn from(fault: Fault) -> Self {
        Halt::Fault(fault)
    }
}

impl From<Stop> for Halt {
    fn from(stop: Stop) -> Self {
        Halt::Stop(stop)
    }
}

pub(crate) type Outcome<T> = Result<T, Halt>;

/// No value, for the reason `why`.
pub(crate) fn unsure<T>(why: impl Into<String>) -> Outcome<T> {
    Err(Halt::Stop(Stop::Why(why.into())))
}

/// What a cell holds, in 16 bytes: a text is a number into a list.
#[derive(Clone, Copy, Debug)]
pub enum Held {
    /// Nothing.
    Empty,
    /// A number.
    Number(f64),
    /// A text of the workbook's shared texts, by its number there.
    Shared(u32),
    /// A text of the book's own list, from [`Book::keep`].
    Text(u32),
    /// `TRUE` or `FALSE`.
    Truth(bool),
    /// An error.
    Fault(Fault),
    /// A formula without a value: the number of the reason, from 1, or 0
    /// if it uses such a cell.
    Failed(u32),
}

/// Whether formulas are computed as LibreOffice computes them, not Excel.
static LIBRE: AtomicBool = AtomicBool::new(false);

/// Chooses the program whose results are computed: LibreOffice's where
/// `on`, else Excel's, which is the rule. To be called before a formula is
/// read, since a number in a formula is read as that program reads it.
pub fn as_libreoffice(on: bool) {
    LIBRE.store(on, Order::Relaxed);
}

/// Whether LibreOffice's results are computed.
pub(crate) fn libre() -> bool {
    LIBRE.load(Order::Relaxed)
}

/// Whether LibreOffice takes two numbers for the same: they differ by less
/// than one part in 2^48, and are not both whole (its `approxEqual`).
fn approx(a: f64, b: f64) -> bool {
    const E48: f64 = 1.0 / (16_777_216.0 * 16_777_216.0);
    if a == b {
        return true;
    }
    if a == 0.0 || b == 0.0 {
        return false;
    }
    let (d, a, b) = ((a - b).abs(), a.abs(), b.abs());
    if !d.is_finite() || d > a * E48 * 16.0 || d > b * E48 * 16.0 {
        return false;
    }
    let whole = |x: f64| x.fract() == 0.0 && x < 9_007_199_254_740_992.0;
    if whole(d) && whole(a) && whole(b) {
        return false;
    }
    d < a * E48 && d < b * E48
}

const NONE: u32 = u32::MAX;
/// A formula that is not computed yet, one that is being computed, and a
/// cell whose value is there.
const NEW: u8 = 0;
const BUSY: u8 = 1;
const DONE: u8 = 2;

struct Cell {
    held: Held,
    formula: u32,
    col: u16,
    state: u8,
}

/// The cells of a sheet, in the order of rows and columns.
#[derive(Default)]
pub struct Grid {
    /// Each row that has cells: its number from 0, and its first cell.
    rows: Vec<(u32, u32)>,
    cells: Vec<Cell>,
    /// For each column, how many formulas are not computed yet.
    waiting: Vec<u32>,
}

impl Grid {
    /// Adds a cell, which must come after the last one, and gives its
    /// number; `None` if it does not come after it.
    pub fn push(&mut self, row: u32, col: u32, held: Held, formula: Option<u32>) -> Option<u32> {
        let index = u32::try_from(self.cells.len()).ok()?;
        if row as usize >= ROWS || col as usize >= COLUMNS {
            return None;
        }
        match self.rows.last() {
            Some(&(last, _)) if last > row => return None,
            Some(&(last, _)) if last == row => {
                if self.cells.last().is_some_and(|c| u32::from(c.col) >= col) {
                    return None;
                }
            }
            _ => self.rows.push((row, index)),
        }
        if formula.is_some() {
            if self.waiting.len() <= col as usize {
                self.waiting.resize(col as usize + 1, 0);
            }
            self.waiting[col as usize] += 1;
        }
        self.cells.push(Cell {
            held,
            formula: formula.unwrap_or(NONE),
            col: col as u16,
            state: if formula.is_some() { NEW } else { DONE },
        });
        Some(index)
    }

    /// The cells of the row at `at` in the list of rows.
    fn row(&self, at: usize) -> &[Cell] {
        let from = self.rows[at].1 as usize;
        let to = self
            .rows
            .get(at + 1)
            .map_or(self.cells.len(), |r| r.1 as usize);
        &self.cells[from..to]
    }

    fn find(&self, row: u32, col: u32) -> Option<usize> {
        let at = self.rows.binary_search_by_key(&row, |r| r.0).ok()?;
        let cells = self.row(at);
        let within = cells
            .binary_search_by_key(&col, |c| u32::from(c.col))
            .ok()?;
        Some(self.rows[at].1 as usize + within)
    }

    /// How many cells the sheet has.
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Whether the sheet has no cell.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

/// Cells of one sheet, from a corner to a corner, all from 0.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Area {
    /// The sheet's number.
    pub sheet: u32,
    /// The first row.
    pub top: u32,
    /// The first column.
    pub left: u32,
    /// The last row.
    pub bottom: u32,
    /// The last column.
    pub right: u32,
}

impl Area {
    pub(crate) fn rows(&self) -> u32 {
        self.bottom - self.top + 1
    }

    pub(crate) fn columns(&self) -> u32 {
        self.right - self.left + 1
    }

    pub(crate) fn one(&self) -> bool {
        self.top == self.bottom && self.left == self.right
    }
}

/// The cell whose formula is computed, and how far it is from the cell the
/// formula was written for.
#[derive(Clone, Copy)]
pub(crate) struct At {
    pub sheet: u32,
    pub row: u32,
    pub col: u32,
    down: i64,
    right: i64,
}

struct Formula {
    node: Node,
    row: u32,
    col: u32,
}

/// A value to look for in a column.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Key {
    Number(u64),
    Text(String),
    Truth(bool),
}

pub(crate) fn key(value: &Value) -> Option<Key> {
    match value {
        Value::Number(n) => Some(Key::Number((n + 0.0).to_bits())),
        Value::Text(text) => Some(Key::Text(fold(text))),
        Value::Truth(truth) => Some(Key::Truth(*truth)),
        Value::Empty | Value::Fault(_) => None,
    }
}

type Index = Rc<BTreeMap<Key, u32>>;

/// What the cells of a range that hold one text have beside them in
/// another: the sum of the numbers, how many numbers and cells there are,
/// and the first error.
#[derive(Clone, Copy, Default)]
pub(crate) struct Tally {
    pub sum: f64,
    pub numbers: f64,
    pub cells: f64,
    pub fault: Option<Fault>,
}

type Tallies = Rc<BTreeMap<String, Tally>>;

/// A range with conditions, and the range with the values beside it.
type Beside = (Area, Option<Area>);

/// A name of the workbook: the sheet it is for, if for one, and what it
/// stands for, or why that is not understood.
type Named = (Option<u32>, Result<Rc<Node>, String>);

/// A formula that was read: its number, its cell and its text.
#[derive(Default)]
struct Read {
    formula: Option<u32>,
    row: u32,
    col: u32,
    text: String,
}

impl Read {
    fn set(&mut self, formula: u32, row: u32, col: u32, text: &str) {
        self.formula = Some(formula);
        (self.row, self.col) = (row, col);
        self.text.clear();
        self.text.push_str(text);
    }
}

/// A text of the book's list: where it is among the letters read, or the
/// text itself, once a formula has used it.
enum Kept {
    Read(u32, u32),
    Made(Rc<str>),
}

/// A formula's value, as it is written into the file.
pub enum Shown<'a> {
    /// A number.
    Number(f64),
    /// A text.
    Text(Rc<str>),
    /// `TRUE` or `FALSE`.
    Truth(bool),
    /// An error.
    Fault(Fault),
    /// No value, and why; `None` if it uses a cell without one.
    Nothing(Option<&'a str>),
}

/// How many cells formulas may read from ranges before the workbook is
/// said to be too much for a command.
const WORK: u64 = 20_000_000;

/// A workbook's cells and formulas.
pub struct Book<'a> {
    /// The sheets, in the workbook's order.
    pub sheets: Vec<Grid>,
    names_of_sheets: Vec<String>,
    formulas: Vec<Result<Formula, u32>>,
    texts: RefCell<Vec<Kept>>,
    /// The texts of cells as they were read, one after another.
    letters: Vec<u8>,
    /// For each column, the formula last read in it, and the one last read.
    above: Vec<Read>,
    last: Read,
    strings: Option<Strings<'a>>,
    decoded: RefCell<Vec<Option<Rc<str>>>>,
    names: BTreeMap<String, Vec<Named>>,
    indexes: RefCell<BTreeMap<Area, Option<Index>>>,
    tallies: RefCell<BTreeMap<Beside, Option<Tallies>>>,
    reasons: Vec<String>,
    reason_numbers: BTreeMap<String, u32>,
    /// The moment `NOW()` gives, as the number of a day since 30 December
    /// 1899.
    pub(crate) now: f64,
    /// Whether the workbook counts days from 1904.
    pub(crate) from_1904: bool,
    work: Slot<u64>,
    nesting: Slot<u32>,
}

impl<'a> Book<'a> {
    /// A workbook with the sheets `sheets`, still without cells.
    pub fn new(
        sheets: Vec<String>,
        strings: Option<Strings<'a>>,
        now: f64,
        from_1904: bool,
    ) -> Self {
        Book {
            sheets: sheets.iter().map(|_| Grid::default()).collect(),
            names_of_sheets: sheets,
            formulas: Vec::new(),
            texts: RefCell::new(Vec::new()),
            letters: Vec::new(),
            above: Vec::new(),
            last: Read::default(),
            strings,
            decoded: RefCell::new(Vec::new()),
            names: BTreeMap::new(),
            indexes: RefCell::new(BTreeMap::new()),
            tallies: RefCell::new(BTreeMap::new()),
            reasons: Vec::new(),
            reason_numbers: BTreeMap::new(),
            now,
            from_1904,
            work: Slot::new(0),
            nesting: Slot::new(0),
        }
    }

    fn sheet_named(&self, name: &str) -> Option<u32> {
        self.names_of_sheets
            .iter()
            .position(|sheet| same_text(sheet, name))
            .map(|at| at as u32)
    }

    /// Puts `text` in the book's list, and gives its number for
    /// [`Held::Text`].
    pub fn keep(&self, text: Rc<str>) -> u32 {
        let mut texts = self.texts.borrow_mut();
        texts.push(Kept::Made(text));
        (texts.len() - 1) as u32
    }

    /// Where the next text that is read begins: for [`Book::read`].
    pub fn mark(&self) -> u32 {
        self.letters.len() as u32
    }

    /// Adds `raw`, a piece of a text as the file has it, to what is read.
    pub fn more(&mut self, raw: &[u8]) {
        crate::xml::unescape(raw, &mut self.letters);
    }

    /// Puts the text read since `mark` in the book's list, and gives its
    /// number for [`Held::Text`].
    pub fn read(&mut self, mark: u32) -> u32 {
        let texts = self.texts.get_mut();
        texts.push(Kept::Read(mark, self.letters.len() as u32));
        (texts.len() - 1) as u32
    }

    /// A new sheet is read: formulas are compared with those above them
    /// in this sheet only.
    pub fn next_sheet(&mut self) {
        self.above.clear();
        self.last = Read::default();
    }

    fn reason(&mut self, why: String) -> u32 {
        if let Some(&number) = self.reason_numbers.get(&why) {
            return number;
        }
        self.reasons.push(why.clone());
        let number = self.reasons.len() as u32;
        self.reason_numbers.insert(why, number);
        number
    }

    /// Reads the formula `text`, written for the cell at `row` and `col`,
    /// and gives its number for [`Grid::push`]. One that is not understood
    /// is kept with the reason.
    pub fn formula(&mut self, text: &str, row: u32, col: u32) -> u32 {
        // A formula filled down or across is kept once. Most are seen to be
        // one by their text, without being read.
        let column = col as usize;
        if self.above.len() <= column {
            self.above.resize_with(column + 1, Read::default);
        }
        let mut known = None;
        for read in [&self.above[column], &self.last] {
            if let Some(formula) = read.formula
                && formula::filled(
                    read.text.as_bytes(),
                    text.as_bytes(),
                    i64::from(row) - i64::from(read.row),
                    i64::from(col) - i64::from(read.col),
                )
            {
                known = Some(formula);
                break;
            }
        }
        let number = match known {
            Some(number) => number,
            None => self.fresh(text, row, col),
        };
        if matches!(self.formulas.get(number as usize), Some(Ok(_))) {
            self.above[column].set(number, row, col, text);
            self.last.set(number, row, col, text);
        }
        number
    }

    /// Reads a formula, and gives the number of one that it is, moved, if
    /// there is one above it or before it.
    fn fresh(&mut self, text: &str, row: u32, col: u32) -> u32 {
        let read = formula::read(text, &|name| self.sheet_named(name));
        let formula = match read {
            Ok(node) => {
                for earlier in [self.above[col as usize].formula, self.last.formula] {
                    if let Some(earlier) = earlier
                        && let Some(Ok(known)) = self.formulas.get(earlier as usize)
                        && formula::moved(
                            &known.node,
                            &node,
                            i64::from(row) - i64::from(known.row),
                            i64::from(col) - i64::from(known.col),
                        )
                    {
                        return earlier;
                    }
                }
                Ok(Formula { node, row, col })
            }
            Err(why) => Err(self.reason(why)),
        };
        self.formulas.push(formula);
        (self.formulas.len() - 1) as u32
    }

    /// A formula that cannot be computed, for the reason `why`.
    pub fn refused(&mut self, why: &str) -> u32 {
        let reason = self.reason(why.to_string());
        self.formulas.push(Err(reason));
        (self.formulas.len() - 1) as u32
    }

    /// Notes the name `name` the workbook defines as `text`, for the sheet
    /// `sheet` or for all.
    pub fn name(&mut self, name: &str, sheet: Option<u32>, text: &str) {
        fn fixed(node: &Node) -> bool {
            let corner = |c: &Corner| c.row_fixed && c.col_fixed;
            match node {
                Node::Cell(place) | Node::Area(place) => corner(&place.from) && corner(&place.to),
                Node::Negated(inner) | Node::Percent(inner) => fixed(inner),
                Node::Two(_, left, right) => fixed(left) && fixed(right),
                Node::Call(_, arguments) => arguments.iter().all(fixed),
                _ => true,
            }
        }
        let read = formula::read(text, &|sheet| self.sheet_named(sheet)).and_then(|node| {
            if fixed(&node) {
                Ok(Rc::new(node))
            } else {
                Err(format!(
                    "the name {name} means other cells for every cell that uses it"
                ))
            }
        });
        self.names
            .entry(name.to_lowercase())
            .or_default()
            .push((sheet, read.map_err(|why| format!("the name {name}: {why}"))));
    }

    fn named(&self, name: &str, sheet: u32) -> Outcome<Rc<Node>> {
        let Some(all) = self.names.get(name) else {
            // A word that is no name of the workbook: an error for Excel too.
            return Err(Fault::Name.into());
        };
        let found = all
            .iter()
            .find(|(of, _)| *of == Some(sheet))
            .or_else(|| all.iter().find(|(of, _)| of.is_none()));
        match found {
            Some((_, Ok(node))) => Ok(node.clone()),
            Some((_, Err(why))) => unsure(why.clone()),
            None => unsure(format!("the name {name}, which another sheet defines")),
        }
    }

    /// The cells `place` means for the formula at `at`.
    fn resolve(&self, place: &Place, at: &At) -> Option<Area> {
        let moved = |corner: &Corner| {
            let row = i64::from(corner.row) + if corner.row_fixed { 0 } else { at.down };
            let col = i64::from(corner.col) + if corner.col_fixed { 0 } else { at.right };
            ((0..ROWS as i64).contains(&row) && (0..COLUMNS as i64).contains(&col))
                .then_some((row as u32, col as u32))
        };
        let (from, to) = (moved(&place.from)?, moved(&place.to)?);
        Some(Area {
            sheet: place.sheet.unwrap_or(at.sheet),
            top: from.0.min(to.0),
            left: from.1.min(to.1),
            bottom: from.0.max(to.0),
            right: from.1.max(to.1),
        })
    }

    /// The text a cell holds, if it holds one.
    pub fn text_of(&self, held: Held) -> Rc<str> {
        match held {
            Held::Text(number) => {
                let mut texts = self.texts.borrow_mut();
                let Some(kept) = texts.get_mut(number as usize) else {
                    return "".into();
                };
                if let Kept::Read(from, to) = *kept {
                    let read = self.letters.get(from as usize..to as usize);
                    *kept = Kept::Made(String::from_utf8_lossy(read.unwrap_or_default()).into());
                }
                match kept {
                    Kept::Made(text) => text.clone(),
                    Kept::Read(..) => "".into(),
                }
            }
            Held::Shared(number) => {
                let mut decoded = self.decoded.borrow_mut();
                let at = number as usize;
                if let Some(Some(text)) = decoded.get(at) {
                    return text.clone();
                }
                // A number no string has is not kept: the table would grow
                // up to it.
                let Some(text) = self.strings.as_ref().and_then(|s| s.text(at)) else {
                    return "".into();
                };
                let text: Rc<str> = text.into();
                if decoded.len() <= at {
                    decoded.resize(at + 1, None);
                }
                decoded[at] = Some(text.clone());
                text
            }
            _ => "".into(),
        }
    }

    fn seen(&self, cell: &Cell) -> Outcome<Value> {
        if cell.state != DONE {
            return unsure("a formula that needs its own result (a circular reference)");
        }
        Ok(match cell.held {
            Held::Empty => Value::Empty,
            Held::Number(n) => Value::Number(n),
            Held::Truth(truth) => Value::Truth(truth),
            Held::Fault(fault) => Value::Fault(fault),
            Held::Failed(_) => return Err(Stop::Depends.into()),
            held => Value::Text(self.text_of(held)),
        })
    }

    fn spend(&self, cells: u64) -> Outcome<()> {
        let work = self.work.get() + cells;
        self.work.set(work);
        if work > WORK {
            return Err(Stop::Over.into());
        }
        Ok(())
    }

    /// What the cell holds.
    pub(crate) fn value(&self, sheet: u32, row: u32, col: u32) -> Outcome<Value> {
        self.spend(1)?;
        let Some(grid) = self.sheets.get(sheet as usize) else {
            return Err(Fault::Ref.into());
        };
        match grid.find(row, col) {
            Some(at) => self.seen(&grid.cells[at]),
            None => Ok(Value::Empty),
        }
    }

    /// Calls `each` for every cell of `area` that holds something, row by
    /// row, until it says `true`.
    pub(crate) fn each(
        &self,
        area: &Area,
        each: &mut dyn FnMut(u32, u32, Value) -> Outcome<bool>,
    ) -> Outcome<()> {
        let Some(grid) = self.sheets.get(area.sheet as usize) else {
            return Err(Fault::Ref.into());
        };
        let first = grid.rows.partition_point(|r| r.0 < area.top);
        for at in first..grid.rows.len() {
            let row = grid.rows[at].0;
            if row > area.bottom {
                break;
            }
            let cells = grid.row(at);
            let from = if area.left == 0 {
                0
            } else {
                cells.partition_point(|c| u32::from(c.col) < area.left)
            };
            let mut read = 0;
            for cell in &cells[from..] {
                if u32::from(cell.col) > area.right {
                    break;
                }
                read += 1;
                if matches!(cell.held, Held::Empty) && cell.state == DONE {
                    continue;
                }
                if each(row, u32::from(cell.col), self.seen(cell)?)? {
                    self.spend(read)?;
                    return Ok(());
                }
            }
            self.spend(read + 1)?;
        }
        Ok(())
    }

    /// The row of the first cell of the column `area` that holds `wanted`,
    /// exactly. A column that is asked a second time gets an index.
    pub(crate) fn first_in_column(&self, area: &Area, wanted: &Value) -> Outcome<Option<u32>> {
        let Some(wanted_key) = key(wanted) else {
            return Ok(None);
        };
        let known = self.indexes.borrow().get(area).cloned();
        match known {
            Some(Some(index)) => Ok(index.get(&wanted_key).copied()),
            Some(None) => {
                let mut index = BTreeMap::new();
                self.each(area, &mut |row, _, value| {
                    if let Some(key) = key(&value) {
                        index.entry(key).or_insert(row);
                    }
                    Ok(false)
                })?;
                let found = index.get(&wanted_key).copied();
                self.indexes
                    .borrow_mut()
                    .insert(*area, Some(Rc::new(index)));
                Ok(found)
            }
            None => {
                self.indexes.borrow_mut().insert(*area, None);
                let mut found = None;
                self.each(area, &mut |row, _, value| {
                    if key(&value).as_ref() == Some(&wanted_key) {
                        found = Some(row);
                    }
                    Ok(found.is_some())
                })?;
                Ok(found)
            }
        }
    }

    /// What the cells of `range` that hold the text `wanted`, in small
    /// letters, have beside them in `values`: for `SUMIF` with a text, which
    /// a sheet often has in every row. `None` the first time a pair of
    /// ranges is asked: the cells are then read one by one.
    pub(crate) fn tally(
        &self,
        range: &Area,
        values: Option<&Area>,
        wanted: &str,
    ) -> Outcome<Option<Tally>> {
        let pair = (*range, values.copied());
        let known = self.tallies.borrow().get(&pair).cloned();
        let tallies = match known {
            Some(Some(tallies)) => tallies,
            None => {
                self.tallies.borrow_mut().insert(pair, None);
                return Ok(None);
            }
            Some(None) => {
                let mut tallies: BTreeMap<String, Tally> = BTreeMap::new();
                self.each(range, &mut |row, col, value| {
                    let Value::Text(text) = value else {
                        return Ok(false);
                    };
                    let tally = tallies.entry(fold(&text)).or_default();
                    tally.cells += 1.0;
                    if let Some(values) = values {
                        let beside = self.value(
                            values.sheet,
                            values.top + (row - range.top),
                            values.left + (col - range.left),
                        )?;
                        match beside {
                            Value::Number(n) => {
                                tally.sum = sum(tally.sum, n);
                                tally.numbers += 1.0;
                            }
                            Value::Fault(fault) => {
                                tally.fault.get_or_insert(fault);
                            }
                            _ => {}
                        }
                    }
                    Ok(false)
                })?;
                let tallies = Rc::new(tallies);
                self.tallies
                    .borrow_mut()
                    .insert(pair, Some(tallies.clone()));
                tallies
            }
        };
        Ok(Some(tallies.get(wanted).copied().unwrap_or_default()))
    }

    /// The node as one value. A cell's error is a value here; an error
    /// that computing makes ends it.
    pub(crate) fn eval(&self, node: &Node, at: &At) -> Outcome<Value> {
        Ok(match node {
            Node::Number(n) => Value::Number(*n),
            Node::Text(text) => Value::Text(text.clone()),
            Node::Truth(truth) => Value::Truth(*truth),
            Node::Fault(fault) => return Err(Halt::Fault(*fault)),
            Node::Missing => Value::Empty,
            Node::Cell(place) | Node::Area(place) => {
                let area = self.resolve(place, at).ok_or(Fault::Ref)?;
                if !area.one() {
                    return unsure(
                        "a range where one value is expected (an array formula, perhaps)",
                    );
                }
                self.value(area.sheet, area.top, area.left)?
            }
            Node::Name(name) => {
                let node = self.named(name, at.sheet)?;
                self.nested(|| self.eval(&node, &at.still()))?
            }
            Node::Negated(inner) => Value::Number(-self.number(&self.eval(inner, at)?)?),
            Node::Percent(inner) => Value::Number(self.number(&self.eval(inner, at)?)? / 100.0),
            Node::Two(operator, left, right) => {
                let left = self.eval(left, at)?;
                let right = self.eval(right, at)?;
                self.two(*operator, &left, &right)?
            }
            Node::Call(function, arguments) => self.call(*function, arguments, at)?,
        })
    }

    /// Runs `inner`, which follows a name, unless names lead to names
    /// without end.
    fn nested<T>(&self, inner: impl FnOnce() -> Outcome<T>) -> Outcome<T> {
        if self.nesting.get() >= 4 {
            return unsure("names that are defined by names, more than four deep");
        }
        self.nesting.set(self.nesting.get() + 1);
        let result = inner();
        self.nesting.set(self.nesting.get() - 1);
        result
    }

    /// The node as a range, if it is one, or as a value.
    pub(crate) fn operand(&self, node: &Node, at: &At) -> Outcome<Result<Area, Value>> {
        match node {
            Node::Cell(place) | Node::Area(place) => {
                Ok(Ok(self.resolve(place, at).ok_or(Fault::Ref)?))
            }
            Node::Name(name) => {
                let node = self.named(name, at.sheet)?;
                self.nested(|| self.operand(&node, &at.still()))
            }
            other => Ok(Err(self.eval(other, at)?)),
        }
    }

    /// The node as a value, with an error that computing made as a value
    /// too.
    pub(crate) fn caught(&self, node: &Node, at: &At) -> Outcome<Value> {
        match self.eval(node, at) {
            Err(Halt::Fault(fault)) => Ok(Value::Fault(fault)),
            other => other,
        }
    }

    /// `value` as a number, as the signs of arithmetic take it.
    pub(crate) fn number(&self, value: &Value) -> Outcome<f64> {
        match value {
            Value::Empty => Ok(0.0),
            Value::Number(n) => Ok(*n),
            Value::Truth(truth) => Ok(f64::from(u8::from(*truth))),
            Value::Fault(fault) => Err(Halt::Fault(*fault)),
            Value::Text(text) => self.text_number(text),
        }
    }

    /// The number the text `text` is. A text without a digit is none, for
    /// any program; one that Excel may read as a date or an amount is not
    /// decided here.
    pub(crate) fn text_number(&self, text: &str) -> Outcome<f64> {
        match self.number_in(text) {
            Some(number) => Ok(number),
            None if !text.bytes().any(|b| b.is_ascii_digit()) => Err(Fault::Value.into()),
            None => {
                let shown: String = text.chars().take(24).collect();
                unsure(format!(
                    "the text \"{shown}\", which Excel may or may not read as a number or a date"
                ))
            }
        }
    }

    /// The number a text is, if it is a plain number, a percentage or a
    /// date as `2026-03-01`.
    pub(crate) fn number_in(&self, text: &str) -> Option<f64> {
        let text = text.trim();
        let (body, percent) = match text.strip_suffix('%') {
            Some(body) => (body.trim_end(), true),
            None => (text, false),
        };
        let plain = !body.is_empty()
            && body
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
            && body.bytes().any(|b| b.is_ascii_digit());
        if plain
            && let Ok(number) = body.parse::<f64>()
            && number.is_finite()
        {
            return Some(if percent { number / 100.0 } else { number });
        }
        let (serial, _) = date(text.as_bytes())?;
        Some(if self.from_1904 {
            serial - 1462.0
        } else {
            serial
        })
    }

    /// `value` as a text, as `&` takes it.
    pub(crate) fn text(&self, value: &Value) -> Outcome<Rc<str>> {
        match value {
            Value::Empty => Ok("".into()),
            Value::Number(n) if libre() && *n != 0.0 && !(1e-10..1e15).contains(&n.abs()) => {
                unsure(
                    "a very large or very small number as a text, which LibreOffice writes in its own way",
                )
            }
            Value::Number(n) => Ok(general(*n).into()),
            Value::Text(text) => Ok(text.clone()),
            // A truth is the number 1 or 0 to LibreOffice.
            Value::Truth(truth) if libre() => Ok(if *truth { "1" } else { "0" }.into()),
            Value::Truth(true) => Ok("TRUE".into()),
            Value::Truth(false) => Ok("FALSE".into()),
            Value::Fault(fault) => Err(Halt::Fault(*fault)),
        }
    }

    /// `value` as a condition.
    pub(crate) fn truth(&self, value: &Value) -> Outcome<bool> {
        match value {
            Value::Empty => Ok(false),
            Value::Number(n) => Ok(*n != 0.0),
            Value::Truth(truth) => Ok(*truth),
            Value::Fault(fault) => Err(Halt::Fault(*fault)),
            Value::Text(text) if text.eq_ignore_ascii_case("true") => Ok(true),
            Value::Text(text) if text.eq_ignore_ascii_case("false") => Ok(false),
            Value::Text(_) => Err(Fault::Value.into()),
        }
    }

    fn two(&self, operator: Operator, left: &Value, right: &Value) -> Outcome<Value> {
        let numbers = || -> Outcome<(f64, f64)> { Ok((self.number(left)?, self.number(right)?)) };
        let number = |n: f64| {
            if n.abs() <= crate::formula::LARGEST {
                Ok(Value::Number(n))
            } else {
                Err(Halt::Fault(Fault::Num))
            }
        };
        match operator {
            // LibreOffice corrects every addition, Excel the last one.
            Operator::Add => {
                let (a, b) = numbers()?;
                number(if libre() { sum(a, b) } else { a + b })
            }
            Operator::Subtract => {
                let (a, b) = numbers()?;
                number(if libre() { sum(a, -b) } else { a - b })
            }
            Operator::AddLast => {
                let (a, b) = numbers()?;
                number(sum(a, b))
            }
            Operator::SubtractLast => {
                let (a, b) = numbers()?;
                number(sum(a, -b))
            }
            Operator::Multiply => {
                let (a, b) = numbers()?;
                number(a * b)
            }
            Operator::Divide => {
                let (a, b) = numbers()?;
                if b == 0.0 {
                    return Err(Fault::Div0.into());
                }
                number(a / b)
            }
            Operator::Power => {
                let (a, b) = numbers()?;
                power(a, b).map(Value::Number)
            }
            Operator::Join => {
                let (a, b) = (self.text(left)?, self.text(right)?);
                Ok(Value::Text(format!("{a}{b}").into()))
            }
            Operator::Equal => Ok(Value::Truth(same(left, right)?)),
            Operator::Unequal => Ok(Value::Truth(!same(left, right)?)),
            Operator::Less => Ok(Value::Truth(compare(left, right)? == Ordering::Less)),
            Operator::LessOrEqual => Ok(Value::Truth(compare(left, right)? != Ordering::Greater)),
            Operator::Greater => Ok(Value::Truth(compare(left, right)? == Ordering::Greater)),
            Operator::GreaterOrEqual => Ok(Value::Truth(compare(left, right)? != Ordering::Less)),
        }
    }

    /// The ranges the node names, for the formula at `at`.
    fn places(&self, node: &Node, at: &At, depth: u32, out: &mut Vec<Area>) {
        match node {
            Node::Cell(place) | Node::Area(place) => out.extend(self.resolve(place, at)),
            Node::Name(name) if depth < 5 => {
                if let Ok(node) = self.named(name, at.sheet) {
                    self.places(&node, &at.still(), depth + 1, out);
                }
            }
            Node::Negated(inner) | Node::Percent(inner) => self.places(inner, at, depth, out),
            Node::Two(_, left, right) => {
                self.places(left, at, depth, out);
                self.places(right, at, depth, out);
            }
            Node::Call(_, arguments) => {
                for argument in arguments {
                    self.places(argument, at, depth, out);
                }
            }
            _ => {}
        }
    }

    fn at(&self, sheet: u32, cell: u32) -> Option<(At, &Formula)> {
        let grid = &self.sheets[sheet as usize];
        let held = &grid.cells[cell as usize];
        let formula = self.formulas.get(held.formula as usize)?.as_ref().ok()?;
        let row_at = grid.rows.partition_point(|r| r.1 <= cell) - 1;
        let (row, col) = (grid.rows[row_at].0, u32::from(held.col));
        Some((
            At {
                sheet,
                row,
                col,
                down: i64::from(row) - i64::from(formula.row),
                right: i64::from(col) - i64::from(formula.col),
            },
            formula,
        ))
    }

    /// A formula among `areas` that is not computed yet, from where `frame`
    /// stopped looking.
    fn waiting(&self, areas: &[Area], frame: &mut Frame) -> Option<(u32, u32)> {
        while (frame.area as usize) < areas.len() {
            let area = &areas[frame.area as usize];
            let grid = &self.sheets[area.sheet as usize];
            let columns = grid.waiting.len() as u32;
            let any = (area.left..columns.min(area.right.saturating_add(1)))
                .any(|col| grid.waiting[col as usize] > 0);
            if any {
                let top = area.top.max(frame.row);
                let first = grid.rows.partition_point(|r| r.0 < top);
                for at in first..grid.rows.len() {
                    let row = grid.rows[at].0;
                    if row > area.bottom {
                        break;
                    }
                    let left = if row == frame.row {
                        area.left.max(frame.col)
                    } else {
                        area.left
                    };
                    let cells = grid.row(at);
                    let from = cells.partition_point(|c| u32::from(c.col) < left);
                    for (within, cell) in cells[from..].iter().enumerate() {
                        if u32::from(cell.col) > area.right {
                            break;
                        }
                        if cell.state == NEW {
                            frame.row = row;
                            frame.col = u32::from(cell.col) + 1;
                            return Some((area.sheet, grid.rows[at].1 + (from + within) as u32));
                        }
                    }
                }
            }
            frame.area += 1;
            frame.row = 0;
            frame.col = 0;
        }
        None
    }

    fn settle(&self, sheet: u32, cell: u32) -> Result<Value, Stop> {
        let Some((at, formula)) = self.at(sheet, cell) else {
            return Err(Stop::Depends);
        };
        match self.eval(&formula.node, &at) {
            // A formula that gives an empty cell gives 0.
            Ok(Value::Empty) => Ok(Value::Number(0.0)),
            Ok(Value::Text(text)) if text.len() > 32_767 && text.chars().count() > 32_767 => {
                Ok(Value::Fault(Fault::Value))
            }
            Ok(Value::Number(n)) if !n.is_finite() => Ok(Value::Fault(Fault::Num)),
            Ok(value) => Ok(value),
            Err(Halt::Fault(fault)) => Ok(Value::Fault(fault)),
            Err(Halt::Stop(stop)) => Err(stop),
        }
    }

    fn begin(&mut self, sheet: u32, cell: u32) {
        let grid = &mut self.sheets[sheet as usize];
        let held = &mut grid.cells[cell as usize];
        held.state = BUSY;
        grid.waiting[usize::from(held.col)] -= 1;
    }

    /// Computes every formula, each after the cells it uses.
    pub fn compute(&mut self) -> Result<(), Error> {
        let mut stack: Vec<Frame> = Vec::new();
        let mut areas = Vec::new();
        for sheet in 0..self.sheets.len() as u32 {
            for cell in 0..self.sheets[sheet as usize].cells.len() as u32 {
                if self.sheets[sheet as usize].cells[cell as usize].state != NEW {
                    continue;
                }
                self.begin(sheet, cell);
                stack.push(Frame::new(sheet, cell));
                while let Some(frame) = stack.last_mut() {
                    areas.clear();
                    if let Some((at, formula)) = self.at(frame.sheet, frame.cell) {
                        self.places(&formula.node, &at, 0, &mut areas);
                    }
                    if let Some((sheet, cell)) = self.waiting(&areas, frame) {
                        self.begin(sheet, cell);
                        stack.push(Frame::new(sheet, cell));
                        continue;
                    }
                    let (sheet, cell) = (frame.sheet, frame.cell);
                    stack.pop();
                    let formula = self.sheets[sheet as usize].cells[cell as usize].formula;
                    let refused = match self.formulas.get(formula as usize) {
                        Some(Err(reason)) => Some(*reason),
                        _ => None,
                    };
                    let held = match refused {
                        Some(reason) => Held::Failed(reason),
                        None => match self.settle(sheet, cell) {
                            Ok(Value::Number(n)) => Held::Number(n),
                            Ok(Value::Text(text)) => Held::Text(self.keep(text)),
                            Ok(Value::Truth(truth)) => Held::Truth(truth),
                            Ok(Value::Fault(fault)) => Held::Fault(fault),
                            Ok(Value::Empty) => Held::Number(0.0),
                            Err(Stop::Depends) => Held::Failed(0),
                            Err(Stop::Why(why)) => Held::Failed(self.reason(why)),
                            Err(Stop::Over) => {
                                return Err(Error::new(
                                    "the formulas of this workbook read more cells than a command here can: a task for a Container",
                                ));
                            }
                        },
                    };
                    let done = &mut self.sheets[sheet as usize].cells[cell as usize];
                    done.held = held;
                    done.state = DONE;
                }
            }
        }
        Ok(())
    }

    /// The row and the column of the cell `cell` of the sheet `sheet`.
    pub fn place(&self, sheet: u32, cell: u32) -> (u32, u32) {
        let grid = &self.sheets[sheet as usize];
        let row = grid.rows.partition_point(|r| r.1 <= cell).saturating_sub(1);
        (grid.rows[row].0, u32::from(grid.cells[cell as usize].col))
    }

    /// What the cell `cell` of the sheet `sheet` holds after
    /// [`Book::compute`].
    pub fn shown(&self, sheet: u32, cell: u32) -> Shown<'_> {
        let held = self.sheets[sheet as usize].cells[cell as usize].held;
        match held {
            Held::Number(n) => Shown::Number(n),
            Held::Truth(truth) => Shown::Truth(truth),
            Held::Fault(fault) => Shown::Fault(fault),
            Held::Failed(0) => Shown::Nothing(None),
            Held::Failed(reason) => Shown::Nothing(
                self.reasons
                    .get(reason as usize - 1)
                    .map(|reason| reason.as_str()),
            ),
            Held::Empty => Shown::Text("".into()),
            held => Shown::Text(self.text_of(held)),
        }
    }
}

impl At {
    /// The same cell, for a formula that is not moved: a name's.
    fn still(&self) -> At {
        At {
            down: 0,
            right: 0,
            ..*self
        }
    }
}

/// A formula that waits for the cells it uses: where the search for the
/// next of them goes on.
struct Frame {
    sheet: u32,
    cell: u32,
    area: u32,
    row: u32,
    col: u32,
}

impl Frame {
    fn new(sheet: u32, cell: u32) -> Self {
        Frame {
            sheet,
            cell,
            area: 0,
            row: 0,
            col: 0,
        }
    }
}

/// Whether two numbers are the same in the 15 digits a sheet keeps.
pub(crate) fn near(a: f64, b: f64) -> bool {
    if libre() {
        return approx(a, b);
    }
    a == b || (a - b).abs() <= a.abs().max(b.abs()) * 1e-15
}

/// The sum, which is 0 where only the last of 15 digits is left of it:
/// `0.1+0.2-0.3` is 0 in a sheet.
pub(crate) fn sum(a: f64, b: f64) -> f64 {
    if libre() {
        return if (a < 0.0) != (b < 0.0) && approx(a, -b) {
            0.0
        } else {
            a + b
        };
    }
    let sum = a + b;
    if sum != 0.0 && sum.abs() < a.abs().max(b.abs()) * 1e-15 {
        0.0
    } else {
        sum
    }
}

pub(crate) fn power(a: f64, b: f64) -> Outcome<f64> {
    if libre() && a == 0.0 {
        return if b == 0.0 {
            Ok(1.0)
        } else if b < 0.0 {
            Err(Fault::Num.into())
        } else {
            Ok(0.0)
        };
    }
    if a == 0.0 && b == 0.0 {
        return Err(Fault::Num.into());
    }
    if a == 0.0 && b < 0.0 {
        return Err(Fault::Div0.into());
    }
    // A root of a negative number is one where the root is odd:
    // `(-8)^(1/3)` is -2 in Excel.
    let root = (1.0 / b).round();
    let result = if a < 0.0 && b.fract() != 0.0 {
        if root.abs() < 1e15 && root % 2.0 != 0.0 && 1.0 / root == b {
            -(-a).powf(b)
        } else {
            return Err(Fault::Num.into());
        }
    } else {
        a.powf(b)
    };
    if result.abs() <= crate::formula::LARGEST {
        Ok(result)
    } else {
        Err(Fault::Num.into())
    }
}

/// A text in small letters, as texts are compared.
pub(crate) fn fold(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        folded(text).collect()
    }
}

fn folded(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_lowercase)
}

/// Whether two texts are the same but for capitals.
pub(crate) fn same_text(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a == b || folded(a).eq(folded(b))
}

/// Whether two values are equal, as `=` has it.
pub(crate) fn same(a: &Value, b: &Value) -> Outcome<bool> {
    let (a, b) = (&plain(a), &plain(b));
    Ok(match (a, b) {
        (Value::Fault(fault), _) | (_, Value::Fault(fault)) => return Err(Halt::Fault(*fault)),
        (Value::Empty, Value::Empty) => true,
        (Value::Empty, Value::Number(n)) | (Value::Number(n), Value::Empty) => *n == 0.0,
        (Value::Empty, Value::Text(text)) | (Value::Text(text), Value::Empty) => text.is_empty(),
        (Value::Empty, Value::Truth(truth)) | (Value::Truth(truth), Value::Empty) => !truth,
        (Value::Number(a), Value::Number(b)) => near(*a, *b),
        (Value::Text(a), Value::Text(b)) => same_text(a, b),
        (Value::Truth(a), Value::Truth(b)) => a == b,
        _ => false,
    })
}

/// A value as it is compared: a truth is a number to LibreOffice.
fn plain(value: &Value) -> Value {
    match value {
        Value::Truth(truth) if libre() => Value::Number(f64::from(u8::from(*truth))),
        value => value.clone(),
    }
}

/// Which of two texts comes first. Decided for letters a to z and digits;
/// for other signs a sheet's order is the language's, and is not guessed.
pub(crate) fn order_of_texts(a: &str, b: &str) -> Outcome<Ordering> {
    let (mut left, mut right) = (folded(a), folded(b));
    loop {
        return match (left.next(), right.next()) {
            (None, None) => Ok(Ordering::Equal),
            (None, Some(_)) => Ok(Ordering::Less),
            (Some(_), None) => Ok(Ordering::Greater),
            (Some(x), Some(y)) if x == y => continue,
            (Some(x), Some(y)) if x.is_ascii_alphanumeric() && y.is_ascii_alphanumeric() => {
                Ok(x.cmp(&y))
            }
            _ => unsure("the order of two texts that differ in a sign or a letter outside a to z"),
        };
    }
}

/// Which of two values comes first, as `<` has it: numbers, then texts,
/// then `FALSE` and `TRUE`.
pub(crate) fn compare(a: &Value, b: &Value) -> Outcome<Ordering> {
    let (a, b) = (&plain(a), &plain(b));
    let rank = |value: &Value| match value {
        Value::Text(_) => 1,
        Value::Truth(_) => 2,
        _ => 0,
    };
    Ok(match (a, b) {
        (Value::Fault(fault), _) | (_, Value::Fault(fault)) => return Err(Halt::Fault(*fault)),
        (Value::Empty, Value::Empty) => Ordering::Equal,
        (Value::Empty, Value::Text(text)) => "".len().cmp(&text.len()),
        (Value::Text(text), Value::Empty) => text.len().cmp(&0),
        (Value::Empty, Value::Truth(truth)) => false.cmp(truth),
        (Value::Truth(truth), Value::Empty) => truth.cmp(&false),
        (Value::Text(a), Value::Text(b)) => order_of_texts(a, b)?,
        (Value::Truth(a), Value::Truth(b)) => a.cmp(b),
        (Value::Empty | Value::Number(_), Value::Empty | Value::Number(_)) => {
            let number = |value: &Value| match value {
                Value::Number(n) => *n,
                _ => 0.0,
            };
            let (a, b) = (number(a), number(b));
            if near(a, b) {
                Ordering::Equal
            } else {
                a.partial_cmp(&b).unwrap_or(Ordering::Equal)
            }
        }
        _ => rank(a).cmp(&rank(b)),
    })
}

/// A number as a text, in up to 15 digits: `0.1+0.2` is `0.3`.
pub fn general(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return "0".to_string();
    }
    let written = format!("{:.14e}", n.abs());
    let (mantissa, exponent) = written.split_once('e').unwrap_or((&written, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let mut out = String::new();
    if n < 0.0 {
        out.push('-');
    }
    // In full up to 20 characters, as Excel writes a number into a text.
    let long = !libre() && exponent < 0 && digits.len() as i32 - exponent + 1 > 20;
    if exponent >= 20 || long {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push_str(if exponent < 0 { "E-" } else { "E+" });
        out.push_str(&format!("{:02}", exponent.abs()));
    } else if exponent < 0 {
        out.push_str("0.");
        for _ in 0..(-exponent - 1) {
            out.push('0');
        }
        out.push_str(digits);
    } else {
        let whole = exponent as usize + 1;
        if digits.len() <= whole {
            out.push_str(digits);
            for _ in digits.len()..whole {
                out.push('0');
            }
        } else {
            out.push_str(&digits[..whole]);
            out.push('.');
            out.push_str(&digits[whole..]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_string_that_is_not_there_is_no_text() {
        let strings = Strings::read(b"<sst><si><t>one</t></si><si><t>two</t></si></sst>");
        let book = Book::new(Vec::new(), Some(strings), 0.0, false);
        assert_eq!(&*book.text_of(Held::Shared(1)), "two");
        assert_eq!(&*book.text_of(Held::Shared(1)), "two");
        // Not a table of four thousand million texts.
        assert_eq!(&*book.text_of(Held::Shared(u32::MAX)), "");
        assert_eq!(&*book.text_of(Held::Shared(2)), "");
        assert_eq!(book.decoded.borrow().len(), 2);
    }
}
