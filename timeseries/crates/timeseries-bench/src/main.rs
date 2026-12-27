//! One row for a reading against packed blocks, in SQLite: the test of
//! `timeseries/research.md` §7, with the pass mark of §5. The first test
//! (§4) is commit 518e070.
//!
//! `cargo run --release -p timeseries-bench -- DIRECTORY [CACHE_KIB]`, where
//! DIRECTORY is for the databases, which are written again.

mod layout;
mod load;
#[cfg(test)]
mod tests;

use layout::{Layout, Packed, Result, Rows, count, has_any};
use load::{DAY, DAYS, END, HOUR, LOADS, Load, MINUTE, Random, START};
use std::path::{Path, PathBuf};
use std::time::Instant;
use timeseries_core::Reading;

/// The size of a block the pass mark is asked of, and the others.
const BLOCK: usize = 128;
const OTHERS: [usize; 2] = [256, 512];
const LENGTHS: [(&str, i64); 5] = [
    ("10 minutes", 10 * MINUTE),
    ("1 hour", HOUR),
    ("1 day", DAY),
    ("7 days", 7 * DAY),
    ("30 days", DAYS * DAY),
];
const PLACES: usize = 200;
const TURNS: usize = 5;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let directory = args.next().ok_or("give a directory for the databases")?;
    let cache_kib = args.next().map_or(Ok(2000), |arg| arg.parse())?;
    println!("cache of SQLite: {cache_kib} KiB");
    let mut passed = true;
    for load in &LOADS {
        passed &= run(load, Path::new(&directory), cache_kib)? || !load.counts;
    }
    if !passed {
        return Err("FAILED".into());
    }
    println!("\nPASSED");
    Ok(())
}

fn fresh(directory: &Path, name: &str) -> Result<PathBuf> {
    let path = directory.join(name);
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(path)
}

fn fill(load: &Load, all: &[Vec<Reading>], days: i64, layout: &mut dyn Layout) -> Result<()> {
    let mut result = Ok(());
    load.arrivals(all, days, |now, device, new| {
        if result.is_ok() {
            result = layout.arrive(now, device, new);
        }
    });
    result
}

/// Runs one load, and says whether it reaches the pass mark.
fn run(load: &Load, directory: &Path, cache_kib: i64) -> Result<bool> {
    let all = load.readings(DAYS);
    let total: usize = all.iter().map(Vec::len).sum();
    let mut arrivals = 0;
    load.arrivals(&all, DAYS, |_, _, new| {
        arrivals += usize::from(has_any(new))
    });
    println!(
        "\n## {}: {total} readings, {arrivals} arrivals, {:.1} in each",
        load.name,
        total as f64 / arrivals as f64
    );

    let mut rows = Rows::new(&fresh(directory, "rows.db")?, cache_kib)?;
    fill(load, &all, DAYS, &mut rows)?;
    let mut passed = true;
    for block in [BLOCK].into_iter().chain(OTHERS) {
        let path = fresh(directory, "packed.db")?;
        let mut packed = Packed::new(&path, cache_kib, block, load.devices, load.sensors.len())?;
        fill(load, &all, DAYS, &mut packed)?;
        println!("\n### Blocks of {block}\n");
        let good = compare(&all, &rows, &packed)?;
        if block == BLOCK {
            passed = good;
            summaries(all.len(), &rows, &packed)?;
        }
        without_memory(&all, &rows, &mut packed)?;
        let deleted = packed.delete_before(START + DAYS / 2 * DAY)?;
        println!("rows deleted for the first half: {deleted}");
    }
    let deleted = rows.delete_before(START + DAYS / 2 * DAY)?;
    println!("\nrows deleted for the first half, one row a reading: {deleted}");
    Ok(passed)
}

fn compare(all: &[Vec<Reading>], rows: &Rows, packed: &Packed) -> Result<bool> {
    let total: usize = all.iter().map(Vec::len).sum();
    let fewer = rows.written() as f64 / packed.written() as f64;
    println!("| | Rows | Packed | |\n|---|---|---|---|");
    println!(
        "| Rows written | {} | {} | {fewer:.1} times fewer |",
        rows.written(),
        packed.written()
    );
    let (a, b) = (rows.size()?, packed.size()?);
    println!(
        "| Bytes of the database, for a reading | {:.1} | {:.1} | {:.1} times fewer |",
        a as f64 / total as f64,
        b as f64 / total as f64,
        a as f64 / b as f64
    );
    println!(
        "\nof the packed: {} blocks, {} rows of summaries\n",
        count(packed.connection(), "block")?,
        count(packed.connection(), "summary")?
    );
    println!("| Range | Where | Rows, median (95th) µs | Packed | Packed / rows | |");
    println!("|---|---|---|---|---|---|");
    let mut passed = fewer >= 10.0;
    let mut random = Random(4711);
    for (name, length) in LENGTHS {
        for at_end in [false, true] {
            let asked: Vec<_> = (0..PLACES)
                .map(|_| {
                    let last = END - length;
                    let from = if at_end {
                        last
                    } else {
                        START + random.below(last - START + 1)
                    };
                    (
                        random.below(all.len() as i64) as usize,
                        from,
                        from + length - 1,
                    )
                })
                .collect();
            let [a, b] = time(all, &asked, rows, packed)?;
            let good = b.0 <= a.0;
            passed &= good;
            println!(
                "| {name} | {} | {:.1} ({:.1}) | {:.1} ({:.1}) | {:.2} | {} |",
                if at_end { "the end" } else { "random" },
                a.0,
                a.1,
                b.0,
                b.1,
                b.0 / a.0,
                if good { "ok" } else { "SLOWER" }
            );
        }
    }
    println!(
        "\n{}",
        if passed {
            "reaches the mark"
        } else {
            "does not reach the mark"
        }
    );
    Ok(passed)
}

/// Tells the times at the end of the data when the open row is read for
/// every range.
fn without_memory(all: &[Vec<Reading>], rows: &Rows, packed: &mut Packed) -> Result<()> {
    packed.awake = false;
    let mut random = Random(4712);
    for (name, length) in &LENGTHS[..2] {
        let asked: Vec<_> = (0..PLACES)
            .map(|_| {
                let series = random.below(all.len() as i64) as usize;
                (series, END - length, END - 1)
            })
            .collect();
        let [a, b] = time(all, &asked, rows, packed)?;
        println!(
            "the last {name} without memory: {:.1} µs from rows, {:.1} µs packed",
            a.0, b.0
        );
    }
    packed.awake = true;
    Ok(())
}

/// Asks both layouts for the same ranges in turns, holds the answers
/// against the readings, and gives the median and the 95th of a hundred
/// of each, in µs.
fn time(
    all: &[Vec<Reading>],
    asked: &[(usize, i64, i64)],
    rows: &Rows,
    packed: &Packed,
) -> Result<[(f64, f64); 2]> {
    let layouts: [&dyn Layout; 2] = [rows, packed];
    let mut times = [Vec::new(), Vec::new()];
    let mut out = Vec::with_capacity(300_000);
    for turn in 0..TURNS {
        for (i, &(series, from, to)) in asked.iter().enumerate() {
            let readings = &all[series];
            let right = &readings
                [readings.partition_point(|r| r.t < from)..readings.partition_point(|r| r.t <= to)];
            // Which is asked first changes, as the second finds the
            // processor's cache as the first left it.
            for k in [(turn + i) % 2, (turn + i + 1) % 2] {
                out.clear();
                let start = Instant::now();
                layouts[k].range(series, from, to, &mut out)?;
                times[k].push(start.elapsed().as_nanos() as f64 / 1000.0);
                if out != right {
                    return Err(
                        format!("a wrong answer: layout {k}, {series} {from}..={to}").into(),
                    );
                }
            }
        }
    }
    Ok(times.map(|mut times| {
        times.sort_by(f64::total_cmp);
        (times[times.len() / 2], times[times.len() * 95 / 100])
    }))
}

/// Times the summaries by hour of 7 and of 30 days, and holds them
/// against each other.
fn summaries(series: usize, rows: &Rows, packed: &Packed) -> Result<()> {
    let mut random = Random(4713);
    for days in [7, DAYS] {
        let mut times = [Vec::new(), Vec::new()];
        for _ in 0..50 {
            let of = random.below(series as i64) as usize;
            let from = START + random.below(DAYS - days + 1) * DAY;
            let mut answers = [Vec::new(), Vec::new()];
            for (k, layout) in [rows as &dyn Layout, packed].into_iter().enumerate() {
                let start = Instant::now();
                layout.by_hour(of, from, from + days * DAY, &mut answers[k])?;
                times[k].push(start.elapsed().as_nanos() as f64 / 1000.0);
            }
            let [a, b] = answers;
            let same = a.len() == b.len()
                && a.iter().zip(&b).all(|(a, b)| {
                    (a.t, a.count, a.min, a.max) == (b.t, b.count, b.min, b.max)
                        && (a.sum - b.sum).abs() <= 1e-9 * a.sum.abs().max(1.0)
                });
            if !same || a.is_empty() {
                return Err("the summaries differ".into());
            }
        }
        let [a, b] = times.map(|mut times| {
            times.sort_by(f64::total_cmp);
            times[times.len() / 2]
        });
        println!("summaries by hour of {days} days: {a:.1} µs from rows, {b:.1} µs packed");
    }
    Ok(())
}
