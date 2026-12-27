//! A batch of readings as a device sends it: contract C6 §6.5.1.

use crate::Refusal;
use edge_core::cbor::{MAX_ENTRIES, Value, decode};
use timeseries_core::{CHANNELS, Reading};

/// The version of the layout.
const VERSION: i64 = 1;
/// The most decimals a value has.
const DECIMALS: i32 = 6;
/// The most time from the first row to the last: a write into a day that is
/// closed has it summarized again, so a batch may not be of thousands.
const SPAN: i64 = 7 * 86_400_000;
/// Up to here every whole number is a float.
const WHOLE: u64 = 1 << 53;

/// The readings of a batch by channel, those of each by time.
///
/// # Errors
///
/// If the bytes are not one value of the Edge Data Model, or not a batch.
pub fn readings(bytes: &[u8]) -> Result<Vec<(u8, Vec<Reading>)>, Refusal> {
    let (batch, taken) = decode(bytes, false).map_err(|_| Refusal::Cbor)?;
    if taken != bytes.len() {
        return Err(Refusal::Cbor);
    }
    match batch.get("v") {
        Some(&Value::Int(VERSION)) => columns(&batch).ok_or(Refusal::Layout),
        Some(Value::Int(_)) => Err(Refusal::Version),
        _ => Err(Refusal::Layout),
    }
}

fn int(value: &Value) -> Option<i64> {
    match value {
        &Value::Int(n) => Some(n),
        _ => None,
    }
}

fn array(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Array(array) => Some(array),
        _ => None,
    }
}

fn columns(batch: &Value) -> Option<Vec<(u8, Vec<Reading>)>> {
    let times = times(batch)?;
    let sent = array(batch.get("s")?)?;
    let mut columns: Vec<(u8, Vec<Reading>)> = Vec::new();
    for series in sent {
        let channel = u8::try_from(int(series.get("c")?)?).ok()?;
        if channel >= CHANNELS || columns.iter().any(|&(other, _)| other == channel) {
            return None;
        }
        columns.push((channel, column(series, &times)?));
    }
    (!columns.is_empty()).then_some(columns)
}

/// The time of each row.
fn times(batch: &Value) -> Option<Vec<i64>> {
    let rows = u64::try_from(int(batch.get("n")?)?).ok()?;
    if !(1..=MAX_ENTRIES).contains(&rows) {
        return None;
    }
    let steps = rows as usize - 1;
    let steps = match batch.get("dt") {
        None if steps == 0 => Vec::new(),
        Some(&Value::Int(step)) if step >= 1 => vec![step; steps],
        Some(Value::Array(each)) if each.len() == steps => {
            each.iter().map(int).collect::<Option<_>>()?
        }
        _ => return None,
    };
    let first = int(batch.get("t")?)?;
    let mut t = first;
    let mut times = vec![t];
    for step in steps {
        t = t.checked_add(step).filter(|_| step >= 1)?;
        times.push(t);
    }
    (t.checked_sub(first)? <= SPAN).then_some(times)
}

/// The readings of one series, which has a value for each of `times` but
/// those it skips.
fn column(series: &Value, times: &[i64]) -> Option<Vec<Reading>> {
    let mut has = vec![true; times.len()];
    let mut next = 0;
    for row in series.get("skip").map_or(Some(&[][..]), array)? {
        let row = usize::try_from(int(row)?).ok().filter(|&row| row >= next)?;
        *has.get_mut(row)? = false;
        next = row + 1;
    }
    let values = values(series)?;
    let rows = times
        .iter()
        .zip(has)
        .filter_map(|(&t, has)| has.then_some(t));
    if values.is_empty() || values.len() != rows.clone().count() {
        return None;
    }
    Some(rows.zip(values).map(|(t, v)| Reading { t, v }).collect())
}

fn values(series: &Value) -> Option<Vec<f64>> {
    match (series.get("d"), series.get("e"), series.get("f")) {
        (Some(deltas), decimals, None) => {
            let decimals = decimals.map_or(Some(0), int)?;
            let decimals = i32::try_from(decimals).ok()?;
            if !(0..=DECIMALS).contains(&decimals) {
                return None;
            }
            // Both are exact, so the quotient is the float nearest to the
            // decimal, as if its text had been read.
            let unit = 10_f64.powi(decimals);
            let mut sum = 0_i64;
            let one = |delta| {
                sum = sum.checked_add(int(delta)?)?;
                (sum.unsigned_abs() <= WHOLE).then_some(sum as f64 / unit)
            };
            array(deltas)?.iter().map(one).collect()
        }
        (None, None, Some(floats)) => {
            let one = |float: &Value| match float {
                &Value::Float(float) => Some(float),
                _ => None,
            };
            array(floats)?.iter().map(one).collect()
        }
        _ => None,
    }
}
