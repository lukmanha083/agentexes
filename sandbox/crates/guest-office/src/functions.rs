//! The functions of formulas: what each gives for its arguments, as Excel
//! does, or no value where that is not known (specification §5.23).

use std::cmp::Ordering;
use std::rc::Rc;

use crate::calc::{
    Area, At, Book, Halt, Outcome, Tally, Value, compare, fold, general, libre, near,
    order_of_texts, power, same, same_text, sum, unsure,
};
use crate::formula::{Fault, Function, Node};
use crate::sheet::{COLUMNS, ROWS};

/// The last day a sheet knows: 31 December 9999.
const LAST_DAY: f64 = 2_958_465.0;
/// 15 October 1582, the first day LibreOffice counts.
const FIRST_DAY: f64 = -115_858.0;
/// Days from 30 December 1899 to 1 January 1970.
const TO_1970: i64 = 25_569;

/// Days from 1 January 1970 to a day of the calendar.
fn days_to(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let of_era = y.rem_euclid(400);
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let of_days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + of_days - 719_468
}

/// The day of the calendar that is so many days from 1 January 1970.
fn day_of(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let m = (5 * of_year + 2) / 153;
    let day = of_year - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in(year: i64, month: i64) -> i64 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    days_to(next_year, next_month, 1) - days_to(year, month, 1)
}

/// `x` to `digits` places, halves away from 0, as a sheet rounds: by the
/// 15 digits it keeps, so that 2.675 to two places is 2.68. `toward` is 0
/// to round to the nearest, -1 toward 0 and 1 away from it.
fn rounded(x: f64, digits: f64, toward: i8) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let digits = digits.clamp(-300.0, 300.0) as i32;
    let scale = 10f64.powi(digits.abs());
    let scaled = if digits >= 0 {
        x.abs() * scale
    } else {
        x.abs() / scale
    };
    if !scaled.is_finite() {
        return x;
    }
    // In the 15 digits a sheet keeps: 114.99999999999999 is 115 there,
    // and 7.99999999999999 is not 8 (Excel's `INT(8-1E-14)` is 7).
    let scaled: f64 = format!("{scaled:.14e}").parse().unwrap_or(scaled);
    let whole = match toward {
        0 => (scaled + 0.5).floor(),
        -1 => scaled.floor(),
        _ => scaled.ceil(),
    };
    let result = if digits >= 0 {
        whole / scale
    } else {
        whole * scale
    };
    if x < 0.0 { -result } else { result }
}

/// Whether `text`, in small letters, is what `pattern` describes: `?` is
/// any character, `*` any number of them, `~` takes the next as it is.
fn like(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        let (literal, width) = match pattern.get(p) {
            Some('~') if p + 1 < pattern.len() => (Some(pattern[p + 1]), 2),
            Some('*') => {
                star = Some((p + 1, t));
                p += 1;
                continue;
            }
            Some('?') => (None, 1),
            Some(c) => (Some(*c), 1),
            None => (Some('\0'), 0),
        };
        if width > 0 && literal.is_none_or(|c| c == text[t]) {
            p += width;
            t += 1;
        } else if let Some((after, from)) = star {
            p = after;
            t = from + 1;
            star = Some((after, from + 1));
        } else {
            return false;
        }
    }
    pattern[p.min(pattern.len())..].iter().all(|c| *c == '*')
}

fn wild(text: &str) -> bool {
    text.contains(['*', '?', '~'])
}

fn chars(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// How a criterion compares.
#[derive(Clone, Copy, PartialEq)]
enum How {
    Equal,
    Unequal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

/// What a criterion compares with.
enum With {
    Number(f64),
    /// A text in small letters, and its characters if it is a pattern.
    Text(String, Option<Vec<char>>),
    Truth(bool),
    /// `""`, which a cell without content and one with an empty text
    /// match, and `"="`, which only the first matches.
    Blank(bool),
}

/// A condition of `SUMIF` and its kind, as `">=10"`.
struct Criterion {
    how: How,
    with: With,
}

impl Criterion {
    fn takes_empty(&self) -> bool {
        matches!(self.matches(&Value::Empty), Ok(true))
    }

    fn matches(&self, value: &Value) -> Outcome<bool> {
        let ordered = |order: Ordering| match self.how {
            How::Less => order == Ordering::Less,
            How::LessOrEqual => order != Ordering::Greater,
            How::Greater => order == Ordering::Greater,
            _ => order != Ordering::Less,
        };
        let equal = match (&self.with, value) {
            (_, Value::Fault(_)) if self.how == How::Unequal => {
                return unsure("whether an error in a range is \"not equal\" to a condition");
            }
            (_, Value::Fault(_)) => return Ok(false),
            (With::Number(n), Value::Number(x)) => {
                if !matches!(self.how, How::Equal | How::Unequal) {
                    return Ok(ordered(if near(*n, *x) {
                        Ordering::Equal
                    } else {
                        x.partial_cmp(n).unwrap_or(Ordering::Equal)
                    }));
                }
                near(*n, *x)
            }
            (With::Number(n), Value::Text(text)) => {
                if !matches!(self.how, How::Equal | How::Unequal) {
                    return Ok(false);
                }
                text.trim().parse::<f64>().is_ok_and(|x| near(*n, x))
            }
            (With::Text(wanted, pattern), Value::Text(text)) => {
                if matches!(self.how, How::Equal | How::Unequal) {
                    match pattern {
                        Some(pattern) => like(pattern, &chars(text)),
                        None => same_text(wanted, text),
                    }
                } else {
                    return Ok(ordered(order_of_texts(text, wanted)?));
                }
            }
            (With::Truth(truth), Value::Truth(x)) => truth == x,
            (With::Blank(_), Value::Empty) => true,
            (With::Blank(only_empty), Value::Text(text)) => !only_empty && text.is_empty(),
            _ => false,
        };
        Ok(match self.how {
            How::Equal => equal,
            How::Unequal => !equal,
            _ => false,
        })
    }
}

/// A text of a month, for `TEXT`.
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn grouped(digits: &str) -> String {
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The whole number below `x`, in the 15 digits a sheet keeps.
fn floor15(x: f64) -> f64 {
    rounded(x, 0.0, if x < 0.0 { 1 } else { -1 })
}

fn whole(n: f64) -> Outcome<i64> {
    if n.is_finite() && n.abs() < 1e15 {
        Ok(n.trunc() as i64)
    } else {
        Err(Fault::Num.into())
    }
}

/// A count or a place in a text: not negative.
fn count_of(n: f64) -> Outcome<usize> {
    if n < 0.0 {
        return Err(Fault::Value.into());
    }
    Ok(whole(n)? as usize)
}

fn finite(n: f64) -> Outcome<Value> {
    if n.abs() <= crate::formula::LARGEST {
        Ok(Value::Number(n))
    } else {
        Err(Fault::Num.into())
    }
}

/// Whether a text is longer than a cell or a formula may hold: Excel counts
/// as `LEN` does, a character beyond the first 65,536 as two.
pub(crate) fn too_long(text: &str) -> bool {
    text.len() > 32_767 && text.encode_utf16().count() > 32_767
}

/// A text a function gives. What Excel does with one of more than 32,767
/// characters is known of the functions that say it themselves (`REPT`,
/// `CONCAT`, `TEXTJOIN`), not of the others.
fn text(text: impl Into<Rc<str>>) -> Outcome<Value> {
    let text = text.into();
    if too_long(&text) {
        return unsure("a text of more than 32,767 characters");
    }
    Ok(Value::Text(text))
}

impl Book<'_> {
    fn one(&self, arguments: &[Node], at_place: usize, at: &At) -> Outcome<Value> {
        match arguments.get(at_place) {
            Some(node) => self.eval(node, at),
            None => Ok(Value::Empty),
        }
    }

    fn num(&self, arguments: &[Node], place: usize, at: &At) -> Outcome<f64> {
        self.number(&self.one(arguments, place, at)?)
    }

    /// The number at `place`, or `otherwise` if the argument is left out.
    fn num_or(&self, arguments: &[Node], place: usize, at: &At, otherwise: f64) -> Outcome<f64> {
        match arguments.get(place) {
            None | Some(Node::Missing) => Ok(otherwise),
            Some(node) => self.number(&self.eval(node, at)?),
        }
    }

    fn txt(&self, arguments: &[Node], place: usize, at: &At) -> Outcome<Rc<str>> {
        self.text(&self.one(arguments, place, at)?)
    }

    fn area(&self, function: Function, node: &Node, at: &At) -> Outcome<Area> {
        match self.operand(node, at)? {
            Ok(area) => Ok(area),
            Err(_) => unsure(format!(
                "{} of something that is not a range of cells",
                function.name()
            )),
        }
    }

    /// The day a number is: year, month and day, and the day of the week
    /// from 0 for Monday.
    fn day(&self, serial: f64) -> Outcome<(i64, i64, i64, i64)> {
        let day = serial.floor();
        // The bounds are days of the calendar: a workbook that counts from
        // 1904 has its last day 1462 earlier.
        let later = if self.from_1904 { 1462.0 } else { 0.0 };
        if libre() {
            // LibreOffice counts the days of the calendar, from 30
            // December 1899 and before it, without a 29 February 1900.
            if !(FIRST_DAY..=LAST_DAY + 1.0).contains(&(day + later)) {
                return unsure(
                    "a day before 15 October 1582 or after the year 9999, in LibreOffice",
                );
            }
            let day = day as i64 + if self.from_1904 { 1462 } else { 0 };
            let (y, m, d) = day_of(day - TO_1970);
            return Ok((y, m, d, (day + 5).rem_euclid(7)));
        }
        if !(0.0..=LAST_DAY - later).contains(&day) {
            return Err(Fault::Num.into());
        }
        let day = day as i64;
        if self.from_1904 {
            let (y, m, d) = day_of(day + 1462 - TO_1970);
            return Ok((y, m, d, (day + 1462 + 5).rem_euclid(7)));
        }
        let weekday = (day + 5).rem_euclid(7);
        // A sheet has a 29 February 1900, which there was not, and counts
        // the days before it one further.
        let (y, m, d) = match day {
            0 => (1900, 1, 0),
            60 => (1900, 2, 29),
            1..=59 => day_of(day + 1 - TO_1970),
            _ => day_of(day - TO_1970),
        };
        Ok((y, m, d, weekday))
    }

    /// The number of a day; months and days beyond their ends count on.
    fn serial(&self, year: i64, month: i64, day: i64) -> Outcome<f64> {
        if year.abs() > 20_000 || month.abs() > 200_000 || day.abs() > 4_000_000 {
            return Err(Fault::Num.into());
        }
        let months = year * 12 + month - 1;
        // The first of the month, then the days: Excel's February 1900
        // has 29 of them, so `DATE(1900,2,29)` is day 60.
        let mut serial = days_to(months.div_euclid(12), months.rem_euclid(12) + 1, 1) + TO_1970;
        // The bounds are days of the calendar, as in `day`.
        let later = if self.from_1904 { 1462 } else { 0 };
        if libre() {
            serial += day - 1;
            return if (serial as f64) < FIRST_DAY || serial as f64 > LAST_DAY + 1.0 {
                unsure("a day before 15 October 1582 or after the year 9999, in LibreOffice")
            } else {
                Ok((serial - later) as f64)
            };
        }
        if self.from_1904 {
            serial -= 1462;
        } else if serial < 61 {
            serial -= 1;
        }
        serial += day - 1;
        if serial < 0 || (serial + later) as f64 > LAST_DAY {
            return Err(Fault::Num.into());
        }
        Ok(serial as f64)
    }

    /// Calls `take` for every number among the arguments, as `SUM` reads
    /// them: of a range the numbers, of a value what it is as a number.
    fn numbers(&self, arguments: &[Node], at: &At, take: &mut dyn FnMut(f64)) -> Outcome<()> {
        for node in arguments {
            match self.operand(node, at)? {
                Ok(area) => self.each(&area, &mut |_, _, value| match value {
                    Value::Number(n) => {
                        take(n);
                        Ok(false)
                    }
                    Value::Fault(fault) => Err(fault.into()),
                    _ => Ok(false),
                })?,
                // LibreOffice takes no text among the arguments.
                Err(Value::Text(_)) if libre() => return Err(Fault::Value.into()),
                Err(value) => take(self.number(&value)?),
            }
        }
        Ok(())
    }

    fn list(&self, arguments: &[Node], at: &At) -> Outcome<Vec<f64>> {
        let mut all = Vec::new();
        self.numbers(arguments, at, &mut |n| all.push(n))?;
        Ok(all)
    }

    fn criterion(&self, value: &Value) -> Outcome<Criterion> {
        let (how, rest) = match value {
            Value::Number(n) => {
                return Ok(Criterion {
                    how: How::Equal,
                    with: With::Number(*n),
                });
            }
            Value::Empty => {
                return Ok(Criterion {
                    how: How::Equal,
                    with: With::Number(0.0),
                });
            }
            Value::Truth(truth) => {
                return Ok(Criterion {
                    how: How::Equal,
                    with: With::Truth(*truth),
                });
            }
            Value::Fault(fault) => return Err(Halt::Fault(*fault)),
            Value::Text(text) => {
                let signs = [
                    (">=", How::GreaterOrEqual),
                    ("<=", How::LessOrEqual),
                    ("<>", How::Unequal),
                    (">", How::Greater),
                    ("<", How::Less),
                    ("=", How::Equal),
                ];
                match signs.iter().find(|(sign, _)| text.starts_with(sign)) {
                    Some((sign, how)) => (*how, (&text[sign.len()..], true)),
                    None => (How::Equal, (&text[..], false)),
                }
            }
        };
        let (rest, signed) = rest;
        let with = if rest.is_empty() {
            With::Blank(signed && how == How::Equal)
        } else if let Some(number) = self.number_in(rest) {
            With::Number(number)
        } else if rest.eq_ignore_ascii_case("true") || rest.eq_ignore_ascii_case("false") {
            With::Truth(rest.eq_ignore_ascii_case("true"))
        } else if rest.bytes().any(|b| b.is_ascii_digit())
            && !rest
                .chars()
                .any(|c| c.is_alphabetic() || wild(&c.to_string()))
        {
            return unsure(format!(
                "the condition \"{rest}\", which Excel may or may not read as a number or a date"
            ));
        } else if rest.starts_with('#') {
            return unsure("a condition that is an error value");
        } else {
            With::Text(fold(rest), wild(rest).then(|| chars(rest)))
        };
        Ok(Criterion { how, with })
    }

    /// Calls `take` for every place where all `tests` hold: with the
    /// number that `values` has there, or with 1 if there is none.
    fn conditional(
        &self,
        values: Option<Area>,
        tests: &[(Area, Criterion)],
        take: &mut dyn FnMut(f64),
    ) -> Outcome<()> {
        let Some((first, _)) = tests.first() else {
            return Err(Fault::Value.into());
        };
        let shape = (first.rows(), first.columns());
        if tests
            .iter()
            .map(|(area, _)| area)
            .chain(values.iter())
            .any(|area| (area.rows(), area.columns()) != shape)
        {
            return Err(Fault::Value.into());
        }
        let holds = |down: u32, right: u32, but: usize| -> Outcome<bool> {
            for (number, (area, criterion)) in tests.iter().enumerate() {
                if number != but
                    && !criterion.matches(&self.value(
                        area.sheet,
                        area.top + down,
                        area.left + right,
                    )?)?
                {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        if let Some(values) = values {
            return self.each(&values, &mut |row, col, value| {
                if holds(row - values.top, col - values.left, usize::MAX)? {
                    match value {
                        Value::Number(n) => take(n),
                        Value::Fault(fault) => return Err(fault.into()),
                        _ => {}
                    }
                }
                Ok(false)
            });
        }
        // Counting. A range is read by its cells that hold something; if
        // every condition holds for a cell without content, the cells the
        // ranges do not have count as well.
        match tests.iter().position(|(_, c)| !c.takes_empty()) {
            Some(lead) => {
                let (area, criterion) = &tests[lead];
                self.each(area, &mut |row, col, value| {
                    if criterion.matches(&value)? && holds(row - area.top, col - area.left, lead)? {
                        take(1.0);
                    }
                    Ok(false)
                })
            }
            None => {
                let mut failing = 0.0;
                for (number, (area, _)) in tests.iter().enumerate() {
                    self.each(area, &mut |row, col, _| {
                        let (down, right) = (row - area.top, col - area.left);
                        // Counted with the first range that has the place.
                        for (other, _) in &tests[..number] {
                            let earlier =
                                self.value(other.sheet, other.top + down, other.left + right)?;
                            if earlier != Value::Empty {
                                return Ok(false);
                            }
                        }
                        if !holds(down, right, usize::MAX)? {
                            failing += 1.0;
                        }
                        Ok(false)
                    })?;
                }
                take(f64::from(shape.0) * f64::from(shape.1) - failing);
                Ok(())
            }
        }
    }

    /// What one condition that is a plain text finds, from the book's
    /// tallies; `None` if the cells are to be read.
    fn tallied(
        &self,
        values: Option<&Area>,
        tests: &[(Area, Criterion)],
    ) -> Outcome<Option<Tally>> {
        match tests {
            [
                (
                    range,
                    Criterion {
                        how: How::Equal,
                        with: With::Text(wanted, None),
                    },
                ),
            ] => {
                if values
                    .is_some_and(|v| (v.rows(), v.columns()) != (range.rows(), range.columns()))
                {
                    return Ok(None);
                }
                let tally = self.tally(range, values, wanted)?;
                match tally {
                    Some(Tally {
                        fault: Some(fault), ..
                    }) => Err(fault.into()),
                    other => Ok(other),
                }
            }
            _ => Ok(None),
        }
    }

    fn tests(
        &self,
        function: Function,
        pairs: &[Node],
        at: &At,
    ) -> Outcome<Vec<(Area, Criterion)>> {
        if pairs.is_empty() || !pairs.len().is_multiple_of(2) {
            return self.wrong(function);
        }
        pairs
            .chunks(2)
            .map(|pair| {
                let area = self.area(function, &pair[0], at)?;
                Ok((area, self.criterion(&self.eval(&pair[1], at)?)?))
            })
            .collect()
    }

    fn wrong<T>(&self, function: Function) -> Outcome<T> {
        unsure(format!(
            "{} with a number of arguments it does not take",
            function.name()
        ))
    }

    /// The last cell of the column or row `area` that is not after
    /// `wanted` (not before it, if `falling`), where the cells are in
    /// order: what a lookup "by approximation" gives. Excel searches such
    /// a range by halves, and what it finds where the cells are not in
    /// order, or of several kinds, is not known here.
    fn nearest(&self, area: &Area, wanted: &Value, falling: bool) -> Outcome<Option<(u32, u32)>> {
        let wanted = match wanted {
            Value::Empty => Value::Number(0.0),
            Value::Fault(fault) => return Err(Halt::Fault(*fault)),
            other => other.clone(),
        };
        let kind = std::mem::discriminant(&wanted);
        let mut last: Option<Value> = None;
        let mut found = None;
        let mut passed = false;
        self.each(area, &mut |row, col, value| {
            if std::mem::discriminant(&value) != kind {
                return unsure(
                    "a lookup by approximation in a range with values of several kinds",
                );
            }
            if let Some(last) = &last {
                let order = compare(last, &value)?;
                if (!falling && order == Ordering::Greater) || (falling && order == Ordering::Less)
                {
                    return unsure(
                        "a lookup by approximation in a range that is not in order (for an exact one, give FALSE or 0 as the last argument)",
                    );
                }
            }
            let order = compare(&value, &wanted)?;
            let fits = if falling {
                order != Ordering::Less
            } else {
                order != Ordering::Greater
            };
            if fits && !passed {
                found = Some((row, col));
            } else {
                passed = true;
            }
            last = Some(value);
            Ok(false)
        })?;
        Ok(found)
    }

    /// The place in the column or row `area` of the first cell that is
    /// `wanted`; a text with `*` or `?` is a pattern if `patterns`.
    fn exact(&self, area: &Area, wanted: &Value, patterns: bool) -> Outcome<Option<(u32, u32)>> {
        let wanted = match wanted {
            Value::Empty => Value::Number(0.0),
            Value::Fault(fault) => return Err(Halt::Fault(*fault)),
            other => other.clone(),
        };
        let pattern = match &wanted {
            Value::Text(text) if patterns && wild(text) => Some(chars(text)),
            _ => None,
        };
        if pattern.is_none() && area.left == area.right {
            return Ok(self
                .first_in_column(area, &wanted)?
                .map(|row| (row, area.left)));
        }
        let mut found = None;
        self.each(area, &mut |row, col, value| {
            let is = match (&pattern, &value) {
                (Some(pattern), Value::Text(text)) => like(pattern, &chars(text)),
                (Some(_), _) => false,
                (None, Value::Fault(_)) => false,
                (None, value) => {
                    std::mem::discriminant(value) == std::mem::discriminant(&wanted)
                        && same(value, &wanted)?
                }
            };
            if is {
                found = Some((row, col));
            }
            Ok(is)
        })?;
        Ok(found)
    }

    fn lookup(&self, function: Function, arguments: &[Node], at: &At) -> Outcome<Value> {
        if !(3..=4).contains(&arguments.len()) {
            return self.wrong(function);
        }
        let wanted = self.eval(&arguments[0], at)?;
        let table = self.area(function, &arguments[1], at)?;
        let place = self.num(arguments, 2, at)?;
        let nearly = match arguments.get(3) {
            None | Some(Node::Missing) => true,
            Some(node) => self.truth(&self.eval(node, at)?)?,
        };
        let down = function == Function::VLookup;
        let size = if down { table.columns() } else { table.rows() };
        if place < 1.0 {
            return Err(Fault::Value.into());
        }
        if place >= f64::from(size) + 1.0 {
            return Err(Fault::Ref.into());
        }
        let place = place as u32 - 1;
        let keys = if down {
            Area {
                right: table.left,
                ..table
            }
        } else {
            Area {
                bottom: table.top,
                ..table
            }
        };
        let found = if nearly {
            self.nearest(&keys, &wanted, false)?
        } else {
            self.exact(&keys, &wanted, true)?
        };
        match found {
            None => Err(Fault::Na.into()),
            Some((row, _)) if down => self.value(table.sheet, row, table.left + place),
            Some((_, col)) => self.value(table.sheet, table.top + place, col),
        }
    }

    /// A number as the format of `TEXT` says.
    fn shaped(&self, value: &Value, format: &str) -> Outcome<String> {
        let n = match value {
            Value::Text(text) => match self.number_in(text) {
                Some(n) => n,
                None => return Ok(text.to_string()),
            },
            Value::Truth(truth) => return Ok(if *truth { "TRUE" } else { "FALSE" }.to_string()),
            other => self.number(other)?,
        };
        let unknown = || {
            unsure(format!(
                "the format \"{format}\" of TEXT, which is not one this program writes"
            ))
        };
        if format.eq_ignore_ascii_case("general") {
            return Ok(general(n));
        }
        let small = format.to_ascii_lowercase();
        if !small.contains(['y', 'd', 'h', 's', 'm']) {
            // A number: digits before the point, perhaps in thousands,
            // digits after it, perhaps a percent sign.
            let (body, percent) = match format.strip_suffix('%') {
                Some(body) => (body, true),
                None => (format, false),
            };
            let (before, after) = body.split_once('.').unwrap_or((body, ""));
            let zeros = before.bytes().filter(|b| *b == b'0').count();
            let fits = !before.is_empty()
                && before.bytes().all(|b| matches!(b, b'0' | b'#' | b','))
                && before
                    .trim_start_matches(['#', ','])
                    .bytes()
                    .all(|b| b == b'0' || b == b',')
                && zeros >= 1
                && !before.starts_with(',')
                && !before.ends_with(',')
                && after.bytes().all(|b| b == b'0')
                && after.len() <= 15;
            if !fits {
                return unknown();
            }
            let n = if percent { n * 100.0 } else { n };
            if n.abs() >= 1e15 {
                return unknown();
            }
            let round = rounded(n.abs(), after.len() as f64, 0);
            let written = format!("{:.*}", after.len(), round);
            let (digits, fraction) = written.split_once('.').unwrap_or((&written, ""));
            let mut digits = digits.to_string();
            while digits.len() < zeros {
                digits.insert(0, '0');
            }
            let mut out = String::new();
            if n < 0.0 && round != 0.0 {
                out.push('-');
            }
            if before.contains(',') {
                out.push_str(&grouped(&digits));
            } else {
                out.push_str(&digits);
            }
            if !fraction.is_empty() {
                out.push('.');
                out.push_str(fraction);
            }
            if percent {
                out.push('%');
            }
            return Ok(out);
        }
        // A date or a time.
        if !libre() && !(0.0..=LAST_DAY).contains(&n) {
            return Err(Fault::Value.into());
        }
        let mut pieces: Vec<(char, usize)> = Vec::new();
        let letters: Vec<char> = format.chars().collect();
        let mut i = 0;
        let mut half_days = false;
        while i < letters.len() {
            let c = letters[i].to_ascii_lowercase();
            let rest: String = letters[i..].iter().collect::<String>().to_ascii_lowercase();
            if rest.starts_with("am/pm") {
                pieces.push(('p', 5));
                half_days = true;
                i += 5;
            } else if matches!(c, 'y' | 'm' | 'd' | 'h' | 's') {
                let run = letters[i..]
                    .iter()
                    .take_while(|x| x.to_ascii_lowercase() == c)
                    .count();
                pieces.push((c, run));
                i += run;
            } else if matches!(c, '-' | '/' | '.' | ',' | ':' | ' ') {
                pieces.push(('"', letters[i] as usize));
                i += 1;
            } else if c == '\\' && i + 1 < letters.len() {
                pieces.push(('"', letters[i + 1] as usize));
                i += 2;
            } else if c == '"' {
                i += 1;
                while i < letters.len() && letters[i] != '"' {
                    pieces.push(('"', letters[i] as usize));
                    i += 1;
                }
                i += 1;
            } else {
                return unknown();
            }
        }
        // LibreOffice writes the second that has begun, Excel the nearest.
        let seconds = (n - n.floor()) * 86_400.0;
        let seconds = if libre() {
            floor15(seconds)
        } else {
            seconds.round()
        } as i64;
        let (carry, seconds) = (seconds / 86_400, seconds % 86_400);
        let (year, month, day, weekday) = self.day(n.floor() + carry as f64)?;
        let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let mut out = String::new();
        for (at_piece, &(kind, run)) in pieces.iter().enumerate() {
            let around = |step: isize| {
                let mut at_piece = at_piece as isize + step;
                while let Some(&(kind, _)) =
                    usize::try_from(at_piece).ok().and_then(|p| pieces.get(p))
                {
                    if kind != '"' {
                        return Some(kind);
                    }
                    at_piece += step;
                }
                None
            };
            match (kind, run) {
                ('"', c) => out.extend(char::from_u32(c as u32)),
                ('y', 1) if libre() => return unknown(),
                ('y', 1 | 2) => out.push_str(&format!("{:02}", year % 100)),
                ('y', 3 | 4) => out.push_str(&format!("{year:04}")),
                ('m', 1 | 2) if around(-1) == Some('h') || around(1) == Some('s') => {
                    out.push_str(&format!("{:0run$}", minute));
                }
                ('m', 1 | 2) => out.push_str(&format!("{:0run$}", month)),
                ('m', 3) => out.push_str(&MONTHS[(month - 1) as usize % 12][..3]),
                ('m', 4) => out.push_str(MONTHS[(month - 1) as usize % 12]),
                ('d', 1 | 2) => out.push_str(&format!("{:0run$}", day)),
                ('d', 3) => out.push_str(&DAYS[weekday as usize % 7][..3]),
                ('d', 4) => out.push_str(DAYS[weekday as usize % 7]),
                ('h', 1 | 2) if half_days => {
                    out.push_str(&format!("{:0run$}", (hour + 11) % 12 + 1));
                }
                ('h', 1 | 2) => out.push_str(&format!("{:0run$}", hour)),
                ('s', 1 | 2) => out.push_str(&format!("{:0run$}", second)),
                ('p', _) => out.push_str(if hour < 12 { "AM" } else { "PM" }),
                _ => return unknown(),
            }
        }
        Ok(out)
    }

    /// The days from Monday to Friday from `from` to `to`, both counted,
    /// without `holidays`.
    fn working(&self, from: i64, to: i64, holidays: &[i64]) -> i64 {
        let offset = if self.from_1904 { 1462 + 5 } else { 5 };
        let days = to - from + 1;
        let mut count = days / 7 * 5;
        for day in from..from + days % 7 {
            if (day + offset).rem_euclid(7) < 5 {
                count += 1;
            }
        }
        count
            - holidays
                .iter()
                .filter(|day| (from..=to).contains(day) && (**day + offset).rem_euclid(7) < 5)
                .count() as i64
    }

    fn holidays(&self, node: Option<&Node>, at: &At) -> Outcome<Vec<i64>> {
        let mut days = Vec::new();
        if let Some(node) = node {
            self.numbers(std::slice::from_ref(node), at, &mut |n| {
                days.push(n.floor() as i64);
            })?;
        }
        days.sort_unstable();
        days.dedup();
        Ok(days)
    }

    /// What the function gives for its arguments.
    pub(crate) fn call(&self, function: Function, arguments: &[Node], at: &At) -> Outcome<Value> {
        use Function as F;
        let result = self.called(function, arguments, at);
        if !libre() {
            return result;
        }
        // Where Excel has #NUM!, #DIV/0! or #REF! for an argument a
        // function does not take, LibreOffice has an error of its own
        // (Err:502), which a file holds as #VALUE!.
        let own = matches!(
            (function, &result),
            (
                F::Sqrt | F::Ln | F::Log | F::Log10 | F::Ceiling | F::Floor,
                Err(Halt::Fault(Fault::Num | Fault::Div0)),
            ) | (
                F::Median
                    | F::Large
                    | F::Small
                    | F::Date
                    | F::Weekday
                    | F::WeekNum
                    | F::DateDif
                    | F::YearFrac
                    | F::EDate
                    | F::EoMonth
                    | F::Hour
                    | F::Minute
                    | F::Second
                    | F::Time,
                Err(Halt::Fault(Fault::Num)),
            ) | (F::VLookup | F::HLookup, Err(Halt::Fault(Fault::Ref)))
        );
        if own {
            Err(Fault::Value.into())
        } else {
            result
        }
    }

    fn called(&self, function: Function, arguments: &[Node], at: &At) -> Outcome<Value> {
        use Function as F;
        let count = arguments.len();
        let takes = |least: usize, most: usize| -> Outcome<()> {
            if (least..=most).contains(&count) {
                Ok(())
            } else {
                self.wrong(function)
            }
        };
        let num = |place: usize| self.num(arguments, place, at);
        let txt = |place: usize| self.txt(arguments, place, at);
        match function {
            F::Sum => {
                // Each addition as the sign `+` at the end of a formula
                // adds: `SUM(0.1,0.2,-0.3)` is 0 in Excel.
                let mut total = 0.0;
                self.numbers(arguments, at, &mut |n| total = sum(total, n))?;
                finite(total)
            }
            F::Product => {
                // The product of no number at all is 0.
                let (mut product, mut any) = (1.0, false);
                self.numbers(arguments, at, &mut |n| {
                    product *= n;
                    any = true;
                })?;
                finite(if any { product } else { 0.0 })
            }
            F::SumSq => {
                let mut total = 0.0;
                self.numbers(arguments, at, &mut |n| total += n * n)?;
                finite(total)
            }
            F::Average => {
                let (mut total, mut seen) = (0.0, 0u32);
                self.numbers(arguments, at, &mut |n| {
                    total = sum(total, n);
                    seen += 1;
                })?;
                if seen == 0 {
                    return Err(Fault::Div0.into());
                }
                finite(total / f64::from(seen))
            }
            F::Min | F::Max => {
                let mut best: Option<f64> = None;
                self.numbers(arguments, at, &mut |n| {
                    best = Some(match best {
                        Some(b) if function == F::Min => b.min(n),
                        Some(b) => b.max(n),
                        None => n,
                    });
                })?;
                Ok(Value::Number(best.unwrap_or(0.0)))
            }
            F::Count | F::CountA => {
                let mut seen = 0.0;
                for node in arguments {
                    // An error among the arguments is not a number, and
                    // not the result.
                    let operand = match self.operand(node, at) {
                        Err(Halt::Fault(fault)) => Err(Value::Fault(fault)),
                        other => other?,
                    };
                    match operand {
                        Ok(area) => self.each(&area, &mut |_, _, value| {
                            if function == F::CountA || matches!(value, Value::Number(_)) {
                                seen += 1.0;
                            }
                            Ok(false)
                        })?,
                        Err(Value::Text(text)) => {
                            if function == F::CountA || self.number_in(&text).is_some() {
                                seen += 1.0;
                            }
                        }
                        Err(Value::Fault(_)) if function == F::Count => {}
                        Err(_) => seen += 1.0,
                    }
                }
                Ok(Value::Number(seen))
            }
            F::CountBlank => {
                takes(1, 1)?;
                let area = self.area(function, &arguments[0], at)?;
                let mut full = 0.0;
                self.each(&area, &mut |_, _, value| {
                    if !matches!(&value, Value::Text(text) if text.is_empty()) {
                        full += 1.0;
                    }
                    Ok(false)
                })?;
                Ok(Value::Number(
                    f64::from(area.rows()) * f64::from(area.columns()) - full,
                ))
            }
            F::Median | F::Large | F::Small => {
                let (list, place) = if function == F::Median {
                    (self.list(arguments, at)?, 0.0)
                } else {
                    takes(2, 2)?;
                    (self.list(&arguments[..1], at)?, num(1)?)
                };
                let mut list = list;
                list.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
                if list.is_empty() {
                    return Err(Fault::Num.into());
                }
                if function == F::Median {
                    let middle = list.len() / 2;
                    if list.len() % 2 == 1 {
                        return Ok(Value::Number(list[middle]));
                    }
                    // The sum of two numbers a sheet holds may be more
                    // than a number can be (`MEDIAN(9E307,9E307)`).
                    let (low, high) = (list[middle - 1], list[middle]);
                    let sum = low + high;
                    return finite(if sum.is_finite() {
                        sum / 2.0
                    } else {
                        low / 2.0 + high / 2.0
                    });
                }
                if place > 0.0 && place < 1.0 {
                    return unsure("LARGE or SMALL with a place between 0 and 1");
                }
                // Excel counts a place that is not whole from the small end.
                let place = whole(if function == F::Small {
                    place.floor()
                } else {
                    place.ceil()
                })?;
                if place < 1 || place as usize > list.len() {
                    return Err(Fault::Num.into());
                }
                let place = place as usize;
                Ok(Value::Number(if function == F::Small {
                    list[place - 1]
                } else {
                    list[list.len() - place]
                }))
            }
            F::Stdev
            | F::StdevS
            | F::StdevP
            | F::StdevPOld
            | F::Var
            | F::VarS
            | F::VarP
            | F::VarPOld => {
                let list = self.list(arguments, at)?;
                let whole_set = matches!(function, F::StdevP | F::StdevPOld | F::VarP | F::VarPOld);
                let n = list.len() as f64;
                let over = if whole_set { n } else { n - 1.0 };
                if over <= 0.0 {
                    return Err(Fault::Div0.into());
                }
                let mean = list.iter().sum::<f64>() / n;
                let spread = list.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / over;
                finite(
                    if matches!(function, F::Var | F::VarS | F::VarP | F::VarPOld) {
                        spread
                    } else {
                        spread.sqrt()
                    },
                )
            }
            F::Abs => {
                takes(1, 1)?;
                Ok(Value::Number(num(0)?.abs()))
            }
            F::Round | F::RoundUp | F::RoundDown => {
                takes(2, 2)?;
                let toward = match function {
                    F::Round => 0,
                    F::RoundUp => 1,
                    _ => -1,
                };
                Ok(Value::Number(rounded(num(0)?, num(1)?.trunc(), toward)))
            }
            F::Trunc => {
                takes(1, 2)?;
                let digits = self.num_or(arguments, 1, at, 0.0)?;
                Ok(Value::Number(rounded(num(0)?, digits.trunc(), -1)))
            }
            F::Int => {
                takes(1, 1)?;
                // By the 15 digits a sheet keeps: `INT(0.57*100)` is 57.
                Ok(Value::Number(floor15(num(0)?)))
            }
            F::Mod => {
                takes(2, 2)?;
                let (n, d) = (num(0)?, num(1)?);
                if d == 0.0 {
                    return Err(Fault::Div0.into());
                }
                if libre() {
                    if (n / d).abs() >= 1e15 {
                        return unsure("MOD of numbers so far apart, in LibreOffice");
                    }
                    let whole = floor15(n / d) * d;
                    return finite(sum(n, -whole));
                }
                // The remainder as it is, with the sign of the divisor:
                // `MOD(0.3,0.1)` is 0.1 less a hair in Excel, not 0.
                let rest = n % d;
                finite(if rest != 0.0 && (rest < 0.0) != (d < 0.0) {
                    rest + d
                } else {
                    rest
                })
            }
            F::Sqrt => {
                takes(1, 1)?;
                let n = num(0)?;
                if n < 0.0 {
                    return Err(Fault::Num.into());
                }
                Ok(Value::Number(n.sqrt()))
            }
            F::Power => {
                takes(2, 2)?;
                power(num(0)?, num(1)?).map(Value::Number)
            }
            F::Exp => {
                takes(1, 1)?;
                finite(num(0)?.exp())
            }
            F::Ln | F::Log10 | F::Log => {
                takes(1, if function == F::Log { 2 } else { 1 })?;
                let n = num(0)?;
                let base = match function {
                    F::Ln => std::f64::consts::E,
                    F::Log10 => 10.0,
                    _ => self.num_or(arguments, 1, at, 10.0)?,
                };
                if n <= 0.0 || base <= 0.0 {
                    return Err(Fault::Num.into());
                }
                if base == 1.0 {
                    return Err(Fault::Div0.into());
                }
                finite(match function {
                    F::Ln => n.ln(),
                    F::Log10 => n.log10(),
                    _ if base == 10.0 => n.log10(),
                    _ => n.ln() / base.ln(),
                })
            }
            F::Sign => {
                takes(1, 1)?;
                let n = num(0)?;
                Ok(Value::Number(if n > 0.0 {
                    1.0
                } else if n < 0.0 {
                    -1.0
                } else {
                    0.0
                }))
            }
            F::Ceiling | F::Floor | F::MRound => {
                takes(2, 2)?;
                let (n, step) = (num(0)?, num(1)?);
                if n == 0.0 {
                    return Ok(Value::Number(0.0));
                }
                if step == 0.0 {
                    return if function == F::Floor {
                        Err(Fault::Div0.into())
                    } else {
                        Ok(Value::Number(0.0))
                    };
                }
                if libre() && function == F::MRound && (n < 0.0) != (step < 0.0) {
                    return unsure("MROUND of numbers of two signs, in LibreOffice");
                }
                if n > 0.0 && step < 0.0 || function == F::MRound && n < 0.0 && step > 0.0 {
                    return Err(Fault::Num.into());
                }
                let parts = n / step;
                let nearest = parts.round();
                let parts = if near(parts, nearest) {
                    nearest
                } else {
                    match function {
                        F::Ceiling => parts.ceil(),
                        F::Floor => parts.floor(),
                        _ => rounded(parts, 0.0, 0),
                    }
                };
                finite(parts * step)
            }
            F::Pi => {
                takes(0, 0)?;
                Ok(Value::Number(std::f64::consts::PI))
            }
            F::SumProduct => {
                if count == 0 {
                    return self.wrong(function);
                }
                let mut areas = Vec::new();
                for node in arguments {
                    match self.operand(node, at)? {
                        Ok(area) => areas.push(area),
                        Err(_) => {
                            return unsure(
                                "SUMPRODUCT of something that is not a range (a product of conditions, perhaps)",
                            );
                        }
                    }
                }
                let first = areas[0];
                if areas
                    .iter()
                    .any(|a| (a.rows(), a.columns()) != (first.rows(), first.columns()))
                {
                    return Err(Fault::Value.into());
                }
                let mut total = 0.0;
                self.each(&first, &mut |row, col, value| {
                    let mut product = match value {
                        Value::Number(n) => n,
                        Value::Fault(fault) => return Err(fault.into()),
                        _ => return Ok(false),
                    };
                    for other in &areas[1..] {
                        let (down, right) = (row - first.top, col - first.left);
                        match self.value(other.sheet, other.top + down, other.left + right)? {
                            Value::Number(n) => product *= n,
                            Value::Fault(fault) => return Err(fault.into()),
                            _ => product = 0.0,
                        }
                    }
                    total += product;
                    Ok(false)
                })?;
                finite(total)
            }
            F::SumIf | F::AverageIf => {
                takes(2, 3)?;
                let tests = self.tests(function, &arguments[..2], at)?;
                let range = tests[0].0;
                let values = match arguments.get(2) {
                    None | Some(Node::Missing) => range,
                    Some(node) => {
                        // Of the third range only where it begins counts.
                        let start = self.area(function, node, at)?;
                        let bottom = start.top + (range.rows() - 1);
                        let right = start.left + (range.columns() - 1);
                        if bottom as usize >= ROWS || right as usize >= COLUMNS {
                            return Err(Fault::Value.into());
                        }
                        Area {
                            bottom,
                            right,
                            ..start
                        }
                    }
                };
                let (mut total, mut seen) = (0.0, 0.0);
                match self.tallied(Some(&values), &tests)? {
                    Some(tally) => (total, seen) = (tally.sum, tally.numbers),
                    None => self.conditional(Some(values), &tests, &mut |n| {
                        total = sum(total, n);
                        seen += 1.0;
                    })?,
                }
                if function == F::SumIf {
                    return finite(total);
                }
                if seen == 0.0 {
                    return Err(Fault::Div0.into());
                }
                finite(total / seen)
            }
            F::CountIf | F::CountIfs => {
                if function == F::CountIf {
                    takes(2, 2)?;
                }
                let tests = self.tests(function, arguments, at)?;
                let mut seen = 0.0;
                match self.tallied(None, &tests)? {
                    Some(tally) => seen = tally.cells,
                    None => self.conditional(None, &tests, &mut |n| seen += n)?,
                }
                Ok(Value::Number(seen))
            }
            F::SumIfs | F::AverageIfs | F::MaxIfs | F::MinIfs => {
                if count < 3 {
                    return self.wrong(function);
                }
                let values = self.area(function, &arguments[0], at)?;
                let tests = self.tests(function, &arguments[1..], at)?;
                let (mut total, mut seen) = (0.0, 0.0);
                let mut best: Option<f64> = None;
                self.conditional(Some(values), &tests, &mut |n| {
                    total = sum(total, n);
                    seen += 1.0;
                    best = Some(match best {
                        Some(b) if function == F::MinIfs => b.min(n),
                        Some(b) => b.max(n),
                        None => n,
                    });
                })?;
                match function {
                    F::SumIfs => finite(total),
                    F::AverageIfs if seen == 0.0 => Err(Fault::Div0.into()),
                    F::AverageIfs => finite(total / seen),
                    _ => Ok(Value::Number(best.unwrap_or(0.0))),
                }
            }
            F::If => {
                takes(2, 3)?;
                let holds = self.truth(&self.eval(&arguments[0], at)?)?;
                match arguments.get(if holds { 1 } else { 2 }) {
                    Some(Node::Missing) => Ok(Value::Number(0.0)),
                    Some(node) => self.eval(node, at),
                    None => Ok(Value::Truth(false)),
                }
            }
            F::Ifs => {
                if count == 0 || !count.is_multiple_of(2) {
                    return self.wrong(function);
                }
                for pair in arguments.chunks(2) {
                    if self.truth(&self.eval(&pair[0], at)?)? {
                        return self.eval(&pair[1], at);
                    }
                }
                Err(Fault::Na.into())
            }
            F::And | F::Or | F::Xor => {
                let mut truths: Vec<bool> = Vec::new();
                for node in arguments {
                    match self.operand(node, at)? {
                        Ok(area) => self.each(&area, &mut |_, _, value| {
                            match value {
                                Value::Number(n) => truths.push(n != 0.0),
                                Value::Truth(truth) => truths.push(truth),
                                Value::Fault(fault) => return Err(fault.into()),
                                _ => {}
                            }
                            Ok(false)
                        })?,
                        Err(Value::Text(_)) if libre() => return Err(Fault::Value.into()),
                        // A text that is no truth is passed over.
                        Err(Value::Text(text))
                            if !text.eq_ignore_ascii_case("TRUE")
                                && !text.eq_ignore_ascii_case("FALSE") => {}
                        Err(value) => truths.push(self.truth(&value)?),
                    }
                }
                if truths.is_empty() {
                    return Err(Fault::Value.into());
                }
                Ok(Value::Truth(match function {
                    F::And => truths.iter().all(|t| *t),
                    F::Or => truths.iter().any(|t| *t),
                    _ => truths.iter().filter(|t| **t).count() % 2 == 1,
                }))
            }
            F::Not => {
                takes(1, 1)?;
                Ok(Value::Truth(!self.truth(&self.eval(&arguments[0], at)?)?))
            }
            F::IfError | F::IfNa => {
                takes(2, 2)?;
                match self.caught(&arguments[0], at)? {
                    Value::Fault(fault) if function == F::IfError || fault == Fault::Na => {
                        self.eval(&arguments[1], at)
                    }
                    value => Ok(value),
                }
            }
            F::True | F::False => {
                takes(0, 0)?;
                Ok(Value::Truth(function == F::True))
            }
            F::Switch => {
                if count < 3 {
                    return self.wrong(function);
                }
                let value = self.eval(&arguments[0], at)?;
                let (pairs, otherwise) = arguments[1..].as_chunks::<2>();
                for [wanted, result] in pairs {
                    if same(&value, &self.eval(wanted, at)?)? {
                        return self.eval(result, at);
                    }
                }
                match otherwise.first() {
                    Some(otherwise) => self.eval(otherwise, at),
                    None => Err(Fault::Na.into()),
                }
            }
            F::Choose => {
                if count < 2 {
                    return self.wrong(function);
                }
                let place = whole(num(0)?)?;
                if place < 1 || place as usize >= count {
                    return Err(Fault::Value.into());
                }
                self.eval(&arguments[place as usize], at)
            }
            F::IsBlank
            | F::IsNumber
            | F::IsText
            | F::IsNonText
            | F::IsLogical
            | F::IsError
            | F::IsErr
            | F::IsNa => {
                takes(1, 1)?;
                let value = self.caught(&arguments[0], at)?;
                Ok(Value::Truth(match function {
                    F::IsBlank => value == Value::Empty,
                    F::IsNumber if libre() => matches!(value, Value::Number(_) | Value::Truth(_)),
                    F::IsNumber => matches!(value, Value::Number(_)),
                    F::IsText => matches!(value, Value::Text(_)),
                    F::IsNonText => !matches!(value, Value::Text(_)),
                    F::IsLogical => matches!(value, Value::Truth(_)),
                    F::IsError => matches!(value, Value::Fault(_)),
                    F::IsErr => matches!(value, Value::Fault(fault) if fault != Fault::Na),
                    _ => value == Value::Fault(Fault::Na),
                }))
            }
            F::Na => {
                takes(0, 0)?;
                Err(Fault::Na.into())
            }
            F::VLookup | F::HLookup => self.lookup(function, arguments, at),
            F::Match => {
                takes(2, 3)?;
                let wanted = self.eval(&arguments[0], at)?;
                let area = self.area(function, &arguments[1], at)?;
                if area.rows() > 1 && area.columns() > 1 {
                    return Err(if libre() { Fault::Value } else { Fault::Na }.into());
                }
                let kind = self.num_or(arguments, 2, at, 1.0)?;
                let found = if kind == 0.0 {
                    self.exact(&area, &wanted, true)?
                } else {
                    self.nearest(&area, &wanted, kind < 0.0)?
                };
                match found {
                    Some((row, col)) => Ok(Value::Number(f64::from(
                        (row - area.top) + (col - area.left) + 1,
                    ))),
                    None => Err(Fault::Na.into()),
                }
            }
            F::Index => {
                takes(2, 3)?;
                let area = self.area(function, &arguments[0], at)?;
                let first = whole(num(1)?)?;
                let (row, col) = match arguments.get(2) {
                    None if area.rows() == 1 => (1, first),
                    None => (first, if area.columns() == 1 { 1 } else { 0 }),
                    Some(_) => (first, whole(self.num_or(arguments, 2, at, 0.0)?)?),
                };
                let row = if row == 0 && area.rows() == 1 { 1 } else { row };
                let col = if col == 0 && area.columns() == 1 {
                    1
                } else {
                    col
                };
                if row < 0 || col < 0 {
                    return Err(Fault::Value.into());
                }
                if row == 0 || col == 0 {
                    return unsure("INDEX of a whole row or column of a range");
                }
                if row > i64::from(area.rows()) || col > i64::from(area.columns()) {
                    return Err(Fault::Ref.into());
                }
                self.value(
                    area.sheet,
                    area.top + row as u32 - 1,
                    area.left + col as u32 - 1,
                )
            }
            F::XLookup => {
                takes(3, 6)?;
                let wanted = self.eval(&arguments[0], at)?;
                let keys = self.area(function, &arguments[1], at)?;
                let results = self.area(function, &arguments[2], at)?;
                if self.num_or(arguments, 4, at, 0.0)? != 0.0
                    || self.num_or(arguments, 5, at, 1.0)? != 1.0
                {
                    return unsure("XLOOKUP that is not exact, or not from the first cell on");
                }
                if keys.rows() > 1 && keys.columns() > 1 {
                    return Err(Fault::Value.into());
                }
                let down = keys.columns() == 1;
                let fits = if down {
                    results.rows() == keys.rows() && results.columns() == 1
                } else {
                    results.columns() == keys.columns() && results.rows() == 1
                };
                if !fits {
                    return unsure("XLOOKUP that gives several cells, or ranges of two sizes");
                }
                match self.exact(&keys, &wanted, false)? {
                    Some((row, col)) => self.value(
                        results.sheet,
                        results.top + (row - keys.top),
                        results.left + (col - keys.left),
                    ),
                    None => match arguments.get(3) {
                        None | Some(Node::Missing) => Err(Fault::Na.into()),
                        Some(node) => self.eval(node, at),
                    },
                }
            }
            F::Row | F::Column | F::Rows | F::Columns => {
                let area = match arguments.first() {
                    None if matches!(function, F::Row | F::Column) => {
                        return Ok(Value::Number(
                            f64::from(if function == F::Row { at.row } else { at.col }) + 1.0,
                        ));
                    }
                    Some(node) if count == 1 => self.area(function, node, at)?,
                    _ => return self.wrong(function),
                };
                if matches!(function, F::Row | F::Column) && !area.one() {
                    return unsure("ROW or COLUMN of a range of several cells");
                }
                Ok(Value::Number(f64::from(match function {
                    F::Row => area.top + 1,
                    F::Column => area.left + 1,
                    F::Rows => area.rows(),
                    _ => area.columns(),
                })))
            }
            F::Concatenate => {
                let mut out = String::new();
                for place in 0..count {
                    out.push_str(&txt(place)?);
                }
                text(out)
            }
            F::Concat | F::TextJoin => {
                let (between, skip, items) = if function == F::TextJoin {
                    if count < 3 {
                        return self.wrong(function);
                    }
                    let skip = self.truth(&self.eval(&arguments[1], at)?)?;
                    (txt(0)?, skip, &arguments[2..])
                } else {
                    ("".into(), true, arguments)
                };
                let mut parts: Vec<Rc<str>> = Vec::new();
                for node in items {
                    match self.operand(node, at)? {
                        Ok(area) if skip || function == F::Concat => {
                            self.each(&area, &mut |_, _, value| {
                                parts.push(self.text(&value)?);
                                Ok(false)
                            })?;
                        }
                        Ok(area) => {
                            if u64::from(area.rows()) * u64::from(area.columns()) > 100_000 {
                                return unsure("TEXTJOIN of more than 100,000 cells");
                            }
                            for row in area.top..=area.bottom {
                                for col in area.left..=area.right {
                                    parts.push(self.text(&self.value(area.sheet, row, col)?)?);
                                }
                            }
                        }
                        Err(value) => parts.push(self.text(&value)?),
                    }
                }
                if skip && function == F::TextJoin {
                    parts.retain(|part| !part.is_empty());
                }
                // Both say it of themselves: more is `#VALUE!`, in Excel.
                let joined = parts.join(&between);
                if too_long(&joined) && !libre() {
                    return Err(Fault::Value.into());
                }
                text(joined)
            }
            F::Left | F::Right => {
                takes(1, 2)?;
                let all: Vec<char> = txt(0)?.chars().collect();
                let wanted = count_of(self.num_or(arguments, 1, at, 1.0)?)?.min(all.len());
                let part = if function == F::Left {
                    &all[..wanted]
                } else {
                    &all[all.len() - wanted..]
                };
                text(part.iter().collect::<String>())
            }
            F::Mid => {
                takes(3, 3)?;
                let all: Vec<char> = txt(0)?.chars().collect();
                let (from, length) = (count_of(num(1)?)?, count_of(num(2)?)?);
                if from < 1 {
                    return Err(Fault::Value.into());
                }
                text(all.iter().skip(from - 1).take(length).collect::<String>())
            }
            F::Len => {
                takes(1, 1)?;
                Ok(Value::Number(txt(0)?.chars().count() as f64))
            }
            F::Upper => {
                takes(1, 1)?;
                text(txt(0)?.to_uppercase())
            }
            F::Lower => {
                takes(1, 1)?;
                text(txt(0)?.to_lowercase())
            }
            F::Proper => {
                takes(1, 1)?;
                let mut out = String::new();
                let mut inside = false;
                for c in txt(0)?.chars() {
                    if inside {
                        out.extend(c.to_lowercase());
                    } else {
                        out.extend(c.to_uppercase());
                    }
                    inside = c.is_alphabetic();
                }
                text(out)
            }
            F::Trim => {
                takes(1, 1)?;
                let all = txt(0)?;
                let words: Vec<&str> = all.split(' ').filter(|w| !w.is_empty()).collect();
                text(words.join(" "))
            }
            F::Substitute => {
                takes(3, 4)?;
                let (all, old, new) = (txt(0)?, txt(1)?, txt(2)?);
                if old.is_empty() {
                    return text(all);
                }
                match arguments.get(3) {
                    None | Some(Node::Missing) => text(all.replace(&*old, &new)),
                    Some(node) => {
                        let which = count_of(self.number(&self.eval(node, at)?)?)?;
                        if which < 1 {
                            return Err(Fault::Value.into());
                        }
                        match all.match_indices(&*old).nth(which - 1) {
                            Some((start, _)) => text(format!(
                                "{}{}{}",
                                &all[..start],
                                new,
                                &all[start + old.len()..]
                            )),
                            None => text(all),
                        }
                    }
                }
            }
            F::Replace => {
                takes(4, 4)?;
                let all: Vec<char> = txt(0)?.chars().collect();
                let (from, length) = (count_of(num(1)?)?, count_of(num(2)?)?);
                if from < 1 {
                    return Err(Fault::Value.into());
                }
                let from = (from - 1).min(all.len());
                let to = (from + length).min(all.len());
                let mut out: String = all[..from].iter().collect();
                out.push_str(&txt(3)?);
                out.extend(&all[to..]);
                text(out)
            }
            F::Find | F::Search => {
                takes(2, 3)?;
                let (mut part, mut all) = (txt(0)?.to_string(), txt(1)?.to_string());
                if function == F::Search {
                    if wild(&part) {
                        return unsure("SEARCH for a pattern with * or ?");
                    }
                    (part, all) = (part.to_lowercase(), all.to_lowercase());
                }
                let from = count_of(self.num_or(arguments, 2, at, 1.0)?)?;
                let (part, all): (Vec<char>, Vec<char>) =
                    (part.chars().collect(), all.chars().collect());
                if from < 1 || from > all.len() + 1 || (libre() && part.is_empty()) {
                    return Err(Fault::Value.into());
                }
                let found = if part.is_empty() {
                    Some(from - 1)
                } else {
                    (from - 1..all.len().saturating_sub(part.len() - 1))
                        .find(|&start| all[start..start + part.len()] == part[..])
                };
                match found {
                    Some(start) => Ok(Value::Number(start as f64 + 1.0)),
                    None => Err(Fault::Value.into()),
                }
            }
            F::Value => {
                takes(1, 1)?;
                match self.eval(&arguments[0], at)? {
                    Value::Truth(_) if libre() => unsure("VALUE of a truth, in LibreOffice"),
                    Value::Truth(_) => Err(Fault::Value.into()),
                    value => Ok(Value::Number(self.number(&value)?)),
                }
            }
            F::Text => {
                takes(2, 2)?;
                let value = match self.eval(&arguments[0], at)? {
                    Value::Fault(fault) => return Err(fault.into()),
                    Value::Truth(truth) if libre() => Value::Number(f64::from(u8::from(truth))),
                    value => value,
                };
                text(self.shaped(&value, &txt(1)?)?)
            }
            F::Exact => {
                takes(2, 2)?;
                Ok(Value::Truth(txt(0)? == txt(1)?))
            }
            F::Rept => {
                takes(2, 2)?;
                let (part, times) = (txt(0)?, count_of(num(1)?)?);
                // The limit is one of characters, not of bytes.
                if part.encode_utf16().count().saturating_mul(times) > 32_767 {
                    return Err(Fault::Value.into());
                }
                text(part.repeat(times))
            }
            F::T => {
                takes(1, 1)?;
                match self.eval(&arguments[0], at)? {
                    Value::Text(all) => Ok(Value::Text(all)),
                    Value::Fault(fault) => Err(fault.into()),
                    _ => text(""),
                }
            }
            F::N => {
                takes(1, 1)?;
                match self.eval(&arguments[0], at)? {
                    Value::Number(n) => Ok(Value::Number(n)),
                    Value::Truth(truth) => Ok(Value::Number(f64::from(u8::from(truth)))),
                    Value::Fault(fault) => Err(fault.into()),
                    _ => Ok(Value::Number(0.0)),
                }
            }
            F::Date => {
                takes(3, 3)?;
                let (mut year, month, day) = (whole(num(0)?)?, whole(num(1)?)?, whole(num(2)?)?);
                if libre() {
                    if (0..=99).contains(&year) {
                        return unsure(
                            "a year of two digits, which LibreOffice reads as it is set",
                        );
                    }
                    if year > 9999 {
                        return unsure("a day after the year 9999, in LibreOffice");
                    }
                    // No day before 15 October 1582.
                    let months = year * 12 + month.clamp(-200_000, 200_000) - 1;
                    let first = days_to(months.div_euclid(12), months.rem_euclid(12) + 1, 1);
                    if year < 0
                        || ((first + TO_1970 + day.clamp(-4_000_000, 4_000_000) - 1) as f64)
                            < FIRST_DAY
                    {
                        return Err(Fault::Value.into());
                    }
                    return Ok(Value::Number(self.serial(year, month, day)?));
                }
                if !(0..=9999).contains(&year) {
                    return Err(Fault::Num.into());
                }
                if year < 1900 {
                    year += 1900;
                }
                Ok(Value::Number(self.serial(year, month, day)?))
            }
            F::Year | F::Month | F::Day => {
                takes(1, 1)?;
                let (year, month, day, _) = self.day(num(0)?)?;
                Ok(Value::Number(match function {
                    F::Year => year,
                    F::Month => month,
                    _ => day,
                } as f64))
            }
            F::Hour | F::Minute | F::Second => {
                takes(1, 1)?;
                let n = num(0)?;
                if n < 0.0 {
                    return Err(Fault::Num.into());
                }
                if libre() {
                    // Each part by itself: the hour and the minute that
                    // have begun, the second that is nearest.
                    let part = n - n.floor();
                    return Ok(Value::Number(match function {
                        F::Hour => floor15(part * 24.0),
                        F::Minute => floor15(part * 1440.0) % 60.0,
                        _ => (part * 86_400.0).round() % 60.0,
                    }));
                }
                let seconds = ((n - n.floor()) * 86_400.0).round() as i64 % 86_400;
                Ok(Value::Number(match function {
                    F::Hour => seconds / 3600,
                    F::Minute => seconds / 60 % 60,
                    _ => seconds % 60,
                } as f64))
            }
            F::Time => {
                takes(3, 3)?;
                let (h, m, s) = (num(0)?.trunc(), num(1)?.trunc(), num(2)?.trunc());
                let seconds = h * 3600.0 + m * 60.0 + s;
                if libre() {
                    return if h.min(m).min(s) < 0.0 || seconds >= 1e12 {
                        Err(Fault::Value.into())
                    } else {
                        Ok(Value::Number(seconds % 86_400.0 / 86_400.0))
                    };
                }
                if !(0.0..1e9).contains(&seconds) || h.max(m).max(s) > 32_767.0 {
                    return Err(Fault::Num.into());
                }
                Ok(Value::Number(seconds % 86_400.0 / 86_400.0))
            }
            F::Today | F::Now => {
                takes(0, 0)?;
                let now = if self.from_1904 {
                    self.now - 1462.0
                } else {
                    self.now
                };
                Ok(Value::Number(if function == F::Today {
                    now.floor()
                } else {
                    now
                }))
            }
            F::EDate | F::EoMonth => {
                takes(2, 2)?;
                let (year, month, day, _) = self.day(num(0)?)?;
                let months = year * 12 + month - 1 + whole(num(1)?)?;
                let (year, month) = (months.div_euclid(12), months.rem_euclid(12) + 1);
                let last = days_in(year, month);
                let day = if function == F::EoMonth {
                    last
                } else {
                    day.min(last)
                };
                Ok(Value::Number(self.serial(year, month, day)?))
            }
            F::Weekday => {
                takes(1, 2)?;
                let (_, _, _, monday) = self.day(num(0)?)?;
                let kind = whole(self.num_or(arguments, 1, at, 1.0)?)?;
                Ok(Value::Number(match kind {
                    1 => (monday + 1) % 7 + 1,
                    2 => monday + 1,
                    3 => monday,
                    11..=17 => (monday - (kind - 11)).rem_euclid(7) + 1,
                    _ => return Err(Fault::Num.into()),
                } as f64))
            }
            F::Days => {
                takes(2, 2)?;
                Ok(Value::Number(num(0)?.trunc() - num(1)?.trunc()))
            }
            F::DateDif => {
                takes(3, 3)?;
                let (from, to) = (num(0)?.floor(), num(1)?.floor());
                if from > to {
                    return Err(Fault::Num.into());
                }
                let (y1, m1, d1, _) = self.day(from)?;
                let (y2, m2, d2, _) = self.day(to)?;
                let months = (y2 - y1) * 12 + m2 - m1 - i64::from(d2 < d1);
                let unit = txt(2)?.to_ascii_uppercase();
                Ok(Value::Number(match unit.as_str() {
                    "D" => to - from,
                    "M" => months as f64,
                    "Y" => (months / 12) as f64,
                    "YM" => (months % 12) as f64,
                    "MD" | "YD" => {
                        return unsure(format!(
                            "DATEDIF with \"{unit}\", which Excel itself computes wrongly"
                        ));
                    }
                    _ => return Err(Fault::Num.into()),
                }))
            }
            F::NetworkDays => {
                takes(2, 3)?;
                let (from, to) = (num(0)?.floor(), num(1)?.floor());
                self.day(from)?;
                self.day(to)?;
                let holidays = self.holidays(arguments.get(2), at)?;
                let (from, to) = (from as i64, to as i64);
                Ok(Value::Number(if from <= to {
                    self.working(from, to, &holidays)
                } else {
                    -self.working(to, from, &holidays)
                } as f64))
            }
            F::Workday => {
                takes(2, 3)?;
                let from = num(0)?.floor();
                self.day(from)?;
                let mut left = whole(num(1)?)?;
                if left.abs() > 100_000 {
                    return unsure("WORKDAY over more than 100,000 days");
                }
                let holidays = self.holidays(arguments.get(2), at)?;
                let offset = if self.from_1904 { 1462 + 5 } else { 5 };
                let step = left.signum();
                let mut day = from as i64;
                while left != 0 {
                    day += step;
                    if (day + offset).rem_euclid(7) < 5 && holidays.binary_search(&day).is_err() {
                        left -= step;
                    }
                }
                self.day(day as f64)?;
                Ok(Value::Number(day as f64))
            }
            F::WeekNum | F::IsoWeekNum => {
                takes(1, if function == F::WeekNum { 2 } else { 1 })?;
                let n = num(0)?.floor();
                let (year, _, _, monday) = self.day(n)?;
                let kind = if function == F::IsoWeekNum {
                    21
                } else {
                    whole(self.num_or(arguments, 1, at, 1.0)?)?
                };
                let of_year = |year: i64| -> Outcome<f64> { self.serial(year, 1, 1) };
                if kind == 21 {
                    // The week of the year that has its Thursday.
                    let thursday = n - monday as f64 + 3.0;
                    let (year, _, _, _) = self.day(thursday)?;
                    return Ok(Value::Number(
                        ((thursday - of_year(year)?) / 7.0).floor() + 1.0,
                    ));
                }
                // The first day of the week, from 0 for Monday.
                let begins = match kind {
                    1 | 17 => 6,
                    2 | 11 => 0,
                    12..=16 => kind - 11,
                    _ => return Err(Fault::Num.into()),
                };
                let first = of_year(year)?;
                let (_, _, _, first_monday) = self.day(first)?;
                let before = (first_monday - begins).rem_euclid(7) as f64;
                // To LibreOffice the week of 1 January is the first, also
                // for its days of the old year.
                if libre() {
                    let begun = n - (monday - begins).rem_euclid(7) as f64;
                    if of_year(year + 1)? <= begun + 6.0 {
                        return Ok(Value::Number(1.0));
                    }
                }
                Ok(Value::Number(((n - first + before) / 7.0).floor() + 1.0))
            }
            F::YearFrac => {
                takes(2, 3)?;
                let (a, b) = (num(0)?.floor(), num(1)?.floor());
                let (from, to) = (a.min(b), a.max(b));
                let basis = whole(self.num_or(arguments, 2, at, 0.0)?)?;
                let (y1, m1, mut d1, _) = self.day(from)?;
                let (y2, m2, mut d2, _) = self.day(to)?;
                Ok(Value::Number(match basis {
                    0 => {
                        let last_of_february =
                            |year: i64, month: i64, day: i64| month == 2 && day == days_in(year, 2);
                        let first_last = last_of_february(y1, m1, d1);
                        if first_last && last_of_february(y2, m2, d2) {
                            d2 = 30;
                        }
                        // The 31st counts as the 30th after a 30th or a
                        // 31st, not after the end of a February: Excel
                        // has 31 days from 28 February to 31 March.
                        if d2 == 31 && d1 >= 30 {
                            d2 = 30;
                        }
                        if first_last || d1 == 31 {
                            d1 = 30;
                        }
                        ((y2 - y1) * 360 + (m2 - m1) * 30 + d2 - d1) as f64 / 360.0
                    }
                    1 => {
                        return unsure("YEARFRAC by the days of the years (the third argument 1)");
                    }
                    2 => (to - from) / 360.0,
                    3 => (to - from) / 365.0,
                    4 => {
                        let (d1, d2) = (d1.min(30), d2.min(30));
                        ((y2 - y1) * 360 + (m2 - m1) * 30 + d2 - d1) as f64 / 360.0
                    }
                    _ => return Err(Fault::Num.into()),
                }))
            }
            F::DateValue => {
                takes(1, 1)?;
                let all = txt(0)?;
                // Not `number_in`, to which `-1` and `1e-5` are numbers; and
                // in Excel no day before the first of a workbook that counts
                // from 1904, which LibreOffice gives as a day below 0.
                let later = if self.from_1904 { 1462.0 } else { 0.0 };
                let day = crate::sheet::date(all.trim().as_bytes())
                    .map(|(serial, _)| serial.floor() - later)
                    .filter(|day| *day >= 0.0 || libre());
                match day {
                    Some(day) => Ok(Value::Number(day)),
                    None => unsure(format!(
                        "DATEVALUE of \"{all}\": only a date as 2026-03-01 is read here"
                    )),
                }
            }
        }
    }
}
