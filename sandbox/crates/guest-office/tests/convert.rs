//! Runs `xlsx2csv` on the spreadsheets of `tests/data` (made by `make.py`
//! there) and compares what it prints with the CSV beside each.

use std::path::PathBuf;
use std::process::{Command, Output};

fn data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xlsx2csv"))
        .args(args)
        .output()
        .expect("run")
}

fn converts(file: &str, sheet: Option<&str>, expected: &str) {
    let path = data(file);
    let mut args = vec![path.to_str().expect("path")];
    args.extend(sheet);
    let out = run(&args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let wanted = std::fs::read(data(expected)).expect("expected");
    assert!(
        out.stdout == wanted,
        "{file}: got\n{}",
        String::from_utf8_lossy(&out.stdout[..out.stdout.len().min(2000)])
    );
}

#[test]
fn every_kind_of_cell() {
    // Shared, rich and inline text, numbers, booleans, errors, formulas,
    // dates and times by their formats, cells and rows left out, quoting.
    converts("kinds.xlsx", None, "kinds.csv");
}

#[test]
fn a_sheet_by_name_or_number() {
    converts("kinds.xlsx", Some("Second sheet"), "kinds.second.csv");
    converts("kinds.xlsx", Some("2"), "kinds.second.csv");
    converts("kinds.xlsx", Some("first"), "kinds.csv");
    let path = data("kinds.xlsx");
    let listed = run(&["--sheets", path.to_str().expect("path")]);
    assert_eq!(listed.stdout, b"first\nSecond sheet\n");
    let missing = run(&[path.to_str().expect("path"), "third"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("there is no sheet \"third\""));
}

#[test]
fn stored_members_prefixed_tags_and_dates_from_1904() {
    converts("stored.xlsx", None, "stored.csv");
}

#[test]
fn thousands_of_rows_in_several_compressed_blocks() {
    converts("many.xlsx", None, "many.csv");
}

#[test]
fn what_is_not_a_spreadsheet_is_refused_without_a_crash() {
    let dir = std::env::temp_dir().join(format!("xlsx2csv-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    let whole = std::fs::read(data("many.xlsx")).expect("read");
    let mut cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"not an archive".to_vec(),
        b"PK\x05\x06".to_vec(),
    ];
    // The file cut short, and the file with bytes changed all through it.
    for cut in [22, 100, whole.len() / 2, whole.len() - 1] {
        cases.push(whole[..cut].to_vec());
    }
    for step in [7usize, 97, 1009, 20011] {
        let mut damaged = whole.clone();
        for at in (step..damaged.len()).step_by(step) {
            damaged[at] ^= 0x5a;
        }
        cases.push(damaged);
    }
    for (i, bytes) in cases.iter().enumerate() {
        let path = dir.join(format!("case{i}.xlsx"));
        std::fs::write(&path, bytes).expect("write");
        let out = run(&[path.to_str().expect("path")]);
        // Ended by itself, with 0 or 1: not by a signal, and not by a panic (101).
        assert!(
            matches!(out.status.code(), Some(0 | 1)),
            "case {i}: {:?}",
            out.status
        );
    }
    std::fs::remove_dir_all(&dir).expect("remove");
    assert_eq!(run(&[]).status.code(), Some(2));
    assert_eq!(run(&["/nonexistent.xlsx"]).status.code(), Some(1));
}
